@testable import AppCore
import AppKit
import SwiftUI
import XCTest
@testable import MacRemoteWorkspace

final class TaskPinPreviewTests: XCTestCase {
  @MainActor
  func testNativeSFTPTestsPinConnectKeepsExistingSSHWindowOnOriginalPort() async throws {
    let environment = ProcessInfo.processInfo.environment
    guard environment["MRW_NATIVE_SSH_HOST"] == "127.0.0.1",
          let originalPort = environment["MRW_NATIVE_SSH_PORT"].flatMap(Int.init),
          let root = environment["MRW_NATIVE_FIXTURE_ROOT"],
          let username = environment["MRW_NATIVE_SSH_USER"],
          let agentSocket = environment["MRW_NATIVE_AGENT_SOCK"] else {
      throw XCTSkip("Disposable loopback SSH fixture is required.")
    }
    let previousSocket = environment["SSH_AUTH_SOCK"]
    setenv("SSH_AUTH_SOCK", agentSocket, 1)
    defer {
      if let previousSocket { setenv("SSH_AUTH_SOCK", previousSocket, 1) }
      else { unsetenv("SSH_AUTH_SOCK") }
    }

    let fixture = URL(fileURLWithPath: root, isDirectory: true)
    let directory = fixture.appendingPathComponent("window-routing-\(UUID())", isDirectory: true)
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
    defer { try? FileManager.default.removeItem(at: directory) }
    let knownHosts = fixture.appendingPathComponent("pin-known-hosts")
    let originalLog = fixture.appendingPathComponent("sshd.log")
    let editedLog = fixture.appendingPathComponent("pin-sshd.log")
    let editedPort = try unusedLoopbackPort()
    let hostKey = try String(contentsOf: fixture.appendingPathComponent("host_key.pub"), encoding: .utf8)
    try ("[127.0.0.1]:\(originalPort) " + hostKey + "[127.0.0.1]:\(editedPort) " + hostKey)
      .write(to: knownHosts, atomically: true, encoding: .utf8)
    let server = Process()
    server.executableURL = URL(fileURLWithPath: "/usr/sbin/sshd")
    server.arguments = ["-D", "-E", editedLog.path, "-f", fixture.appendingPathComponent("sshd_config").path,
      "-p", String(editedPort), "-o", "PidFile=none"]
    try server.run()
    defer {
      if server.isRunning { server.terminate() }
      server.waitUntilExit()
    }
    let services = AppServices(repositoryProvider: {
      try SQLiteHostRepository(databaseURL: directory.appendingPathComponent("metadata.sqlite"))
    }, trustService: NativeSSHHostTrustService(knownHostsFileURL: knownHosts),
      tabLayouts: SSHSessionRestoreStore(url: directory.appendingPathComponent("layouts.json")))
    let repository = try services.openHostRepository()
    defer { try? repository.close() }
    let host = try repository.createHost(HostDraft(displayName: "Pin routing fixture", address: "127.0.0.1",
      environment: .development, protocols: ["ssh"]))
    let store = WorkspaceStore(repositoryProvider: { try services.openHostRepository() })
    try store.reload()
    let folder = directory.appendingPathComponent("pinned-folder", isDirectory: true)
    try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: false)

