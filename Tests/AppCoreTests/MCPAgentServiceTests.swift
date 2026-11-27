import Darwin
import Foundation
import os
import Testing
@testable import AppCore

struct MCPAgentServiceTests {
  @Test func disabledByDefaultAndUnsharedSessionsAreInvisible() async throws {
    let service = MCPAgentService(socketPath: "")
    let record = await service.registry.register(protocolKind: .ssh, sharingAlias: "Private alias")
    await service.registry.updateState(sessionID: record.id, state: .connected)
    await service.start()
    let snapshot = await service.snapshot()
    #expect(!snapshot.isEnabled && !snapshot.isListening)
    let peer = client()
    #expect(await call(service, "access_status", peer) == .error("DISABLED"))
    #expect(await call(service, "sessions_list", peer) == .error("DISABLED"))

    await service.setEnabled(true)
    await attach(service, peer)
    let status = try json(await call(service, "access_status", peer))
    #expect(status["sharedSessions"] == [])
    #expect(status["peerId"] == .string(peer.peerID.uuidString))
    try await approve(service, peer, expectedItems: [])
    let approvedStatus = try json(await call(service, "access_status", peer))
    #expect(approvedStatus["sharedSessions"] == [])
    await service.shutdown()
  }

  @Test func productionSharingAndEpochRotation() async throws {
    let registry = MCPLiveSessionRegistry()
    let peerID = UUID()
    let record = await registry.register(
      protocolKind: .rdp, sharingAlias: "\n" + String(repeating: "é", count: 90) + "\u{0}",
      environmentTag: " PrOd ", isViewOnly: true
    )
    #expect(record.state == .connecting)
    #expect(record.sharingAlias.unicodeScalars.count == 80)
    #expect(!record.sharingAlias.contains("\n"))
    await registry.updateState(sessionID: record.id, state: .connected)
    let connected = try #require(await registry.allSessions().first)
    await #expect(throws: MCPLiveSessionRegistry.SharingError.productionOverrideRequired) {
      try await registry.grantSession(peerID: peerID, sessionID: record.id, expectedEpoch: connected.epoch, capabilities: [.sessionMetadata], durationSeconds: 900)
    }
    await #expect(throws: MCPLiveSessionRegistry.SharingError.viewOnly) {
      try await registry.grantSession(peerID: peerID, sessionID: record.id, expectedEpoch: connected.epoch, capabilities: [.sessionMetadata, .rdpInput],
                                    durationSeconds: 900, allowProductionOverride: true)
    }
    await #expect(throws: MCPLiveSessionRegistry.SharingError.metadataRequired) {
      try await registry.grantSession(peerID: peerID, sessionID: record.id, expectedEpoch: connected.epoch, capabilities: [.rdpSnapshot],
                                    durationSeconds: 900, allowProductionOverride: true)
    }
    await #expect(throws: MCPLiveSessionRegistry.SharingError.invalidDuration) {
      try await registry.grantSession(peerID: peerID, sessionID: record.id, expectedEpoch: connected.epoch, capabilities: [.sessionMetadata],
                                    durationSeconds: 901, allowProductionOverride: true)
    }
    let grant = try await registry.grantSession(
      peerID: peerID, sessionID: record.id, expectedEpoch: connected.epoch, capabilities: [.sessionMetadata], durationSeconds: 900,
      allowProductionOverride: true
    )
    #expect(await registry.sharedSessions(for: peerID).count == 1)
    await registry.updateState(sessionID: record.id, state: .disconnected)
    let disconnected = try #require(await registry.allSessions().first)
    #expect(disconnected.epoch != grant.epoch)
    #expect(await registry.activeGrants().isEmpty)
    #expect(await registry.sharedSessions(for: peerID).isEmpty)
    await registry.updateState(sessionID: record.id, state: .connected)
    let reconnected = try #require(await registry.allSessions().first)
    let regranted = try await registry.grantSession(
      peerID: peerID, sessionID: record.id, expectedEpoch: reconnected.epoch, capabilities: [.sessionMetadata], durationSeconds: 900,
      allowProductionOverride: true
    )
    #expect(regranted.epoch != disconnected.epoch)
    #expect(regranted.epoch != grant.epoch)
    #expect(await registry.authorizedSession(peerID: peerID, sessionID: record.id, epoch: grant.epoch,
                                             requiredCapabilities: [.sessionMetadata]) == nil)
  }

  @Test func eachAttachmentNeedsConsentAndItsOwnGrant() async throws {
    let service = enabledService()
    let first = client()
    let second = client()
    await attach(service, first)
    try await approve(service, first, expectedItems: [])
    let record = try await share(service, with: second)
    let grants = await service.snapshot().grants
    #expect(grants.map(\.peerID) == [second.peerID])

    #expect(try json(await call(service, "sessions_list", first))["items"] == [])
    #expect(try json(await call(service, "access_status", first))["sharedSessions"] == [])
    #expect(await call(service, "sessions_status", first, args(record)) == .error("ACCESS_DENIED"))
    let items = try json(await call(service, "sessions_list", second))["items"]?.arrayValue
    #expect(items?.first?["sessionId"] == .string(record.id.uuidString))
    let status = try json(await call(service, "access_status", second))
    #expect(status["sharedSessions"]?.arrayValue?.first?["sessionId"] == .string(record.id.uuidString))
    #expect(status["sharedSessions"]?.arrayValue?.first?["label"] == nil)
    #expect(!(await call(service, "sessions_status", second, args(record))).isError)

    await service.registry.updateState(sessionID: record.id, state: .disconnected)
    #expect(await service.snapshot().grants.isEmpty)
    #expect(await call(service, "sessions_status", second, args(record)) == .error("ACCESS_DENIED"))
    await service.registry.updateState(sessionID: record.id, state: .connected)
    let reconnected = try #require(await service.registry.allSessions().first)
    let renewed = try await service.grantSession(
      peerID: second.peerID, sessionID: record.id, expectedEpoch: reconnected.epoch, capabilities: [.sessionMetadata], durationSeconds: 60
    )
    #expect(await call(service, "sessions_status", second, args(record)) == .error("STALE_EPOCH"))
    #expect(!(await call(service, "sessions_status", second, args(record, epoch: renewed.epoch))).isError)

    await service.disconnectPeer(second.peerID)
    #expect(await service.registry.activeGrants().isEmpty)
    #expect(await call(service, "sessions_status", second, args(record)) == .error("ACCESS_DENIED"))
    await service.shutdown()
  }

  @Test func staleConsentCannotGrantAfterReconnect() async throws {
    let service = enabledService()
    let peer = client()
    let record = try await share(service, with: peer)
    await service.registry.updateState(sessionID: record.id, state: .disconnected)
    let disconnected = try #require(await service.registry.allSessions().first)
    await #expect(throws: MCPLiveSessionRegistry.SharingError.sessionNotConnected) {
      try await service.grantSession(
        peerID: peer.peerID, sessionID: record.id, expectedEpoch: disconnected.epoch,
        capabilities: [.sessionMetadata], durationSeconds: 60
      )
    }
    await service.registry.updateState(sessionID: record.id, state: .connected)
    await #expect(throws: MCPLiveSessionRegistry.SharingError.staleEpoch) {
      try await service.grantSession(
        peerID: peer.peerID, sessionID: record.id, expectedEpoch: record.epoch,
        capabilities: [.sessionMetadata], durationSeconds: 60
      )
    }
    #expect(await service.registry.activeGrants().isEmpty)
    await service.shutdown()
  }

  enum MetadataChange: Sendable { case none, revoke, replaceGrant, rotateEpoch }

  @Test(arguments: ["sessions_list", "access_status", "sessions_status"],
        [MetadataChange.none, .revoke, .replaceGrant, .rotateEpoch])
  func metadataIsFencedAtFrameSend(tool: String, change: MetadataChange) async throws {
    let service = enabledService()
    let peer = client()
    let record = try await share(service, with: peer, alias: "Fenced alias")
    let arguments = tool == "sessions_status" ? args(record) : [:]
    let prepared = await service.callTool(tool, arguments: arguments, client: peer, deferMetadata: true)
    #expect(!prepared.isError)
    if change == .rotateEpoch {
      await service.registry.updateState(sessionID: record.id, state: .connected, newEpoch: UUID())
    }
    if change == .replaceGrant || change == .rotateEpoch {
      let current = try #require(await service.registry.allSessions().first)
      try await service.grantSession(
        peerID: peer.peerID, sessionID: record.id, expectedEpoch: current.epoch,
        capabilities: [.sessionMetadata], durationSeconds: 60
      )
    } else if change == .revoke {
      await service.revokeGrants(sessionID: record.id)
    }

    let reply: MCPJSONValue = ["jsonrpc": "2.0", "id": 1, "result": prepared.jsonValue]
    let emitted = OSAllocatedUnfairLock<MCPJSONValue?>(initialState: nil)
    let sent = await service.emitFrame(peer.peerID, reply: reply) { frame in
      emitted.withLock { $0 = frame }
      return true
    }
    #expect(sent)
    let frame = try #require(emitted.withLock { $0 })
    #expect(frame["id"] == 1)
    let entry = try #require(await service.snapshot().activity.last)
    #expect(entry.tool == tool)
    if change == .none {
      #expect(frame.compactText.contains(record.id.uuidString))
      #expect(frame.compactText.contains(record.epoch.uuidString))
      #expect(entry.outcome == .allowed)
      let target = tool == "sessions_status" ? String(record.id.uuidString.prefix(8)) : "none"
      #expect(entry.sessionIDShort == target)
      await service.shutdown()
      return
    }
    #expect(!frame.compactText.contains(record.id.uuidString))
    #expect(!frame.compactText.contains(record.epoch.uuidString))
    #expect(!frame.compactText.contains(record.sharingAlias))
    #expect(entry.sessionIDShort == "none")
    if tool == "sessions_status" {
      #expect(frame["result"] == MCPToolResult.error("ACCESS_DENIED").jsonValue)
      #expect(entry.outcome == .denied)
    } else {
      let body = try #require(frame["result"]?["content"]?.arrayValue?.first?["text"]?.stringValue)
      let status = try MCPJSONValue.parse(Data(body.utf8)).value
      #expect(status[tool == "sessions_list" ? "items" : "sharedSessions"] == [])
    }
    await service.shutdown()
  }

  #if DEBUG
  enum MetadataDelivery: CaseIterable {
    case allowed, revoke, replaceGrant, expire, rotateEpoch, disconnect, stop
  }

  @Test(arguments: ["sessions_list", "sessions_status", "access_status"], MetadataDelivery.allCases)
  func metadataIsFencedAtFirstSocketWrite(tool: String, delivery: MetadataDelivery) async throws {
    let directory = "/tmp/mrw-\(UUID().uuidString)"
    let path = directory + "/mcp.sock"
    let clock = TestClock()
    let service = MCPAgentService(
      socketPath: path, permissions: .init(isEnabled: true), clock: clock, authenticator: MetadataPeer()
    )
    defer { try? FileManager.default.removeItem(atPath: directory) }
    await service.start()
    let server = try #require(await service.socketServerForTesting)
    defer { server.stop() }
    let fd = try connectSocket(path)
    let socket = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
    let snapshots = await service.onSnapshotChange
    try socket.write(contentsOf: Data("""
      {"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}
      {"jsonrpc":"2.0","method":"notifications/initialized"}
      {"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"sessions_list"}}

      """.utf8))
    let prompt = try await pendingApproval(in: snapshots)
    let peerID = prompt.peerID
    await service.resolveApproval(id: prompt.id, allow: true)
    // One read per line preserves a following line if replies arrive together.
    _ = try await readMetadataLine(fd)
    _ = try await readMetadataLine(fd)
    await service.clearActivity()

    let registry = service.registry
    let alias = "TITLE_CANARY at internal-host.example"
    let record = await registry.register(protocolKind: .ssh, sharingAlias: alias)
    let epoch = UUID()
    await registry.updateState(sessionID: record.id, state: .connected, newEpoch: epoch)
    let grant = try await service.grantSession(
      peerID: peerID, sessionID: record.id, expectedEpoch: epoch,
      capabilities: [.sessionMetadata], durationSeconds: 2
    )
    var secondID: UUID?
    if tool != "sessions_status" {
      let second = await registry.register(protocolKind: .ssh, sharingAlias: "SECOND_CANARY")
      let secondEpoch = UUID()
      await registry.updateState(sessionID: second.id, state: .connected, newEpoch: secondEpoch)
      try await service.grantSession(
        peerID: peerID, sessionID: second.id, expectedEpoch: secondEpoch,
        capabilities: [.sessionMetadata], durationSeconds: 60
      )
      secondID = second.id
    }
    server.pauseWritesForTesting(true)
    let request: MCPJSONValue = [
      "jsonrpc": "2.0", "id": 3, "method": "tools/call",
      "params": ["name": .string(tool), "arguments": tool == "sessions_status" ? args(record, epoch: epoch) : [:]],
    ]
    try socket.write(contentsOf: Data((request.compactText + "\n").utf8))
    let deadline = ContinuousClock.now + .seconds(3)
    while !server.hasQueuedFencedFrameForTesting(peerID) {
      try #require(ContinuousClock.now < deadline)
      try await Task.sleep(for: .milliseconds(5))
    }
    #expect(await service.snapshot().activity.allSatisfy { $0.tool != tool })
    switch delivery {
    case .allowed: break
    case .revoke: await service.revokeGrant(grantID: grant.id)
    case .replaceGrant:
      try await service.grantSession(
        peerID: peerID, sessionID: record.id, expectedEpoch: epoch,
        capabilities: [.sessionMetadata], durationSeconds: 2
      )
    case .expire: clock.advance(by: grant.expiresAtNanoseconds)
    case .rotateEpoch: await registry.updateState(sessionID: record.id, state: .connected, newEpoch: UUID())
    case .disconnect: await registry.updateState(sessionID: record.id, state: .disconnected)
    case .stop: await service.stopAgents()
    }
    server.pauseWritesForTesting(false)
    let bytes = try await readMetadataLine(fd)
    let snapshot = try await waitForSnapshot(in: snapshots) { $0.activity.contains { $0.tool == tool } }
    let entry = try #require(snapshot.activity.last { $0.tool == tool })
    let wire = String(decoding: bytes, as: UTF8.self)
    if delivery == .allowed {
      #expect(wire.contains(record.id.uuidString))
      if let secondID { #expect(wire.contains(secondID.uuidString)) }
      #expect(entry.outcome == .allowed)
    } else {
      for canary in [record.id.uuidString, epoch.uuidString, "TITLE_CANARY", "internal-host.example"] {
        #expect(!wire.contains(canary))
      }
      if let secondID { #expect(!wire.contains(secondID.uuidString)) }
      #expect(!wire.contains("SECOND_CANARY"))
      #expect(entry.sessionIDShort == "none")
      if delivery == .stop {
        #expect(bytes.isEmpty)
        #expect(entry.errorCode == "STOPPED")
        #expect(entry.byteCount == 0)
      } else {
        let reply = try MCPJSONValue.parse(bytes).value
        #expect(reply["id"] == 3)
        let result = try #require(reply["result"])
        #expect(entry.byteCount == result.compactText.utf8.count)
        if tool == "sessions_status" {
          #expect(result == MCPToolResult.error("ACCESS_DENIED").jsonValue)
          #expect(entry.outcome == .denied)
        } else {
          let body = try #require(result["content"]?.arrayValue?.first?["text"]?.stringValue)
          let status = try MCPJSONValue.parse(Data(body.utf8)).value
          #expect(status[tool == "sessions_list" ? "items" : "sharedSessions"] == [])
          #expect(entry.outcome == .allowed)
        }
      }
    }
    await service.shutdown()
  }

  private func readMetadataLine(_ fd: Int32) async throws -> Data {
    let deadline = ContinuousClock.now + .seconds(3)
    var data = Data()
    while data.last != 10 {
      var byte: UInt8 = 0
      let count = Darwin.recv(fd, &byte, 1, MSG_DONTWAIT)
      if count == 0 { return data }
      if count == 1 {
        data.append(byte)
      } else {
        try #require(errno == EAGAIN || errno == EINTR)
        try #require(ContinuousClock.now < deadline)
        try await Task.sleep(for: .milliseconds(5))
      }
    }
    return data
  }

  private struct MetadataPeer: MCPPeerAuthenticator {
    func authenticate(socketFD: Int32) -> MCPAuthenticatedPeer? {
      .init(executablePath: "/test/metadata")
    }
  }
  #endif

  @Test func stopCancelsApprovalAndKeepsStatusAvailable() async throws {
    let service = enabledService()
    let record = try await share(service, with: client())
    #expect(await service.snapshot().grants.count == 1)
    let first = client()
    await attach(service, first)
    let snapshots = await service.onSnapshotChange
    async let waiting = call(service, "sessions_status", first, args(record))
    let prompt: MCPApprovalQueue<MCPApprovalPrompt>.Entry
    do {
      prompt = try await pendingApproval(in: snapshots)
    } catch {
      await service.shutdown()
      throw error
    }
    await service.stopAgents()
    await service.resolveApproval(id: prompt.id, allow: true)
    #expect(await waiting == .error("STOPPED"))
    let state = await service.snapshot()
    #expect(state.pendingApproval == nil)
    #expect(state.connectedPeers.isEmpty)
    #expect(await service.registry.activeGrants().isEmpty)
    let second = client()
    await attach(service, second)
    let status = try json(await call(service, "access_status", second))
    #expect(status["emergencyStopped"] == true)
    #expect(status["sharedSessions"] == [])
    #expect(await call(service, "sessions_list", second) == .error("STOPPED"))
    await service.shutdown()
  }

  @Test func expiryRevocationAndGuessesUseTheSameDenial() async throws {
    let clock = TestClock()
    let service = enabledService(clock: clock)
    let peer = client()
    let active = try await share(service, with: peer, durationSeconds: 1)
    let unshared = await service.registry.register(protocolKind: .ssh)
    #expect(!(await call(service, "sessions_status", peer, args(active))).isError)
    #expect(await call(service, "sessions_status", peer, args(active, epoch: UUID())) == .error("STALE_EPOCH"))
    let guessed = await call(service, "sessions_status", peer, args(active, sessionID: UUID()))
    #expect(guessed == .error("ACCESS_DENIED"))
    #expect(await call(service, "sessions_status", peer, args(unshared)) == guessed)
    clock.advance(by: 1_000_000_000)
    #expect(await call(service, "sessions_status", peer, args(active)) == guessed)
    #expect(await call(service, "sessions_status", peer, args(active, epoch: UUID())) == guessed)
    let grant = try await service.grantSession(
      peerID: peer.peerID, sessionID: active.id, expectedEpoch: active.epoch, capabilities: [.sessionMetadata], durationSeconds: 1
    )
    await service.revokeGrant(grantID: grant.id)
    #expect(await call(service, "sessions_status", peer, args(active)) == guessed)
    await service.shutdown()
  }

  @Test func activityContainsOnlyAllowlistedMetadataAndIsBounded() async throws {
    let service = enabledService()
    let alias = "CANARY_ALIAS_992"
    let secret = "CANARY_SECRET_993"
    let peer = client()
    let record = try await share(service, with: peer, alias: alias)
    let allowed = await call(service, "sessions_status", peer, args(record))
    #expect(!allowed.isError)
    #expect(try json(allowed)["label"] == .string(alias))
    #expect(await call(service, "sessions_status", peer, args(record, sessionID: UUID())) == .error("ACCESS_DENIED"))
    let unshared = await service.registry.register(protocolKind: .ssh)
    await service.registry.updateState(sessionID: unshared.id, state: .connected)
    #expect(await call(service, "sessions_status", peer, args(unshared)) == .error("ACCESS_DENIED"))
    #expect(await call(service, "sessions_status", peer, args(record).setting("password", to: .string(secret)))
            == .error("INVALID_REQUEST"))
    _ = await call(service, secret, peer)
    let activity = await service.snapshot().activity
    #expect(Set(activity.map(\.outcome.rawValue)) == ["allowed", "denied", "error"])
    #expect(Set(activity.map(\.tool)) == ["sessions_status", "sessions_list"])
    #expect(activity.allSatisfy { $0.peerIDShort == String(peer.peerID.uuidString.prefix(8)) && $0.byteCount > 0 })
    let denied = activity.filter { $0.outcome == .denied }
    #expect(denied.count == 2)
    #expect(denied.allSatisfy { $0.sessionIDShort == "none" })
    let description = String(reflecting: activity)
    for canary in [peer.reportedName, alias, secret] { #expect(!description.contains(canary)) }
    for _ in 0..<55 { _ = await call(service, "access_status", peer) }
    #expect(await service.snapshot().activity.count == 50)
    await service.clearActivity()
    #expect(await service.snapshot().activity.isEmpty)
    await service.shutdown()
  }

  @Test func socketHandshakeAndEOFCancelPendingConsent() async throws {
    let directory = "/tmp/mrw-\(UUID().uuidString)"
    let path = directory + "/mcp.sock"
    let executable = URL(fileURLWithPath: CommandLine.arguments[0]).standardizedFileURL
    _ = try #require(DarwinMCPPeerAuthenticator.signingIdentity(at: executable))
    let service = MCPAgentService(
      socketPath: path, authenticator: DarwinMCPPeerAuthenticator(expectedHelperURL: executable)
    )
    await service.setEnabled(true)
    defer { try? FileManager.default.removeItem(atPath: directory) }
    let listening = await service.snapshot()
    try #require(listening.isListening, "\(listening.listenError ?? "")")
    let snapshots = await service.onSnapshotChange
    let fd = try connectSocket(path)
    let socket = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
    let frames = [
      #"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"CANARY_CLIENT_NAME_991","version":"1"}}}"#,
      #"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
      #"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"sessions_list"}}"#,
    ]
    try socket.write(contentsOf: Data((frames.joined(separator: "\n") + "\n").utf8))
    let prompt = try await pendingApproval(in: snapshots)
    #expect(prompt.request.requestedTool == "sessions_list")
    try socket.close()
    try await waitForSnapshot(in: snapshots) { snapshot in
      snapshot.connectedPeers.isEmpty && snapshot.pendingApproval == nil
    }
    await service.resolveApproval(id: prompt.id, allow: true)
    #expect(await service.snapshot().connectedPeers.isEmpty)
    await service.shutdown()
    #expect(!FileManager.default.fileExists(atPath: path))
  }

  private func connectSocket(_ path: String) throws -> Int32 {
    let fd = socket(AF_UNIX, SOCK_STREAM, 0)
    try #require(fd >= 0)
    var address = sockaddr_un()
    address.sun_family = sa_family_t(AF_UNIX)
    let length = socklen_t(MemoryLayout<sockaddr_un>.size)
    address.sun_len = UInt8(length)
    withUnsafeMutableBytes(of: &address.sun_path) { bytes in
      bytes.copyBytes(from: path.utf8CString.map { UInt8(bitPattern: $0) })
    }
    var noSignal: Int32 = 1
    _ = setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &noSignal, socklen_t(MemoryLayout<Int32>.size))
    let status = withUnsafePointer(to: &address) {
      $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.connect(fd, $0, length) }
    }
    if status != 0 { close(fd) }
    try #require(status == 0)
    return fd
  }

  private func enabledService(clock: any MCPMonotonicClock = SystemMCPMonotonicClock()) -> MCPAgentService {
    MCPAgentService(socketPath: "", permissions: .init(isEnabled: true), clock: clock)
  }

  private func share(
    _ service: MCPAgentService, with peer: MCPClientIdentity, alias: String? = nil, durationSeconds: Int = 60
  ) async throws -> MCPLiveSessionRecord {
    let record = await service.registry.register(protocolKind: .ssh, sharingAlias: alias)
    await service.registry.updateState(sessionID: record.id, state: .connected)
    let connected = try #require(await service.registry.allSessions().first { $0.id == record.id })
    await attach(service, peer)
    try await approve(service, peer, expectedItems: [])
    try await service.grantSession(
      peerID: peer.peerID, sessionID: record.id, expectedEpoch: connected.epoch, capabilities: [.sessionMetadata], durationSeconds: durationSeconds
    )
    return try #require(await service.registry.sharedSessions(for: peer.peerID).first { $0.id == record.id })
  }

  private func client() -> MCPClientIdentity {
    .init(reportedName: "CANARY_CLIENT_NAME_991", executablePath: "/test/client", isInitialized: true)
  }

  private func attach(_ service: MCPAgentService, _ peer: MCPClientIdentity) async {
    await service.attachPeer(peer.peerID, executablePath: peer.executablePath)
  }

  private func approve(_ service: MCPAgentService, _ peer: MCPClientIdentity, expectedItems: [UUID]) async throws {
    let snapshots = await service.onSnapshotChange
    async let waiting = call(service, "sessions_list", peer)
    let prompt: MCPApprovalQueue<MCPApprovalPrompt>.Entry
    do {
      prompt = try await pendingApproval(in: snapshots)
    } catch {
      await service.shutdown()
      throw error
    }
    #expect(prompt.request.peerID == peer.peerID)
    #expect(prompt.request.executablePath == peer.executablePath)
    await service.resolveApproval(id: prompt.id, allow: true)
    let list = try json(await waiting)
    #expect(list["items"]?.arrayValue?.compactMap { $0["sessionId"]?.stringValue } == expectedItems.map(\.uuidString))
  }

  private func pendingApproval(
    in snapshots: AsyncStream<MCPAgentSnapshot>
  ) async throws -> MCPApprovalQueue<MCPApprovalPrompt>.Entry {
    let snapshot = try await waitForSnapshot(in: snapshots) { $0.pendingApproval != nil }
    return try #require(snapshot.pendingApproval)
  }

  @discardableResult
  private func waitForSnapshot(
    in snapshots: AsyncStream<MCPAgentSnapshot>,
    matching condition: @escaping @Sendable (MCPAgentSnapshot) -> Bool
  ) async throws -> MCPAgentSnapshot {
    try await withThrowingTaskGroup(of: MCPAgentSnapshot.self) { group in
      group.addTask {
        for await snapshot in snapshots where condition(snapshot) { return snapshot }
        throw ApprovalTimeout()
      }
      group.addTask {
        try await Task.sleep(for: .seconds(3))
        throw ApprovalTimeout()
      }
      defer { group.cancelAll() }
      return try #require(await group.next())
    }
  }

  private struct ApprovalTimeout: Error {}

  private func args(_ record: MCPLiveSessionRecord, sessionID: UUID? = nil, epoch: UUID? = nil) -> MCPJSONValue {
    ["sessionId": .string((sessionID ?? record.id).uuidString), "epoch": .string((epoch ?? record.epoch).uuidString)]
  }

  private func call(
    _ service: MCPAgentService, _ tool: String, _ peer: MCPClientIdentity, _ args: MCPJSONValue = [:]
  ) async -> MCPToolResult {
    await service.callTool(tool, arguments: args, client: peer)
  }

  private func json(_ result: MCPToolResult) throws -> MCPJSONValue {
    let body = try #require(result.content.first?["text"]?.stringValue)
    return try MCPJSONValue.parse(Data(body.utf8)).value
  }

  private final class TestClock: MCPMonotonicClock {
    private let now = OSAllocatedUnfairLock(initialState: UInt64(0))
    func nowNanoseconds() -> UInt64 { now.withLock { $0 } }
    func advance(by nanoseconds: UInt64) { now.withLock { $0 += nanoseconds } }
  }
}
