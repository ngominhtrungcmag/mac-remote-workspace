import AppCore
import Darwin
import Foundation
import Testing

struct MrwMcpHelperIntegrationTests {
  @Test(arguments: ["/nonexistent/FakeApp", "/bin/sh"])
  func rogueSameUserSocketRejected(expected: String) throws {
    let fixture = try Fixture()
    try expectNoRelay(fixture) { try fixture.launch(expected: expected) }
  }

  @Test func releaseRejectsExpectedServerArgument() throws {
    let binary = try Self.releaseBinary.get()
    let fixture = try Fixture()
    let helper = try Helper(directory: fixture.directory, arguments: ["--expected-server", "/bin/sh"],
                            binary: binary)
    try #require(helper.exited.wait(timeout: .now() + 3) == .success)
    #expect(helper.process.terminationReason == .exit)
    #expect(helper.process.terminationStatus == 2)
  }

  @Test func releaseIgnoresExpectedServerEnvironment() throws {
    let binary = try Self.releaseBinary.get()
    let fixture = try Fixture()
    try expectNoRelay(fixture) {
      try fixture.launch(releaseBinary: binary)
    }
  }

  @Test(arguments: [0o666, 0o644] as [mode_t])
  func widerSocketPermissionsRejected(mode: mode_t) throws {
    let fixture = try Fixture()
    try expectNoRelay(fixture, mode: mode) { try fixture.launch() }
  }

  private func expectNoRelay(_ fixture: Fixture, mode: mode_t = 0o600, launch: () throws -> Helper) throws {
    defer { try? FileManager.default.removeItem(atPath: fixture.directory) }
    let listener = socket(AF_UNIX, SOCK_STREAM, 0)
    try #require(listener >= 0)
    defer { close(listener) }
    var address = sockaddr_un()
    address.sun_len = UInt8(MemoryLayout<sockaddr_un>.size)
    address.sun_family = sa_family_t(AF_UNIX)
    withUnsafeMutableBytes(of: &address.sun_path) { destination in
      fixture.path.utf8CString.withUnsafeBytes { destination.copyBytes(from: $0) }
    }
    let length = socklen_t(address.sun_len)
    let bound = withUnsafePointer(to: &address) {
      $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { bind(listener, $0, length) }
    }
    try #require(bound == 0)
    try #require(chmod(fixture.path, mode) == 0)
    try #require(listen(listener, 4) == 0)

    let helper = try launch()
    try helper.initialize()
    try helper.list()
    try helper.expectError("AI Agents are turned off")
    var ready = pollfd(fd: listener, events: Int16(POLLIN), revents: 0)
    if mode != 0o600 {
      #expect(poll(&ready, 1, 0) == 0)
      return
    }
    try #require(poll(&ready, 1, 2000) == 1)
    for _ in 0..<2 {
      let peer = accept(listener, nil, nil)
      try #require(peer >= 0)
      defer { close(peer) }
      ready = pollfd(fd: peer, events: Int16(POLLIN), revents: 0)
      try #require(poll(&ready, 1, 2000) == 1)
      var byte: UInt8 = 0
      #expect(Darwin.read(peer, &byte, 1) == 0)
      ready = pollfd(fd: listener, events: Int16(POLLIN), revents: 0)
      if poll(&ready, 1, 0) == 0 { break }
    }
  }

  @Test func symlinkSocketRejected() throws {
    let fixture = try Fixture()
    let target = fixture.path + ".real"
    let server = MCPSocketServer(socketPath: target, authenticator: Peer(), onConnect: { _, _ in
      Issue.record("Helper connected through a symlink")
    })
    try server.start()
    defer { server.stop() }
    try FileManager.default.createSymbolicLink(atPath: fixture.path, withDestinationPath: target)
    let helper = try fixture.launch()
    try helper.initialize()
    try helper.list()
    try helper.expectError("AI Agents are turned off")
  }

