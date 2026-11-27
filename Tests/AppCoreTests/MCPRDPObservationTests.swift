import Darwin
import Foundation
import ImageIO
import os
import Testing
@testable import AppCore

struct MCPRDPObservationTests {
  #if DEBUG
  enum Delivery: CaseIterable {
    case allowed, revoke, revokeAfterEAGAIN, replace, rotateEpoch, disconnectSession, expire, disableSnapshots, stop
  }

  @Test
  func deniedWriteOutcomeCanDisconnectPeer() async throws {
    let directory = "/tmp/mrw-\(UUID().uuidString)"
    let path = directory + "/mcp.sock"
    let connectedPeer = OSAllocatedUnfairLock<MCPSocketServer.ConnectionID?>(initialState: nil)
    let outcomes = OSAllocatedUnfairLock<[MCPSocketServer.FirstWriteOutcome]>(initialState: [])
    let server = MCPSocketServer(socketPath: path, authenticator: ObservationPeer(), onConnect: { id, _ in
      connectedPeer.withLock { $0 = id }
    })
    defer { try? FileManager.default.removeItem(atPath: directory) }
    try server.start()
    defer { server.stop() }
    let fd = try connect(path)
    defer { close(fd) }
    try await wait { connectedPeer.withLock { $0 != nil } }
    let peer = try #require(connectedPeer.withLock { $0 })

    let queued = server.send(Data("screenshot".utf8), to: peer, firstWriteFence: { _ in nil },
                        fallbackDenialFrame: Data("ACCESS_DENIED".utf8)) { outcome in
      server.disconnect(peer)
      outcomes.withLock { $0.append(outcome) }
    }
    #expect(queued)
    #expect(try await read(fd) == Data("ACCESS_DENIED\n".utf8))
    try await wait { outcomes.withLock { !$0.isEmpty } }
    let rejected = server.send(Data(), to: peer, onFirstWriteOutcome: { outcome in
      outcomes.withLock { $0.append(outcome) }
    })
    #expect(!rejected)
    try await wait { outcomes.withLock { $0.contains(.discarded) } }
    #expect(outcomes.withLock { $0 } == [.denied, .discarded])
  }

  @Test(arguments: Delivery.allCases)
  func firstWriteAfterEnqueue(_ delivery: Delivery) async throws {
    let directory = "/tmp/mrw-\(UUID().uuidString)"
    let path = directory + "/mcp.sock"
    let clock = ObservationClock()
    let service = MCPAgentService(
      socketPath: path, permissions: .init(isEnabled: true), clock: clock, authenticator: ObservationPeer()
    )
    defer { try? FileManager.default.removeItem(atPath: directory) }
    await service.start()
    let server = try #require(await service.socketServerForTesting)
    defer { server.stop() }
    let fd = try connect(path)
    defer { close(fd) }
    try await initialize(fd)
    try send(call("sessions_list", id: 2), to: fd)
    try await wait { await service.snapshot().pendingApproval != nil }
    let approval = try #require(await service.snapshot().pendingApproval)
    await service.resolveApproval(id: approval.id, allow: true)
    _ = try await read(fd)
    let peer = approval.peerID
    let session = makeSession()
    session.deliverTestFrame(frame())
    let registry = service.registry
    let record = await registry.register(protocolKind: .rdp, environmentTag: "prod", isViewOnly: true)
    let epoch = UUID()
    let live = OSAllocatedUnfairLock(initialState: true)
    await registry.updateState(sessionID: record.id, state: .connected, newEpoch: epoch,
                               rdpSession: session, epochIsLive: live)
    let arguments: MCPJSONValue = ["sessionId": .string(record.id.uuidString), "epoch": .string(epoch.uuidString)]
    let capabilities: Set<MCPCapability> = [.sessionMetadata, .rdpSnapshot]
    try send(call("rdp_screenshot", id: 3, arguments: arguments), to: fd)
    let disabled = try await read(fd)
    #expect(try MCPJSONValue.parse(disabled).value["result"] == MCPToolResult.error("ACCESS_DENIED").jsonValue)
    await service.setRDPSnapshotsEnabled(true)
    await #expect(throws: MCPLiveSessionRegistry.SharingError.productionOverrideRequired) {
      try await service.grantSession(peerID: peer, sessionID: record.id, expectedEpoch: epoch,
                                     capabilities: capabilities, durationSeconds: 2)
    }
    let grant = try await service.grantSession(peerID: peer, sessionID: record.id, expectedEpoch: epoch,
                                               capabilities: capabilities, durationSeconds: 2,
                                               allowProductionOverride: true)
    if delivery == .revokeAfterEAGAIN {
      server.pauseAfterNextFencedWriteEAGAINForTesting()
    } else {
      server.pauseWritesForTesting(true)
    }
    try send(call("rdp_screenshot", id: 4, arguments: arguments), to: fd)
    try await wait { server.writesPausedForTesting && server.hasQueuedFencedFrameForTesting(peer) }