    var windows: [String: NSWindow] = [:]
    defer { windows.values.forEach { $0.orderOut(nil); $0.contentView = nil } }
    func mount(scene: String, key: String) {
      let identity = scene + ":" + key
      if let window = windows[identity] {
        window.orderFrontRegardless()
        return
      }
      let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1000, height: 720),
        styleMask: [.titled, .resizable], backing: .buffered, defer: false)
      let content = Group {
        if scene == "ssh-session" {
          MacRemoteWorkspaceApp.sshWindow(windowID: key, store: store, services: services)
        } else {
          MacRemoteWorkspaceApp.sftpWindow(windowID: key, store: store)
        }
      }
      window.contentView = NSHostingView(rootView: content.environment(\.appServices, services))
      windows[identity] = window
      window.orderFrontRegardless()
    }

    let registry = AppLifecycle.shared.mcpAgentService.registry
    let initialSessions = Set(await registry.allSessions().map(\.id))
    func connectedSessions() async -> Set<UUID> {
      Set(await registry.allSessions().filter {
        $0.protocolKind == .ssh && $0.state == .connected && !initialSessions.contains($0.id)
      }.map(\.id))
    }
    func waitUntil(_ stage: String, _ condition: () async -> Bool) async throws {
      for _ in 0..<250 {
        if await condition() { return }
        try await Task.sleep(for: .milliseconds(40))
      }
      _ = try XCTUnwrap(nil as Bool?, "Timed out waiting for \(stage)")
    }
    func log(_ url: URL) -> String {
      (try? String(contentsOf: url, encoding: .utf8)) ?? ""
    }

    try await waitUntil("second listener") { log(editedLog).contains("Server listening on 127.0.0.1 port \(editedPort)") }
    try repository.upsertSSHConnectionSettings(hostID: host.id, settings:
      .init(username: username, port: originalPort, auth: .sshAgent))
    SSHWindowOpenRequests.shared.request(hostID: host.id)
    let priorShells = shellCount(log(originalLog))
    mount(scene: "ssh-session", key: host.id)
    try await waitUntil("original SSH window") { await connectedSessions().count == 1 && shellCount(log(originalLog)) == priorShells + 1 }
    let originalSessions = await connectedSessions()
    XCTAssertEqual(originalSessions.count, 1)

    try repository.upsertSSHConnectionSettings(hostID: host.id, settings:
      .init(username: username, port: editedPort, auth: .sshAgent))
    let reviewed = try XCTUnwrap(TaskPinEndpoint.load(hostID: host.id, repository: repository))
    TaskPinPreview.openSessions(endpoint: reviewed, directory: folder.path, openWindow: mount)
    try await waitUntil("pinned SSH and SFTP windows") {
      let entries = log(editedLog)
      return await connectedSessions().count == 2
        && entries.contains("Starting session: shell")
        && entries.contains("Starting session: subsystem 'sftp'")
    }
    let activeSessions = await connectedSessions()
    XCTAssertTrue(originalSessions.isSubset(of: activeSessions))
    XCTAssertEqual(windows.count, 3)

    let originalWindow = try XCTUnwrap(windows["ssh-session:" + host.id])
    let originalSession = try XCTUnwrap(AppLifecycle.shared.liveSessions.first {
      $0.mcpRegistration.id.map(originalSessions.contains) == true
    })
    originalSession.disconnect()
    try await waitUntil("original SSH disconnect") { await connectedSessions().isDisjoint(with: originalSessions) }
    originalWindow.orderFrontRegardless()
    TaskPinPreview.openSessions(endpoint: reviewed, directory: nil, openWindow: mount)
    try await waitUntil("second pinned SSH window") { await connectedSessions().count == 2 && shellCount(log(editedLog)) == 2 }
    XCTAssertEqual(shellCount(log(originalLog)), priorShells + 1)
    XCTAssertEqual(windows.count, 4)
    let reconnectedSessions = await connectedSessions()
    XCTAssertTrue(reconnectedSessions.isDisjoint(with: originalSessions))

    if let evidence = environment["MRW_PIN_EVIDENCE_DIR"] {
      let destinations = windows.filter { $0.key != "ssh-session:" + host.id }.sorted { $0.key < $1.key }
      for (index, item) in destinations.enumerated() {
        let view = try XCTUnwrap(item.value.contentView)
        let bitmap = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
        view.cacheDisplay(in: view.bounds, to: bitmap)
        let data = try XCTUnwrap(bitmap.representation(using: .png, properties: [:]))
        try data.write(to: URL(fileURLWithPath: evidence).appendingPathComponent("pin-routed-\(index).png"))
      }
    }
  }

  private func unusedLoopbackPort() throws -> Int {
    let descriptor = socket(AF_INET, SOCK_STREAM, 0)
    guard descriptor >= 0 else { throw POSIXError(.EIO) }
    defer { close(descriptor) }
    var address = sockaddr_in()
    address.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
    address.sin_family = sa_family_t(AF_INET)
    address.sin_addr.s_addr = in_addr_t(INADDR_LOOPBACK).bigEndian
    var length = socklen_t(address.sin_len)
    try withUnsafeMutablePointer(to: &address) { pointer in
      try pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) { socketAddress in
        guard Darwin.bind(descriptor, socketAddress, length) == 0,
              getsockname(descriptor, socketAddress, &length) == 0 else { throw POSIXError(.EIO) }
      }
    }
    return Int(UInt16(bigEndian: address.sin_port))
  }

  private func shellCount(_ log: String) -> Int {
    log.components(separatedBy: "Starting session: shell").count - 1
  }

  @MainActor
  func testPreviewReadsSavedEndpointAndReportsRepositoryFailure() throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: directory) }
    let repository = try SQLiteHostRepository(databaseURL: directory.appendingPathComponent("metadata.sqlite"))
    defer { try? repository.close() }
    let host = try repository.createHost(HostDraft(displayName: "Host", address: "host.test", environment: .staging, protocols: ["ssh"]))
    let saved = SSHConnectionSettings(username: "deploy", port: 2222, auth: .sshAgent,
      proxyJump: "ops@jump.test:2200")
    try repository.upsertSSHConnectionSettings(hostID: host.id, settings: saved)
    let updated = try repository.updateHost(id: host.id, expectedVersion: host.version,
      draft: HostDraft(displayName: host.displayName, address: "new.test", environment: .staging, protocols: ["ssh"]))
    let endpoint = try XCTUnwrap(TaskPinEndpoint.load(hostID: host.id, repository: repository))
    XCTAssertEqual(endpoint.host, updated)
    XCTAssertEqual(endpoint.settings.username, "deploy")
    XCTAssertEqual(endpoint.settings.port, 2222)
    XCTAssertEqual(endpoint.settings.proxyJump, "ops@jump.test:2200")
    try repository.close()
    XCTAssertThrowsError(try TaskPinEndpoint.load(hostID: host.id, repository: repository))
  }

  @MainActor
  func testPinPreviewRestoresSelectionWithoutConnecting() throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: directory) }
    let services = AppServices(repositoryProvider: {
      try SQLiteHostRepository(databaseURL: directory.appendingPathComponent("metadata.sqlite"))
    })
    let repository = try services.openHostRepository()
    defer { try? repository.close() }
    let host = try repository.createHost(HostDraft(displayName: "Demo server",
      address: "127.0.0.1", environment: .development, protocols: ["ssh"]))
    try repository.upsertSSHConnectionSettings(hostID: host.id, settings: SSHConnectionSettings(
      username: "deploy", port: 2222, auth: .sshAgent, proxyJump: "ops@jump.test:2200"))
    let pin = WorkspaceTaskPin(id: UUID().uuidString, name: "Maintain blog",
      hostID: host.id, remoteDirectory: "/srv/blog")
    let destination = ShellDestination.taskPin(pin.id)
    XCTAssertEqual(ShellDestination(storedID: destination.id), destination)

    let replacement = HostRecord(id: "replacement", workspaceID: "demo", displayName: "Backup server",
      address: "localhost", environment: .development, version: 1, protocols: ["ssh"])
    let evidenceDirectory = ProcessInfo.processInfo.environment["MRW_PIN_EVIDENCE_DIR"]
    let defaults = UserDefaults.standard
    let previousLanguage = defaults.object(forKey: AppLanguage.preferenceKey)
    defer { defaults.set(previousLanguage, forKey: AppLanguage.preferenceKey) }
    for (language, availableHosts) in [(AppLanguage.english, [host]), (.vietnamese, [replacement])] {
      defaults.set(language.rawValue, forKey: AppLanguage.preferenceKey)
      let view = NSHostingView(rootView: TaskPinPreview(
        pin: pin, hosts: availableHosts,
        connect: { _, _ in XCTFail("Preview started a connection") },
        removed: { XCTFail("Preview removed the pin") }
      )
      .environment(\.appServices, services)
      .frame(width: 600, height: 420)
      .background(Color(nsColor: .windowBackgroundColor)))
      view.frame = NSRect(x: 0, y: 0, width: 600, height: 420)
      let window = NSWindow(contentRect: view.frame, styleMask: [.titled], backing: .buffered, defer: false)
      window.contentView = view
      window.orderFrontRegardless()
      defer { window.orderOut(nil) }
      RunLoop.main.run(until: Date().addingTimeInterval(0.2))
      view.layoutSubtreeIfNeeded()

      if let evidenceDirectory {
        let bitmap = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
        view.cacheDisplay(in: view.bounds, to: bitmap)
        let data = try XCTUnwrap(bitmap.representation(using: .png, properties: [:]))
        try data.write(to: URL(fileURLWithPath: evidenceDirectory).appendingPathComponent("pin-\(language.rawValue).png"))
      }
    }
  }
}