  @Test(arguments: ["idle", "tools/list", "ping"])
  func offlineToOnlineRecoverySuccess(trigger: String) async throws {
    let fixture = try Fixture()
    let helper = try fixture.launch()
    try helper.initialize(sendInitialized: trigger != "ping")
    let (lines, incoming) = AsyncStream.makeStream(of: (UUID, Data).self, bufferingPolicy: .bufferingOldest(8))
    let server = MCPSocketServer(socketPath: fixture.path, authenticator: Peer(), onLine: { id, line in
      incoming.yield((id, line))
    })
    let session = MCPSession(executablePath: "/test/client", host: Host())
    let relay = Task {
      for await (id, line) in lines {
        if let reply = await session.handle(line) {
          _ = server.send(Data(reply.compactText.utf8), to: id)
        }
      }
    }
    defer {
      incoming.finish()
      relay.cancel()
      server.stop()
    }
    try server.start()
    if trigger == "tools/list" { try helper.list() }
    if trigger == "ping" {
      try helper.send(#"{"jsonrpc":"2.0","id":3,"method":"ping"}"#)
    }
    #expect(try helper.read()["method"] as? String == "notifications/tools/list_changed")
    if trigger == "ping" {
      let pong = try helper.read()
      #expect(pong["id"] as? Int == 3)
      #expect(pong["result"] as? [String: Any] != nil)
      try helper.sendInitializedNotification()
    }
    if trigger != "tools/list" { try helper.list() }
    let reply = try helper.read()
    #expect(reply["id"] as? Int == 2)
    #expect((reply["result"] as? [String: Any])?["tools"] as? [[String: Any]] != nil)
  }

  @Test(arguments: [
    #"{"jsonrpc":"2.0","id":"mrw-helper-replay-init","result":{"protocolVersion":"2024-11-05"}}"#,
    #"{"jsonrpc":"2.0","id":"mrw-helper-replay-init","error":{"code":-32602,"message":"Invalid params"}}"#,
  ])
  func offlineToOnlineRecoveryFailureOrVersionMismatch(response: String) throws {
    let fixture = try Fixture()
    let helper = try fixture.launch()
    try helper.initialize(sendInitialized: false)
    let closed = DispatchSemaphore(value: 0)
    let (lines, incoming) = AsyncStream.makeStream(of: (UUID, Data).self, bufferingPolicy: .bufferingOldest(8))
    let backend = MCPSocketServer(socketPath: fixture.path, authenticator: Peer(), onLine: { id, line in
      incoming.yield((id, line))
    }, onClose: { _ in
      closed.signal()
      incoming.finish()
    })
    let relay = Task {
      var count = 0
      for await (id, _) in lines {
        count += 1
        #expect(count == 1)
        _ = backend.send(Data(response.utf8), to: id)
      }
    }
    defer {
      incoming.finish()
      relay.cancel()
      backend.stop()
    }
    try backend.start()
    try helper.list()
    try helper.expectError("Backend protocol negotiation failed; please reconnect.")
    #expect(closed.wait(timeout: .now() + 2) == .success)
  }

  @Test(arguments: [1, 6])
  func helperStdoutSlowReaderExitsAtBound(frameCount: Int) throws {
    let fixture = try Fixture()
    let helper = try fixture.launch(extra: ["--stdout-write-timeout-ms", "400", "--max-stdout-queue", "4"])
    let (ids, incoming) = AsyncStream.makeStream(of: UUID.self, bufferingPolicy: .bufferingOldest(1))
    let server = MCPSocketServer(socketPath: fixture.path, authenticator: Peer(), onConnect: { id, _ in
      incoming.yield(id)
    })
    let relay = Task {
      for await id in ids {
        let frame = Data(("{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":\"" +
                          String(repeating: "a", count: frameCount == 1 ? 256_000 : 60_000) + "\"}").utf8)
        for _ in 0..<frameCount { #expect(server.send(frame, to: id)) }
      }
    }
    defer {
      incoming.finish()
      relay.cancel()
      server.stop()
    }
    try server.start()
    try helper.send(Self.initializeRequest)
    #expect(helper.exited.wait(timeout: .now() + 2) == .success)
  }

  private static let initializeRequest = #"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}"#

  private struct Peer: MCPPeerAuthenticator {
    func authenticate(socketFD: Int32) -> MCPAuthenticatedPeer? { .init(executablePath: "/test/client") }
  }

  private struct Host: MCPToolHost {
    func toolDefinitions() async -> [MCPToolDefinition] { [] }
    func serverInstructions() async -> String { "Test server" }
    func callTool(_ name: String, arguments: MCPJSONValue, client: MCPClientIdentity) async -> MCPToolResult {
      .error("Unexpected tool call")
    }
  }

  private static let releaseBinary = Result<URL, Error> {
    let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
      .deletingLastPathComponent().deletingLastPathComponent()
    let binary = root.appendingPathComponent(".build/release/mrw-mcp")
    if FileManager.default.isExecutableFile(atPath: binary.path) { return binary }

    // The test runner may hold the default SwiftPM build directory lock.
    let scratch = root.appendingPathComponent(".build/mrw-mcp-release-tests")
    let build = Process()
    build.executableURL = URL(fileURLWithPath: "/usr/bin/env")
    build.currentDirectoryURL = root
    build.arguments = ["swift", "build", "-c", "release", "--product", "mrw-mcp",
                       "--scratch-path", scratch.path]
    try build.run()
    build.waitUntilExit()
    try #require(build.terminationStatus == 0)
    let built = scratch.appendingPathComponent("release/mrw-mcp")
    try #require(FileManager.default.isExecutableFile(atPath: built.path))
    return built
  }

  private struct Fixture {
    let directory: String
    var path: String { directory + "/mcp.sock" }

    init() throws {
      var template = Array("/tmp/mrw-mcp.XXXXXX".utf8CString)
      directory = try #require(template.withUnsafeMutableBufferPointer {
        mkdtemp($0.baseAddress!).map { String(cString: $0) }
      })
    }

    func launch(expected: String? = nil, extra: [String] = [], releaseBinary: URL? = nil) throws -> Helper {
      do {
        var path = [CChar](repeating: 0, count: 4 * Int(MAXPATHLEN))
        try #require(proc_pidpath(getpid(), &path, UInt32(path.count)) > 0)
        let runner = String(decoding: path.prefix(while: { $0 != 0 }).map(UInt8.init(bitPattern:)), as: UTF8.self)
        if let releaseBinary {
          var environment = ProcessInfo.processInfo.environment
          environment["MRW_MCP_EXPECTED_SERVER_PATH"] = runner
          return try Helper(directory: directory, arguments: ["--socket", self.path],
                            binary: releaseBinary, environment: environment)
        }
        return try Helper(directory: directory, arguments: [
          "--socket", self.path, "--expected-server", expected ?? runner,
        ] + extra)
      } catch {
        try? FileManager.default.removeItem(atPath: directory)
        throw error
      }
    }
  }