    #expect(await service.snapshot().activity.filter { $0.tool == "rdp_screenshot" }.count == 1)
    if delivery == .revokeAfterEAGAIN {
      var byte: UInt8 = 0
      let peeked = Darwin.recv(fd, &byte, 1, MSG_DONTWAIT | MSG_PEEK)
      let peekError = errno
      #expect(peeked == -1 && peekError == EAGAIN)
    }

    switch delivery {
    case .allowed: break
    case .revoke, .revokeAfterEAGAIN: await service.revokeGrant(grantID: grant.id)
    case .replace:
      try await service.grantSession(peerID: peer, sessionID: record.id, expectedEpoch: epoch,
                                     capabilities: capabilities, durationSeconds: 2, allowProductionOverride: true)
    case .rotateEpoch:
      live.withLock { $0 = false }
      await registry.updateState(sessionID: record.id, state: .connected, newEpoch: UUID(),
                                 rdpSession: session, epochIsLive: OSAllocatedUnfairLock(initialState: true))
    case .disconnectSession: await session.disconnect()
    case .expire: clock.time.withLock { $0 = grant.expiresAtNanoseconds }
    case .disableSnapshots:
      await service.setRDPSnapshotsEnabled(false)
      await service.setRDPSnapshotsEnabled(true)
    case .stop: await service.stopAgents()
    }
    server.pauseWritesForTesting(false)

