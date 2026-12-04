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
      try await registry.grantSession(peerID: peerID, sessionID: record.id, expectedEpoch: connected.epoch, capabilities: [.sessionMetadata, .rdpSnapshot, .rdpInput],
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

  enum RDPMetadataPermissionChange: CaseIterable {
    case viewOnly, disableRDPInput
  }

  @Test(arguments: ["sessions_list", "sessions_status", "access_status"], RDPMetadataPermissionChange.allCases)
  func metadataFenceRejectsStaleRDPInputAdvertisementAcrossPermissionChanges(
    tool: String, change: RDPMetadataPermissionChange
  ) async throws {
    try await checkRDPMetadataFence(
      tool: tool, change: change, capabilities: [.sessionMetadata, .rdpSnapshot, .rdpInput]
    )
  }

  @Test(arguments: [true, false])
  func accessStatusFencesGlobalRDPInputPermissionWithoutInputGrant(hasMetadataGrant: Bool) async throws {
    try await checkRDPMetadataFence(
      tool: "access_status", change: .disableRDPInput, capabilities: hasMetadataGrant ? [.sessionMetadata] : []
    )
  }

  private func checkRDPMetadataFence(
    tool: String, change: RDPMetadataPermissionChange, capabilities: Set<MCPCapability>
  ) async throws {
    let directory = "/tmp/mrw-\(UUID().uuidString)"
    let path = directory + "/mcp.sock"
    let service = MCPAgentService(
      socketPath: path,
      permissions: .init(isEnabled: true, allowRDPSnapshot: true, allowRDPInput: true),
      authenticator: MetadataPeer()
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

    let registry = service.registry
    let record = await registry.register(protocolKind: .rdp, sharingAlias: "RDP")
    let epoch = UUID()
    await registry.updateState(sessionID: record.id, state: .connected, newEpoch: epoch)
    let grantID: UUID?
    if capabilities.isEmpty {
      grantID = nil
    } else {
      grantID = try await service.grantSession(
        peerID: peerID, sessionID: record.id, expectedEpoch: epoch,
        capabilities: capabilities, durationSeconds: 60
      ).id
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
    switch change {
    case .viewOnly: await service.updateSessionViewOnly(sessionID: record.id, isViewOnly: true)
    case .disableRDPInput: await service.setRDPInputEnabled(false)
    }
    server.pauseWritesForTesting(false)

    let bytes = try await readMetadataLine(fd)
    #expect(!String(decoding: bytes, as: UTF8.self).contains("rdp.input"))
    let reply = try MCPJSONValue.parse(bytes).value
    #expect(reply["id"] == 3)
    let result = try #require(reply["result"])
    let itemsKey = tool == "sessions_list" ? "items" : "sharedSessions"
    if tool == "sessions_status" {
      #expect(result == MCPToolResult.error("ACCESS_DENIED").jsonValue)
    } else {
      let status = try metadataBody(result)
      #expect(status[itemsKey] == [])
      if tool == "access_status" {
        #expect(status["permissions"]?["allowRDPInput"] == .bool(false))
      }
    }

    if let grantID {
      try socket.write(contentsOf: Data((request.setting("id", to: 4).compactText + "\n").utf8))
      let followUp = try MCPJSONValue.parse(await readMetadataLine(fd)).value
      #expect(followUp["id"] == 4)
      let status = try metadataBody(#require(followUp["result"]))
      let session = tool == "sessions_status" ? status : status[itemsKey]?.arrayValue?.first
      #expect(session?["sessionId"] == .string(record.id.uuidString))
      #expect(session?["grantId"] == .string(grantID.uuidString))
      let surviving = capabilities.subtracting([.rdpInput]).map(\.rawValue).sorted()
      #expect(session?["capabilities"] == .array(surviving.map(MCPJSONValue.string)))
      if tool == "access_status" {
        #expect(status["permissions"]?["allowRDPInput"] == .bool(change == .viewOnly))
      }
    }
    await service.shutdown()
  }

  @Test
  func metadataFenceRechecksGrantExpiryAfterAcquiringRDPPermissionLock() async throws {
    let directory = "/tmp/mrw-\(UUID().uuidString)"
    let path = directory + "/mcp.sock"
    let clock = TestClock()
    let service = MCPAgentService(
      socketPath: path,
      permissions: .init(isEnabled: true, allowRDPSnapshot: true, allowRDPInput: true),
      clock: clock, authenticator: MetadataPeer()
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
    _ = try await readMetadataLine(fd)
    _ = try await readMetadataLine(fd)

    let registry = service.registry
    let record = await registry.register(protocolKind: .rdp, sharingAlias: "RDP")
    let epoch = UUID()
    await registry.updateState(sessionID: record.id, state: .connected, newEpoch: epoch)
    let grant = try await service.grantSession(
      peerID: peerID, sessionID: record.id, expectedEpoch: epoch,
      capabilities: [.sessionMetadata, .rdpSnapshot, .rdpInput], durationSeconds: 2
    )

    let atRDPFence = DispatchSemaphore(value: 0)
    await service.setBeforeMetadataRDPFenceForTesting { atRDPFence.signal() }
    defer { Task { await service.setBeforeMetadataRDPFenceForTesting(nil) } }
    server.pauseWritesForTesting(true)
    try socket.write(contentsOf: Data("""
      {"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"sessions_list"}}

      """.utf8))
    let deadline = ContinuousClock.now + .seconds(3)
    while !server.hasQueuedFencedFrameForTesting(peerID) {
      try #require(ContinuousClock.now < deadline)
      try await Task.sleep(for: .milliseconds(5))
    }

    let permissionFence = await service.rdpInputPermissionFenceForTesting
    let lockHeld = DispatchSemaphore(value: 0)
    let releaseLock = DispatchSemaphore(value: 0)
    defer { releaseLock.signal() }
    DispatchQueue.global().async {
      permissionFence.withLockUnchecked { _ in
        lockHeld.signal()
        #expect(releaseLock.wait(timeout: .now() + 3) == .success)
      }
    }
    func waitForSignal(_ semaphore: DispatchSemaphore) async -> Bool {
      await withCheckedContinuation { continuation in
        DispatchQueue.global().async {
          continuation.resume(returning: semaphore.wait(timeout: .now() + 3) == .success)
        }
      }
    }
    try #require(await waitForSignal(lockHeld))
    server.pauseWritesForTesting(false)
    try #require(await waitForSignal(atRDPFence))
    clock.advance(by: grant.expiresAtNanoseconds + 1)
    releaseLock.signal()

    let bytes = try await readMetadataLine(fd)
    let wire = String(decoding: bytes, as: UTF8.self)
    #expect(!wire.contains(record.id.uuidString))
    #expect(!wire.contains("rdp.input"))
    let reply = try MCPJSONValue.parse(bytes).value
    #expect(reply["id"] == 3)
    let body = try metadataBody(#require(reply["result"]))
    #expect(body["items"] == [])
    await service.shutdown()
  }

  @Test
  func perPeerOverflowReturnsBusyWithoutDisconnectingAndReservesLeaseRelease() async throws {
    try await verifyLeaseReleaseUnderLoad(writesPaused: false)
  }

  @Test
  func backpressuredOutboundQueueDropsBusyAndWokenLeaseExpiredWithoutDisconnectAndReservesCleanupReply() async throws {
    try await verifyLeaseReleaseUnderLoad(writesPaused: true)
  }

  @Test
  func dispatchedInputYieldingBeforeFinishFrameDoesNotDiscardQueuedReleaseReply() async throws {
    try await verifyLeaseReleaseUnderLoad(writesPaused: true, pauseDispatchedReply: true)
  }

  @Test
  func reservedCleanupByteLimitScalesWithMaxIncomingFrameBytesAndDropsOverflowWithoutDisconnect() async throws {
    let directory = "/tmp/mrw-\(UUID().uuidString)"
    let path = directory + "/mcp.sock"
    let connectedID = OSAllocatedUnfairLock<MCPSocketServer.ConnectionID?>(initialState: nil)
    let server = MCPSocketServer(
      socketPath: path,
      limits: .init(maxIncomingFrameBytes: 4_096, maxOutboundQueuedFrames: 16, maxOutboundQueuedBytes: 10_000),
      clock: TestClock(), authenticator: MetadataPeer(),
      onConnect: { id, _ in connectedID.withLock { $0 = id } }
    )
    defer {
      server.stop()
      try? FileManager.default.removeItem(atPath: directory)
    }
    try server.start()
    let socket = FileHandle(fileDescriptor: try connectSocket(path), closeOnDealloc: true)
    try await waitForOverflowCondition { connectedID.withLock { $0 != nil } }
    let id = try #require(connectedID.withLock { $0 })
    server.pauseWritesForTesting(true)

    let normal = Data(repeating: 120, count: 4_500)
    let firstCleanup = Data(repeating: 97, count: 8_359)
    let secondCleanup = Data(repeating: 98, count: 13_311)
    for _ in 0..<2 {
      try #require(server.sendWithResult(normal, to: id, overflowPolicy: .disconnect) == .enqueued)
    }
    #expect(server.outboundQueuedByteCountForTesting(id) == 9_002)
    for cleanup in [firstCleanup, secondCleanup] {
      try #require(server.sendWithResult(cleanup, to: id, overflowPolicy: .reservedCleanup) == .enqueued)
    }
    #expect(server.sendWithResult(secondCleanup, to: id, overflowPolicy: .reservedCleanup) == .dropped)
    #expect(server.outboundQueuedFrameCountForTesting(id) == 4)

    server.pauseWritesForTesting(false)
    for frame in [normal, normal, firstCleanup, secondCleanup] {
      #expect(try await readMetadataLine(socket.fileDescriptor) == frame + Data([10]))
    }
  }

  @Test
  func byteSaturatedOutboundQueuePreservesLargeIDAuthorizedLeaseReleaseReplies() async throws {
    let directory = "/tmp/mrw-\(UUID().uuidString)"
    let path = directory + "/mcp.sock"
    let service = MCPAgentService(
      socketPath: path, permissions: .init(isEnabled: true, allowRDPSnapshot: true, allowRDPInput: true),
      clock: TestClock(), authenticator: MetadataPeer()
    )
    defer { try? FileManager.default.removeItem(atPath: directory) }
    await service.start()
    let listenError = await service.snapshot().listenError
    let server = try #require(await service.socketServerForTesting, Comment(rawValue: listenError ?? "Missing MCP listener"))
    defer { server.stop() }

    let socket = try await initializeOverflowClient(path)
    try sendOverflowFrames([overflowCall("sessions_list", id: 2)], to: socket)
    try await waitForOverflowCondition { await service.snapshot().pendingApproval != nil }
    let approval = try #require(await service.snapshot().pendingApproval)
    await service.resolveApproval(id: approval.id, allow: true)
    let approvalReply = try await readOverflowReply(socket)
    try #require(approvalReply["result"]?["isError"] == false)

    let session = NativeRdpSession(
      configuration: .init(host: "fixture.invalid", username: "fixture", credentialRefID: nil),
      certificateVerifier: UnusedCertificateVerifier(), credentialResolver: UnusedCredentialResolver()
    )
    defer { withExtendedLifetime(session) {} }
    session.deliverTestFrame(.init(width: 10, height: 7, bytesPerRow: 40, data: Data(count: 280)))
    let frame = try #require(session.latestFrameSnapshot())
    let (gate, release) = AsyncStream<Void>.makeStream()
    defer { release.finish() }
    let registry = service.registry
    let record = await registry.register(protocolKind: .rdp)
    let epoch = UUID()
    await registry.updateState(sessionID: record.id, state: .connected, newEpoch: epoch, rdpSession: session,
                               epochIsLive: OSAllocatedUnfairLock(initialState: true))
    await service.setRDPInputTransportForTesting(MockBusyRDPTransport(frame: frame, gate: gate), sessionID: record.id)
    let grant = try await service.grantSession(
      peerID: approval.peerID, sessionID: record.id, expectedEpoch: epoch,
      capabilities: [.sessionMetadata, .rdpSnapshot, .rdpInput], durationSeconds: 60
    )
    let common = args(record, epoch: epoch).setting("grantId", to: .string(grant.id.uuidString))
    let acquire = common.setting("actionId", to: .string(UUID().uuidString)).setting("durationMs", to: 10_000)
    try sendOverflowFrames([overflowCall("rdp_lease_acquire", id: 3, arguments: acquire)], to: socket)
    let leaseResult = try #require(try await readOverflowReply(socket)["result"])
    let leaseID = try #require(try metadataBody(leaseResult)["leaseId"])
    let lease = common.setting("leaseId", to: leaseID)

    let completions = OSAllocatedUnfairLock(initialState: [OutboundCompletion]())
    await service.setOnFinishFrameSendForTesting { reply, policy, result in
      guard let reply else { return }
      completions.withLock { $0.append((reply, policy, result)) }
    }
    server.pauseWritesForTesting(true)
    let padding = String(repeating: "x", count: 174_285)
    let notification = Data(("{\"jsonrpc\":\"2.0\",\"method\":\"test/pad\",\"params\":\"" + padding + "\"}").utf8)
    for _ in 0..<6 {
      try #require(server.send(notification, to: approval.peerID))
    }
    #expect(server.outboundQueuedFrameCountForTesting(approval.peerID) == 6)
    #expect(server.outboundQueuedByteCountForTesting(approval.peerID) > 1_045_000)

    let newlineID = String(repeating: "\n", count: 30_000)
    let releaseIDs: [MCPJSONValue] = [.string(String(repeating: "a", count: 8_192)), .string(newlineID)]
    for (index, id) in releaseIDs.enumerated() {
      if index == 0 {
        let request = overflowCall("rdp_lease_release", id: 0, arguments: lease).setting("id", to: id)
        try sendOverflowFrames([request], to: socket)
      } else {
        // Two-byte escapes fit the incoming frame limit and expand to six bytes in the reply.
        let escapedNewlineID = String(repeating: "\\n", count: 30_000)
        let rawSecondRequest = """
          {"jsonrpc":"2.0","id":"\(escapedNewlineID)","method":"tools/call","params":{"name":"rdp_lease_release","arguments":\(lease.compactText)}}

          """
        try socket.write(contentsOf: Data(rawSecondRequest.utf8))
      }
      try await waitForOverflowCondition { completions.withLock { $0.count > index } }
      let completion = completions.withLock { $0[index] }
      #expect(completion.reply["id"] == id)
      try #require(completion.policy == .reservedCleanup && completion.result == .enqueued)
      #expect(server.outboundQueuedFrameCountForTesting(approval.peerID) == 7 + index)
      #expect(await service.snapshot().activeRDPLeases.isEmpty)
    }
    #expect(server.outboundQueuedByteCountForTesting(approval.peerID) > 1_048_576 + 180_000)
    let snapshot = await service.snapshot()
    #expect(snapshot.connectedPeers.count == 1)
    #expect(snapshot.grants.map(\.id) == [grant.id])

    server.pauseWritesForTesting(false)
    for _ in 0..<6 {
      #expect(try await readMetadataLine(socket.fileDescriptor) == notification + Data([10]))
    }
    for id in releaseIDs {
      let reply = try await readOverflowReply(socket)
      #expect(reply["id"] == id)
      let result = try #require(reply["result"])
      #expect(try metadataBody(result)["state"] == "released")
    }
    await service.shutdown()
  }

  private func verifyLeaseReleaseUnderLoad(writesPaused: Bool, pauseDispatchedReply: Bool = false) async throws {
    let directory = "/tmp/mrw-\(UUID().uuidString)"
    let path = directory + "/mcp.sock"
    let service = MCPAgentService(
      socketPath: path, permissions: .init(isEnabled: true, allowRDPSnapshot: true, allowRDPInput: true),
      clock: TestClock(), authenticator: MetadataPeer()
    )
    defer { try? FileManager.default.removeItem(atPath: directory) }
    await service.start()
    let listenError = await service.snapshot().listenError
    let server = try #require(await service.socketServerForTesting, Comment(rawValue: listenError ?? "Missing MCP listener"))
    defer { server.stop() }
    let socket = try await initializeOverflowClient(path)
    try sendOverflowFrames([overflowCall("sessions_list", id: 2)], to: socket)
    try await waitForOverflowCondition { await service.snapshot().pendingApproval != nil }
    let approval = try #require(await service.snapshot().pendingApproval)
    await service.resolveApproval(id: approval.id, allow: true)
    let approvalReply = try await readOverflowReply(socket)
    try #require(approvalReply["result"]?["isError"] == false)

    let session = NativeRdpSession(
      configuration: .init(host: "fixture.invalid", username: "fixture", credentialRefID: nil),
      certificateVerifier: UnusedCertificateVerifier(), credentialResolver: UnusedCredentialResolver()
    )
    defer { withExtendedLifetime(session) {} }
    session.deliverTestFrame(.init(width: 10, height: 7, bytesPerRow: 40, data: Data(count: 280)))
    let frame = try #require(session.latestFrameSnapshot())
    let (gate, release) = AsyncStream<Void>.makeStream()
    defer { release.finish() }
    let transport = MockBusyRDPTransport(frame: frame, gate: gate)
    let registry = service.registry
    let record = await registry.register(protocolKind: .rdp)
    let epoch = UUID()
    await registry.updateState(sessionID: record.id, state: .connected, newEpoch: epoch, rdpSession: session,
                               epochIsLive: OSAllocatedUnfairLock(initialState: true))
    await service.setRDPInputTransportForTesting(transport, sessionID: record.id)
    let grant = try await service.grantSession(
      peerID: approval.peerID, sessionID: record.id, expectedEpoch: epoch,
      capabilities: [.sessionMetadata, .rdpSnapshot, .rdpInput], durationSeconds: 60
    )
    let common = args(record, epoch: epoch).setting("grantId", to: .string(grant.id.uuidString))
    let acquire = common.setting("actionId", to: .string(UUID().uuidString)).setting("durationMs", to: 10_000)
    try sendOverflowFrames([overflowCall("rdp_lease_acquire", id: 3, arguments: acquire)], to: socket)
    let leaseResult = try #require(try await readOverflowReply(socket)["result"])
    let leaseID = try #require(try metadataBody(leaseResult)["leaseId"])
    try sendOverflowFrames([overflowCall("rdp_screenshot", id: 4, arguments: common.removing("grantId"))], to: socket)
    let screenshot = try await readOverflowReply(socket)
    let blocks = try #require(screenshot["result"]?["content"]?.arrayValue)
    try #require(blocks.count == 2)
    let metadata = try metadataBody(["content": [blocks[1]]])

    let lease = common.setting("leaseId", to: leaseID)
    var input = lease.setting("x", to: 0).setting("y", to: 0).setting("timeoutMs", to: 10_000)
    for key in ["observationId", "geometryGeneration", "contentGeneration"] {
      input = input.setting(key, to: try #require(metadata[key]))
    }
    let completions = OSAllocatedUnfairLock(initialState: [OutboundCompletion]())
    await service.setOnFinishFrameSendForTesting { reply, policy, result in
      guard let reply else { return }
      completions.withLock { $0.append((reply, policy, result)) }
    }
    func expectSend(
      _ id: MCPJSONValue, _ policy: MCPSocketServer.SendOverflowPolicy, _ result: MCPSocketServer.SendResult
    ) async throws -> MCPJSONValue {
      try await waitForOverflowCondition {
        completions.withLock { $0.contains { $0.reply["id"] == id } }
      }
      let completion = try #require(completions.withLock { $0.first { $0.reply["id"] == id } })
      #expect(completion.policy == policy)
      #expect(completion.result == result)
      return completion.reply
    }
    func expectPeer(frames: Int, leases: Int) async {
      #expect(server.outboundQueuedFrameCountForTesting(approval.peerID) == frames)
      let snapshot = await service.snapshot()
      #expect(snapshot.connectedPeers.count == 1)
      #expect(snapshot.grants.map(\.id) == [grant.id])
      #expect(snapshot.activeRDPLeases.count == leases)
    }
    func drainReplies(cleanupIDs: [Int]) async throws {
      var pingIDs: Set<String> = []
      for _ in 20...35 {
        let ping = try await readOverflowReply(socket)
        pingIDs.insert(try #require(ping["id"]).compactText)
      }
      #expect(pingIDs == Set((20...35).map(String.init)))
      for id in cleanupIDs {
        let cleanup = try await readOverflowReply(socket)
        #expect(cleanup["id"] == .number(String(id)))
        #expect(try metadataBody(#require(cleanup["result"]))["state"] == "released")
      }
      await expectPeer(frames: 0, leases: 0)
    }
    let booleanRelease = overflowCall("rdp_lease_release", id: 570).setting("id", to: true)
    if writesPaused {
      server.pauseWritesForTesting(true)
      for start in [20, 28] {
        let pings: [MCPJSONValue] = (start..<(start + 8)).map {
          ["jsonrpc": "2.0", "id": .number(String($0)), "method": "ping"]
        }
        try sendOverflowFrames(pings, to: socket)
        try await waitForOverflowCondition {
          let count = await service.outstandingFrameCountForTesting
          return count == 0 && server.outboundQueuedFrameCountForTesting(approval.peerID) == start - 12
        }
      }
    }
    let moveIDs = writesPaused ? 50...58 : 10...18
    let moves = moveIDs.map { id in
      overflowCall("rdp_move_mouse", id: id, arguments: input.setting("actionId", to: .string(UUID().uuidString)))
    }
    if pauseDispatchedReply {
      let pausedReply = OSAllocatedUnfairLock<MCPJSONValue?>(initialState: nil)
      let (resumeGate, resume) = AsyncStream<Void>.makeStream()
      defer { resume.finish() }
      await service.setAfterSessionHandleBeforeFinishFrameForTesting { _, reply in
        guard let reply, reply["id"] == 50 else { return }
        pausedReply.withLock { $0 = reply }
        for await _ in resumeGate {}
      }
      release.finish()
      try sendOverflowFrames([moves[0]], to: socket)
      try await waitForOverflowCondition { pausedReply.withLock { $0 != nil } }
      let dispatched = try #require(pausedReply.withLock { $0?["result"] })
      try #require(dispatched["isError"] == false)
      try #require(try metadataBody(dispatched)["state"] == "dispatched")
      await expectPeer(frames: 16, leases: 1)

      try sendOverflowFrames([overflowCall("rdp_lease_release", id: 59, arguments: lease)], to: socket)
      _ = try await expectSend(59, .reservedCleanup, .enqueued)
      await expectPeer(frames: 17, leases: 0)
      resume.finish()
      _ = try await expectSend(50, .dropWithoutDisconnect, .dropped)
      #expect(await service.outstandingFrameCountForTesting == 0)
      await expectPeer(frames: 17, leases: 0)

      server.pauseWritesForTesting(false)
      try await drainReplies(cleanupIDs: [59])
      await service.shutdown()
      return
    }

    if writesPaused {
      try sendOverflowFrames([
        overflowCall("rdp_lease_release", id: 570, arguments: "bad"), booleanRelease,
      ], to: socket)
      _ = try await expectSend(570, .dropWithoutDisconnect, .dropped)
      _ = try await expectSend(.null, .dropWithoutDisconnect, .dropped)
      await expectPeer(frames: 16, leases: 1)
    }
    if writesPaused {
      try sendOverflowFrames([try #require(moves.first)], to: socket)
      try await waitForOverflowCondition { transport.didDispatch.withLock { $0 } }
      try sendOverflowFrames(Array(moves[1..<8]), to: socket)
    } else {
      try sendOverflowFrames(Array(moves.prefix(8)), to: socket)
    }
    try await waitForOverflowCondition {
      let count = await service.outstandingFrameCountForTesting
      return count == 8 && transport.didDispatch.withLock { $0 }
    }

    if writesPaused {
      try sendOverflowFrames([try #require(moves.last)], to: socket)
      // The socket handles these lines in order, so completion of 580 also fences the BUSY reply.
      try sendOverflowFrames([booleanRelease, overflowCall("rdp_lease_release", id: 580, arguments: "bad")],
                             to: socket)
      _ = try await expectSend(580, .dropWithoutDisconnect, .dropped)
      await expectPeer(frames: 16, leases: 1)
      for (id, arguments) in [
        (581, common), (582, lease.setting("leaseId", to: .string(UUID().uuidString))),
      ] {
        try sendOverflowFrames([overflowCall("rdp_lease_release", id: id, arguments: arguments)], to: socket)
        _ = try await expectSend(.number(String(id)), .dropWithoutDisconnect, .dropped)
        await expectPeer(frames: 16, leases: 1)
      }
      #expect(completions.withLock { $0.filter { $0.reply["id"] == .null }.count } == 1)

      try sendOverflowFrames([overflowCall("rdp_lease_release", id: 59, arguments: lease)], to: socket)
      _ = try await expectSend(59, .reservedCleanup, .enqueued)
      try await waitForOverflowCondition { await service.outstandingFrameCountForTesting == 1 }
      await expectPeer(frames: 17, leases: 0)

      release.finish()
      let retry = moves[0].setting("id", to: 500)
      for id in [50, 500] as [MCPJSONValue] {
        if id == 500 { try sendOverflowFrames([retry], to: socket) }
        let reply = try await expectSend(id, .dropWithoutDisconnect, .dropped)
        let result = try #require(reply["result"])
        #expect(result["isError"] == true)
        let failure = try metadataBody(result)
        #expect(failure["code"] == "OUTCOME_UNKNOWN")
        #expect(failure["effect"] == "unknown")
        #expect(await service.outstandingFrameCountForTesting == 0)
        await expectPeer(frames: 17, leases: 0)
      }

      try sendOverflowFrames([["jsonrpc": "2.0", "id": 590, "method": "ping"]], to: socket)
      _ = try await expectSend(590, .disconnect, .dropped)
      await expectPeer(frames: 17, leases: 0)

      try sendOverflowFrames([overflowCall("rdp_lease_release", id: 60, arguments: lease)], to: socket)
      _ = try await expectSend(60, .reservedCleanup, .enqueued)
      await expectPeer(frames: 18, leases: 0)

      try sendOverflowFrames([overflowCall("rdp_lease_release", id: 61, arguments: lease)], to: socket)
      _ = try await expectSend(61, .reservedCleanup, .dropped)
      await expectPeer(frames: 18, leases: 0)

      server.pauseWritesForTesting(false)
      try await drainReplies(cleanupIDs: [59, 60])
      await service.shutdown()
      return
    }

    try sendOverflowFrames([try #require(moves.last), overflowCall("sessions_list", id: 19)], to: socket)
    let structured = try await readOverflowReply(socket)
    try #require(structured["id"] == 18)
    let result = try #require(structured["result"])
    #expect(result["isError"] == true)
    let failure = try metadataBody(result)
    #expect(failure["code"] == "BUSY")
    #expect(failure["effect"] == "none")
    let plain = try await readOverflowReply(socket)
    #expect(plain["id"] == 19)
    #expect(plain["result"] == MCPToolResult.error("BUSY").jsonValue)
    let saturated = await service.snapshot()
    #expect(saturated.connectedPeers.count == 1)
    #expect(saturated.grants.map(\.id) == [grant.id])
    #expect(await service.outstandingFrameCountForTesting == 8)

    try sendOverflowFrames([overflowCall("rdp_lease_release", id: 20, arguments: lease)], to: socket)
    // Revocation can wake queued input calls before the release reply is emitted.
    var releaseReply: MCPJSONValue?
    for _ in 0..<9 {
      let reply = try await readOverflowReply(socket)
      if reply["id"] == 20 {
        releaseReply = reply
        break
      }
    }
    let released = try #require(releaseReply?["result"])
    #expect(released["isError"] == false)
    #expect(try metadataBody(released)["state"] == "released")
    release.finish()
    try await waitForOverflowCondition { await service.outstandingFrameCountForTesting == 0 }
    await service.shutdown()
  }

  @Test
  func connectionApprovalExpiresAtDeadlineAndFreesGlobalSlots() async throws {
    let directory = "/tmp/mrw-\(UUID().uuidString)"
    let path = directory + "/mcp.sock"
    let service = MCPAgentService(socketPath: path, permissions: .init(isEnabled: true), authenticator: MetadataPeer())
    defer { try? FileManager.default.removeItem(atPath: directory) }
    await service.start()
    let listenError = await service.snapshot().listenError
    let server = try #require(await service.socketServerForTesting, Comment(rawValue: listenError ?? "Missing MCP listener"))
    defer { server.stop() }

    var sockets: [FileHandle] = []
    for _ in 0..<4 { sockets.append(try await initializeOverflowClient(path)) }
    for (index, socket) in sockets.enumerated() {
      try sendOverflowFrames((10...17).map { overflowCall("sessions_list", id: $0) }, to: socket)
      try await waitForOverflowCondition { await service.outstandingFrameCountForTesting == (index + 1) * 8 }
      if index == 0 {
        try await waitForOverflowCondition { await service.snapshot().pendingApproval != nil }
      }
    }
    let fifth = try await initializeOverflowClient(path, pipelined: [overflowCall("sessions_list", id: 100)])
    let busy = try await readOverflowReply(fifth)
    #expect(busy["id"] == 100)
    #expect(busy["result"] == MCPToolResult.error("BUSY").jsonValue)
    #expect(await service.snapshot().connectedPeers.count == 5)
    #expect(await service.outstandingFrameCountForTesting == 32)
    try sendOverflowFrames([["jsonrpc": "2.0", "id": 102, "method": "ping"]], to: fifth)
    let ping = try await readOverflowReply(fifth)
    #expect(ping == ["jsonrpc": "2.0", "id": 102, "error": ["code": .number("-32000"), "message": "BUSY"]])

    await service.rescheduleApprovalDeadlinesForTesting(in: 30_000_000)
    try await waitForOverflowCondition { await service.outstandingFrameCountForTesting == 0 }
    #expect(await service.snapshot().pendingApproval == nil)
    for _ in 0..<8 {
      let reply = try await readOverflowReply(sockets[0])
      #expect(reply["result"] == MCPToolResult.error("ACCESS_DENIED").jsonValue)
    }
    let previous = await service.snapshot()
    try sendOverflowFrames([overflowCall("sessions_list", id: 101)], to: fifth)
    try await waitForOverflowCondition {
      let snapshot = await service.snapshot()
      return snapshot.pendingApproval != nil
    }
    let pending = try #require(await service.snapshot().pendingApproval)
    #expect(previous.connectedPeers.contains { $0.id == pending.peerID && !$0.isApproved })
    #expect(await service.outstandingFrameCountForTesting == 1)
    withExtendedLifetime(sockets) {}
    withExtendedLifetime(fifth) {}
    await service.shutdown()
  }

  @Test
  func resolveApprovalAfterMonotonicDeadlineRejectsInsteadOfApproving() async throws {
    let directory = "/tmp/mrw-\(UUID().uuidString)"
    let path = directory + "/mcp.sock"
    let clock = TestClock()
    let service = MCPAgentService(
      socketPath: path, permissions: .init(isEnabled: true), clock: clock, authenticator: MetadataPeer()
    )
    defer { try? FileManager.default.removeItem(atPath: directory) }
    await service.start()
    let listenError = await service.snapshot().listenError
    let server = try #require(await service.socketServerForTesting, Comment(rawValue: listenError ?? "Missing MCP listener"))
    defer { server.stop() }

    let socket = try await initializeOverflowClient(path)
    try sendOverflowFrames([overflowCall("sessions_list", id: 2)], to: socket)
    try await waitForOverflowCondition { await service.snapshot().pendingApproval != nil }
    let approval = try #require(await service.snapshot().pendingApproval)
    clock.advance(by: 30_000_000_000)
    await service.resolveApproval(id: approval.id, allow: true)
    let snapshot = await service.snapshot()
    #expect(snapshot.pendingApproval == nil)
    #expect(snapshot.connectedPeers.first?.isApproved == false)
    let reply = try await readOverflowReply(socket)
    #expect(reply["id"] == 2)
    #expect(reply["result"] == MCPToolResult.error("ACCESS_DENIED").jsonValue)
    await service.shutdown()
  }

  private func initializeOverflowClient(
    _ path: String, pipelined: [MCPJSONValue] = []
  ) async throws -> FileHandle {
    let socket = FileHandle(fileDescriptor: try connectSocket(path), closeOnDealloc: true)
    try sendOverflowFrames([
      ["jsonrpc": "2.0", "id": 1, "method": "initialize", "params": [
        "protocolVersion": "2025-06-18", "capabilities": [:],
        "clientInfo": ["name": "test", "version": "1"],
      ]],
    ], to: socket)
    let reply = try await readOverflowReply(socket)
    try #require(reply["id"] == 1 && reply["result"] != nil)
    let initialized: MCPJSONValue = ["jsonrpc": "2.0", "method": "notifications/initialized"]
    if pipelined.isEmpty {
      try sendOverflowFrames([initialized, ["jsonrpc": "2.0", "id": "init-sync", "method": "ping"]], to: socket)
      let sync = try await readOverflowReply(socket)
      try #require(sync["id"] == "init-sync")
    } else {
      try sendOverflowFrames([initialized] + pipelined, to: socket)
    }
    return socket
  }

  private func overflowCall(_ name: String, id: Int, arguments: MCPJSONValue = [:]) -> MCPJSONValue {
    ["jsonrpc": "2.0", "id": .number(String(id)), "method": "tools/call",
     "params": ["name": .string(name), "arguments": arguments]]
  }

  private func sendOverflowFrames(_ frames: [MCPJSONValue], to socket: FileHandle) throws {
    try socket.write(contentsOf: Data((frames.map(\.compactText).joined(separator: "\n") + "\n").utf8))
  }

  private func readOverflowReply(_ socket: FileHandle) async throws -> MCPJSONValue {
    try MCPJSONValue.parse(await readMetadataLine(socket.fileDescriptor)).value
  }

  private func waitForOverflowCondition(_ predicate: () async -> Bool) async throws {
    let deadline = ContinuousClock.now + .seconds(3)
    while !(await predicate()) {
      try #require(ContinuousClock.now < deadline)
      try await Task.sleep(for: .milliseconds(5))
    }
  }

  private typealias OutboundCompletion = (
    reply: MCPJSONValue, policy: MCPSocketServer.SendOverflowPolicy, result: MCPSocketServer.SendResult
  )

  private final class MockBusyRDPTransport: MCPRDPInputTransport {
    let transportID = UUID()
    let isViewOnly = false
    let isControlCleanupLocked = false
    let localInputGeneration: UInt64 = 0
    let didDispatch = OSAllocatedUnfairLock(initialState: false)
    let preempted = OSAllocatedUnfairLock(initialState: false)
    private let frame: (frame: RdpFramebuffer, geometryGeneration: UInt64, contentGeneration: UInt64)
    private let gate: AsyncStream<Void>

    init(frame: (frame: RdpFramebuffer, geometryGeneration: UInt64, contentGeneration: UInt64), gate: AsyncStream<Void>) {
      self.frame = frame
      self.gate = gate
    }

    func latestFrameSnapshot() -> (frame: RdpFramebuffer, geometryGeneration: UInt64, contentGeneration: UInt64)? {
      frame
    }

    func acquireMCPInputFence(expectedLocalInputGeneration: UInt64?) -> UInt64? { 1 }

    func dispatchMCPInput(
      _ messages: [RdpHelperMessage], fenceGeneration: UInt64,
      expectedGeometryGeneration: UInt64, expectedContentGeneration: UInt64,
      withAuthorizationFence: @escaping @Sendable ((@escaping @Sendable () -> RdpInputDispatchOutcome?) -> RdpInputDispatchOutcome?) -> RdpInputDispatchOutcome?
    ) async -> RdpInputDispatchOutcome {
      didDispatch.withLock { $0 = true }
      for await _ in gate {}
      return preempted.withLock { $0 } ? .uncertain : .dispatched
    }

    func preemptMCPInputAndReleaseHeld() -> Bool {
      preempted.withLock { $0 = true }
      return true
    }
  }

  private func metadataBody(_ result: MCPJSONValue) throws -> MCPJSONValue {
    let body = try #require(result["content"]?.arrayValue?.first?["text"]?.stringValue)
    return try MCPJSONValue.parse(Data(body.utf8)).value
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

  @Test func rdpInputRequiresBothPermissionsAndFreshConsent() async throws {
    let service = enabledService()
    let peer = client()
    await attach(service, peer)
    try await approve(service, peer, expectedItems: [])
    let registry = service.registry
    let session = await registry.register(protocolKind: .rdp)
    let epoch = UUID()
    await registry.updateState(sessionID: session.id, state: .connected, newEpoch: epoch)
    let readCapabilities: Set<MCPCapability> = [.sessionMetadata, .rdpSnapshot]
    func share() async throws -> MCPSessionGrant {
      try await service.grantSession(
        peerID: peer.peerID, sessionID: session.id, expectedEpoch: epoch,
        capabilities: readCapabilities.union([.rdpInput]), durationSeconds: 60
      )
    }

    await service.setRDPInputEnabled(true)
    await #expect(throws: MCPLiveSessionRegistry.SharingError.peerNotApproved) { try await share() }
    await service.setRDPInputEnabled(false)
    await service.setRDPSnapshotsEnabled(true)
    await #expect(throws: MCPLiveSessionRegistry.SharingError.peerNotApproved) { try await share() }
    await service.setRDPInputEnabled(true)
    await #expect(throws: MCPLiveSessionRegistry.SharingError.invalidCapabilities) {
      try await service.grantSession(
        peerID: peer.peerID, sessionID: session.id, expectedEpoch: epoch,
        capabilities: [.sessionMetadata, .rdpInput], durationSeconds: 60
      )
    }
    let first = try await share()
    #expect(first.remainingLeaseAllowance == 1)
    #expect(await registry.consumeLeaseAllowance(grantID: first.id))
    #expect(!(await registry.consumeLeaseAllowance(grantID: first.id)))
    await service.updateSessionViewOnly(sessionID: session.id, isViewOnly: true)
    let viewOnly = await service.snapshot()
    #expect(viewOnly.sessions.first?.state == .connected)
    #expect(viewOnly.sessions.first?.isViewOnly == true)
    #expect(viewOnly.grants.first?.id == first.id)
    #expect(viewOnly.grants.first?.capabilities == readCapabilities)
    #expect(viewOnly.grants.first?.remainingLeaseAllowance == 0)
    await #expect(throws: MCPLiveSessionRegistry.SharingError.viewOnly) { try await share() }

    await service.updateSessionViewOnly(sessionID: session.id, isViewOnly: false)
    let replacement = try await share()
    #expect(replacement.id != first.id)
    #expect(replacement.remainingLeaseAllowance == 1)
    await service.setRDPInputEnabled(false)
    let updated = await service.snapshot()
    #expect(updated.grants.first?.capabilities == readCapabilities)
    #expect(updated.grants.first?.remainingLeaseAllowance == 0)
    #expect(!updated.permissions.allowRDPInput)

    await service.setRDPInputEnabled(true)
    _ = try await share()
    await service.setRDPSnapshotsEnabled(false)
    let snapshotsDisabled = await service.snapshot()
    #expect(!snapshotsDisabled.permissions.allowRDPInput)
    #expect(snapshotsDisabled.grants.first?.capabilities == readCapabilities)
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
    let grantID = try #require(record.shareGrantID)
    #expect(try json(allowed)["grantId"] == .string(grantID.uuidString))
    let listed = try await json(call(service, "sessions_list", peer))
    #expect(listed["items"]?.arrayValue?.first?["grantId"] == .string(grantID.uuidString))
    let access = try await json(call(service, "access_status", peer))
    #expect(access["sharedSessions"]?.arrayValue?.first?["grantId"] == .string(grantID.uuidString))
    #expect(access["sharedSessions"]?.arrayValue?.first?["label"] == nil)
    #expect(await call(service, "sessions_status", peer, args(record, sessionID: UUID())) == .error("ACCESS_DENIED"))
    let unshared = await service.registry.register(protocolKind: .ssh)
    await service.registry.updateState(sessionID: unshared.id, state: .connected)
    #expect(await call(service, "sessions_status", peer, args(unshared)) == .error("ACCESS_DENIED"))
    #expect(await call(service, "sessions_status", peer, args(record).setting("password", to: .string(secret)))
            == .error("INVALID_REQUEST"))
    _ = await call(service, secret, peer)
    let activity = await service.snapshot().activity
    #expect(Set(activity.map(\.outcome.rawValue)) == ["allowed", "denied", "error"])
    #expect(Set(activity.map(\.tool)) == ["sessions_status", "sessions_list", "access_status"])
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