  private final class Helper {
    let process = Process()
    let input = Pipe()
    let output = Pipe()
    let exited = DispatchSemaphore(value: 0)
    let directory: String
    var received = Data()

    init(directory: String, arguments: [String], binary: URL? = nil,
         environment: [String: String]? = nil) throws {
      self.directory = directory
      var candidate = Bundle(for: Helper.self).bundleURL
      if let binary { process.executableURL = binary }
      while process.executableURL == nil, candidate.path != "/" {
        let binary = candidate.appendingPathComponent("mrw-mcp")
        if FileManager.default.isExecutableFile(atPath: binary.path) {
          process.executableURL = binary
          break
        }
        candidate.deleteLastPathComponent()
      }
      try #require(process.executableURL != nil)
      process.arguments = arguments
      process.environment = environment
      process.standardInput = input
      process.standardOutput = output
      let exited = self.exited
      process.terminationHandler = { _ in exited.signal() }
      try process.run()
    }

    deinit {
      if process.isRunning {
        kill(process.processIdentifier, SIGKILL)
        process.waitUntilExit()
      }
      try? FileManager.default.removeItem(atPath: directory)
    }

    func send(_ line: String) throws {
      try input.fileHandleForWriting.write(contentsOf: Data((line + "\n").utf8))
    }

    func initialize(sendInitialized: Bool = true) throws {
      try send(MrwMcpHelperIntegrationTests.initializeRequest)
      let reply = try read()
      let result = reply["result"] as? [String: Any]
      let caps = result?["capabilities"] as? [String: Any]
      #expect((caps?["tools"] as? [String: Bool])?["listChanged"] == true)
      #expect(result?["protocolVersion"] as? String == "2025-06-18")
      if sendInitialized { try sendInitializedNotification() }
    }

    func sendInitializedNotification() throws {
      try send(#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
    }

    func list() throws {
      try send(#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#)
    }

    func expectError(_ message: String) throws {
      let reply = try read()
      let error = reply["error"] as? [String: Any]
      #expect(reply["id"] as? Int == 2)
      #expect(error?["code"] as? Int == -32000)
      #expect((error?["message"] as? String)?.contains(message) == true)
    }

    func read() throws -> [String: Any] {
      let deadline = DispatchTime.now().uptimeNanoseconds + 3_000_000_000
      let fd = output.fileHandleForReading.fileDescriptor
      while received.firstIndex(of: 10) == nil {
        let now = DispatchTime.now().uptimeNanoseconds
        try #require(now < deadline)
        var event = pollfd(fd: fd, events: Int16(POLLIN), revents: 0)
        try #require(poll(&event, 1, Int32((deadline - now) / 1_000_000 + 1)) > 0)
        var buffer = [UInt8](repeating: 0, count: 4096)
        let count = Darwin.read(fd, &buffer, buffer.count)
        try #require(count > 0)
        received.append(contentsOf: buffer.prefix(count))
      }
      let end = try #require(received.firstIndex(of: 10))
      let line = received.prefix(upTo: end)
      received.removeSubrange(...end)
      return try #require(JSONSerialization.jsonObject(with: line) as? [String: Any])
    }
  }
}