    let reply = try await read(fd)
    try await wait { await service.snapshot().activity.filter { $0.tool == "rdp_screenshot" }.count >= 2 }
    let activity = await service.snapshot().activity.filter { $0.tool == "rdp_screenshot" }
    #expect(activity.count == 2)
    #expect(activity.map(\.outcome) == [.denied, delivery == .allowed ? .allowed : .denied])
    #expect(activity.last?.errorCode == (delivery == .allowed ? "NONE" : delivery == .stop ? "STOPPED" : "ACCESS_DENIED"))
    #expect(activity.allSatisfy { $0.byteCount == 0 })
    if delivery == .stop {
      #expect(reply.isEmpty)
      #expect(await service.snapshot().connectedPeers.isEmpty)
      let reconnected = try connect(path)
      defer { close(reconnected) }
      try await initialize(reconnected)
      try send(call("rdp_screenshot", id: 6, arguments: arguments), to: reconnected)
      let stopped = try await read(reconnected)
      #expect(try MCPJSONValue.parse(stopped).value["result"] == MCPToolResult.error("STOPPED").jsonValue)
    } else {
      let response = try MCPJSONValue.parse(reply).value
      #expect(response["id"] == .number("4"))
      if delivery == .allowed {
        let canary = try #require(response["result"]?["content"]?.arrayValue?.first?["data"]?.stringValue)
        #expect(!String(reflecting: activity).contains(canary))
      } else {
        #expect(response["error"]?["message"] == "ACCESS_DENIED")
        #expect(response["result"] == nil)
        try send(["jsonrpc": "2.0", "id": .number("5"), "method": "ping"], to: fd)
        let ping = try await read(fd)
        #expect(try MCPJSONValue.parse(ping).value["id"] == .number("5"))
      }
    }
    await service.shutdown()
  }
  #endif

  @Test func screenshotListedAndDisabledByDefault() async {
    let service = MCPAgentService()
    let tools = await service.toolDefinitions()
    #expect(tools.contains { $0.name == "rdp_screenshot" && $0.annotations?.readOnlyHint == true })
    #expect(MCPToolGate.refusal(tool: "rdp_screenshot", permissions: .init(isEnabled: true)) != nil)
  }

  @Test func captureBudgetAndImageEncoding() throws {
    let clock = ObservationClock()
    var observation = MCPRDPObservationService(clock: clock)
    let sessionID = UUID()
    try observation.reserve(sessionID: sessionID)
    #expect(throws: MCPRDPObservationService.CaptureError.rateLimited) {
      try observation.reserve(sessionID: sessionID)
    }
    try observation.reserve(sessionID: UUID())
    clock.time.withLock { $0 = 1_000_000_000 }
    try observation.reserve(sessionID: sessionID)

    #expect(throws: MCPRDPObservationService.CaptureError.invalidRequest) {
      try MCPRDPObservationService.Options(arguments: ["format": "gif"])
    }
    let upperBound = try MCPRDPObservationService.Options(arguments: ["max_width": .number("3000")])
    #expect(upperBound.maxWidth == 1920)
    for format in ["png", "jpeg"] {
      let options = try MCPRDPObservationService.Options(arguments: ["max_width": .number("20"), "format": .string(format)])
      let result = try MCPRDPObservationService.encode(frame(), options: options)
      let encoded = try #require(result.content.first?["data"]?.stringValue)
      let bytes = try #require(Data(base64Encoded: encoded))
      let source = try #require(CGImageSourceCreateWithData(bytes as CFData, nil))
      let image = try #require(CGImageSourceCreateImageAtIndex(source, 0, nil))
      #expect(image.width == 320 && image.height == 160)
      #expect(result.content.first?["mimeType"]?.stringValue == "image/\(format)")
    }
  }

  @Test func highEntropyPNGStaysWithinHelperFrameLimit() throws {
    let width = 1280
    let height = 720
    var pixels = Data(count: width * height * 4)
    var random: UInt32 = 1
    pixels.withUnsafeMutableBytes { bytes in
      for index in bytes.indices {
        random = 1_664_525 &* random &+ 1_013_904_223
        bytes[index] = UInt8(truncatingIfNeeded: random >> 24)
      }
    }
    let options = try MCPRDPObservationService.Options(arguments: .object([]))
    let result = try MCPRDPObservationService.encode(
      .init(width: width, height: height, bytesPerRow: width * 4, data: pixels), options: options
    )
    let imageData = try #require(result.content.first?["data"]?.stringValue.flatMap { Data(base64Encoded: $0) })
    let source = try #require(CGImageSourceCreateWithData(imageData as CFData, nil))
    let image = try #require(CGImageSourceCreateImageAtIndex(source, 0, nil))
    #expect(image.width < width)
    #expect(abs(Double(image.height) - Double(image.width * height) / Double(width)) <= 0.5)
    let reply: MCPJSONValue = [
      "jsonrpc": "2.0", "id": .string(String(repeating: "\u{0085}", count: 32_000)), "result": result.jsonValue,
    ]
    let wireBytes = reply.compactText.utf8.count + 1
    #expect(wireBytes <= 1_048_576)
    #expect(wireBytes <= MCPSocketLimits().maxOutboundQueuedBytes)
  }

  #if DEBUG
  @Test func fanOutAndClear() async throws {
    let session = makeSession()
    let primary = OSAllocatedUnfairLock(initialState: 0)
    let observer = OSAllocatedUnfairLock(initialState: 0)
    session.onFrameReady = { _ in primary.withLock { $0 += 1 } }
    let token = session.addFrameObserver { _ in observer.withLock { $0 += 1 } }
    session.deliverTestFrame(frame())
    let first = try #require(session.latestFrameSnapshot())
    session.removeFrameObserver(token)
    session.deliverTestFrame(frame())
    let second = try #require(session.latestFrameSnapshot())
    #expect(second.geometryGeneration == first.geometryGeneration)
    #expect(second.contentGeneration == first.contentGeneration + 1)
    session.deliverTestFrame(frame(width: 640))
    #expect(session.latestFrameSnapshot()?.geometryGeneration == first.geometryGeneration + 1)
    #expect(primary.withLock { $0 } == 3)
    #expect(observer.withLock { $0 } == 1)
    await session.disconnect()
    #expect(session.latestFrameSnapshot() == nil)
  }

  private func makeSession() -> NativeRdpSession {
    NativeRdpSession(configuration: .init(host: "fixture.invalid", username: "fixture", credentialRefID: nil),
                     certificateVerifier: UnusedCertificateVerifier(), credentialResolver: UnusedCredentialResolver())
  }

  private func initialize(_ fd: Int32) async throws {
    try send([
      "jsonrpc": "2.0", "id": .number("1"), "method": "initialize", "params": [
        "protocolVersion": "2025-06-18", "capabilities": .object([]),
        "clientInfo": ["name": "RDP fixture", "version": "1"],
      ],
    ], to: fd)
    let handshake = try await read(fd)
    #expect(try MCPJSONValue.parse(handshake).value["result"] != nil)
    try send(["jsonrpc": "2.0", "method": "notifications/initialized"], to: fd)
  }

  private func wait(_ predicate: () async -> Bool) async throws {
    let deadline = ContinuousClock.now + .seconds(3)
    while !(await predicate()) {
      try #require(ContinuousClock.now < deadline)
      try await Task.sleep(for: .milliseconds(5))
    }
  }

  private func call(_ name: String, id: Int, arguments: MCPJSONValue = .object([])) -> MCPJSONValue {
    ["jsonrpc": "2.0", "id": .number(String(id)), "method": "tools/call",
     "params": ["name": .string(name), "arguments": arguments]]
  }

  private func connect(_ path: String) throws -> Int32 {
    let fd = socket(AF_UNIX, SOCK_STREAM, 0)
    try #require(fd >= 0)
    do {
      var address = sockaddr_un()
      let length = socklen_t(MemoryLayout<sockaddr_un>.size)
      address.sun_len = UInt8(length)
      address.sun_family = sa_family_t(AF_UNIX)
      withUnsafeMutableBytes(of: &address.sun_path) {
        $0.copyBytes(from: path.utf8CString.map { UInt8(bitPattern: $0) })
      }
      let status = withUnsafePointer(to: &address) {
        $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.connect(fd, $0, length) }
      }
      try #require(status == 0)
      var noSignal: Int32 = 1
      try #require(setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &noSignal, socklen_t(MemoryLayout<Int32>.size)) == 0)
      return fd
    } catch {
      close(fd)
      throw error
    }
  }

  private func send(_ frame: MCPJSONValue, to fd: Int32) throws {
    let data = Data((frame.compactText + "\n").utf8)
    let written = data.withUnsafeBytes { Darwin.write(fd, $0.baseAddress, $0.count) }
    try #require(written == data.count)
  }

  private func read(_ fd: Int32) async throws -> Data {
    let deadline = ContinuousClock.now + .seconds(3)
    var data = Data()
    var buffer = [UInt8](repeating: 0, count: 8_192)
    repeat {
      let count = Darwin.recv(fd, &buffer, buffer.count, MSG_DONTWAIT)
      if count < 0, errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR {
        try #require(ContinuousClock.now < deadline)
        try await Task.sleep(for: .milliseconds(5))
        continue
      }
      try #require(count >= 0)
      if count == 0 { break }
      data.append(contentsOf: buffer.prefix(count))
      try #require(data.count <= 1_048_576)
    } while data.last != 10
    return data
  }
  #endif

  private func frame(width: Int = 800, height: Int = 400) -> RdpFramebuffer {
    .init(width: width, height: height, bytesPerRow: width * 4,
          data: Data(repeating: 0x5a, count: width * height * 4))
  }
}

private struct ObservationPeer: MCPPeerAuthenticator {
  func authenticate(socketFD: Int32) -> MCPAuthenticatedPeer? {
    .init(executablePath: "/test/rdp")
  }
}

private struct ObservationClock: MCPMonotonicClock {
  let time = OSAllocatedUnfairLock(initialState: UInt64(0))

  func nowNanoseconds() -> UInt64 { time.withLock { $0 } }
}
