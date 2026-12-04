import Darwin
import Foundation
import os
import Testing
@testable import AppCore

#if DEBUG
struct MCPRDPInputLeaseTests {
  @Test func actionLimitIsSharedAcrossPeers() async throws {
    let fixture = try await Fixture()
    let action = UUID()
    let first = await fixture.acquire(action: action)
    _ = try leaseID(first)
    for _ in 1..<1024 {
      #expect(try code(await fixture.acquire()) == "LEASE_BUSY")
    }
    #expect(await fixture.acquire(action: action) == first)
    await fixture.agent.disconnectPeer(fixture.peer.peerID)
    let secondPeer = try await fixture.newPeer()
    let secondGrant = try await fixture.share(peer: secondPeer)
    #expect(try code(await fixture.acquire(grant: secondGrant, peer: secondPeer)) == "BUSY")
  }

  enum AcquisitionPause: CaseIterable {
    case beforeAuthorization, beforeConsumption, afterConsumption
  }

  @Test(arguments: [false, true], AcquisitionPause.allCases)
  func takeoverCancelsPendingAcquire(physicalInput: Bool, at phase: AcquisitionPause) async throws {
    let session = NativeRdpSession(
      configuration: .init(host: "fixture.invalid", username: "fixture", credentialRefID: nil),
      certificateVerifier: UnusedCertificateVerifier(), credentialResolver: UnusedCredentialResolver()
    )
    var fds: [Int32] = [0, 0]
    try #require(socketpair(AF_UNIX, SOCK_STREAM, 0, &fds) == 0)
    let channel = RdpHelperChannel(fd: fds[0])
    defer { channel.close(); close(fds[1]) }
    let helper = RdpHelperProcess(
      helperURL: URL(fileURLWithPath: "/unused"), host: "fixture", port: 3389,
      resolution: .init(width: 2, height: 2),
      callbacks: .init(onCertificate: { _, _ in }, onConnected: {}, onFrame: { _ in },
                       onEnded: { _, _, _ in }, onCrash: { _ in }), testChannel: channel
    )
    session.attachTestHelper(helper)
    session.deliverTestFrame(.init(width: 2, height: 2, bytesPerRow: 8, data: Data(count: 16)))
    let fixture = try await Fixture(session: session, epochIsLive: OSAllocatedUnfairLock(initialState: true))
    let (paused, signalPaused) = AsyncStream<Void>.makeStream()
    let (resume, signalResume) = AsyncStream<Void>.makeStream()
    defer { signalResume.finish() }
    let pause: @Sendable () async -> Void = {
      signalPaused.finish()
      for await _ in resume {}
    }
    switch phase {
    case .beforeAuthorization: await fixture.agent.setBeforeRDPInitialAuthorizationForTesting(pause)
    case .beforeConsumption: await fixture.agent.setBeforeRDPLeaseAllowanceConsumptionForTesting(pause)
    case .afterConsumption: await fixture.agent.setAfterRDPLeaseAllowanceConsumptionForTesting(pause)
    }
    let acquisition = Task {
      defer { signalPaused.finish() }
      return await fixture.acquire()
    }
    for await _ in paused {}
    let grant = await fixture.agent.registry.activeGrant(
      peerID: fixture.peer.peerID, sessionID: fixture.sessionID, epoch: fixture.epoch
    )
    #expect(grant?.remainingLeaseAllowance == (phase == .afterConsumption ? 0 : 1))
    #expect(await fixture.agent.snapshot().activeRDPLeases.isEmpty)
    if physicalInput {
      #expect(!session.preemptMCPInputAndReleaseHeldWithStatus().preempted)
    } else {
      await fixture.agent.takeControl(sessionID: fixture.sessionID)
    }
    signalResume.finish()
    #expect(try code(await acquisition.value) == "CANCELLED")
    #expect(await fixture.agent.snapshot().activeRDPLeases.isEmpty)
    #expect(helper.issueMCPFenceGeneration() == 1)
    _ = try leaseID(await fixture.acquire())
  }

  enum EnqueueRace: CaseIterable {
    case enqueueFirst, grantRevoked, publicRevoke, epochEnded, permissionDisabled, resized, contentChanged
    case chunkContentChanged, chunkObservationExpired
  }

  @Test(arguments: EnqueueRace.allCases)
  func authorizationAndFrameAreFencedThroughEnqueue(_ race: EnqueueRace) async throws {
    let session = NativeRdpSession(
      configuration: .init(host: "fixture.invalid", username: "fixture", credentialRefID: nil),
      certificateVerifier: UnusedCertificateVerifier(), credentialResolver: UnusedCredentialResolver()
    )
    var fds: [Int32] = [0, 0]
    try #require(socketpair(AF_UNIX, SOCK_STREAM, 0, &fds) == 0)
    let channel = RdpHelperChannel(fd: fds[0])
    defer { close(fds[1]); channel.close() }
    let written = OSAllocatedUnfairLock(initialState: [RdpHelperMessage]())
    let writerBlocked = OSAllocatedUnfairLock(initialState: false)
    let unblockWriter = DispatchSemaphore(value: 0)
    defer { unblockWriter.signal() }
    let marker = RdpHelperMessage.resize(width: 200, height: 200, scaleFactor: 100)
    let frame = RdpFramebuffer(width: 10, height: 7, bytesPerRow: 40, data: Data(count: 280))
    let helper = RdpHelperProcess(
      helperURL: URL(fileURLWithPath: "/unused"), host: "fixture", port: 3389,
      resolution: .init(width: 10, height: 7),
      callbacks: .init(onCertificate: { _, _ in }, onConnected: {}, onFrame: { _ in },
                       onEnded: { _, _, _ in }, onCrash: { _ in }),
      testChannel: channel, testSend: { [weak session] message in
        if (race == .enqueueFirst || race == .publicRevoke), message == marker {
          writerBlocked.withLock { $0 = true }
          #expect(unblockWriter.wait(timeout: .now() + 5) == .success)
          return true
        }
        let count = written.withLock {
          $0.append(message)
          return $0.count
        }
        if race == .chunkContentChanged, count == RdpHelperProcess.maxPendingMessages / 2 {
          session?.deliverTestFrame(frame)
        }
        return true
      }
    )
    session.attachTestHelper(helper)
    session.deliverTestFrame(frame)
    let live = OSAllocatedUnfairLock(initialState: true)
    let fixture = try await Fixture(session: session, epochIsLive: live)
    let lease = try leaseID(await fixture.acquire(duration: 10_000))
    let snapshot = try #require(session.latestFrameSnapshot())
    let observation = await fixture.observe(geometry: snapshot.geometryGeneration, content: snapshot.contentGeneration)
    if race == .chunkContentChanged || race == .chunkObservationExpired {
      if race == .chunkObservationExpired {
        session.beforeMCPInputAuthorizationForTesting = { [clock = fixture.clock] in
          if written.withLock({ !$0.isEmpty }) { clock.advance(2_000_000_001) }
        }
      }
      let input = fixture.input(lease, observation, ["text": .string(String(repeating: "a", count: 100))])
        .setting("geometryGeneration", to: .number(String(snapshot.geometryGeneration)))
        .setting("contentGeneration", to: .number(String(snapshot.contentGeneration)))
      let result = await fixture.call("rdp_type", input)
      #expect(try code(result) == "OUTCOME_UNKNOWN")
      #expect(try json(result)["effect"] == "unknown")
      #expect(written.withLock { $0.count } == RdpHelperProcess.maxPendingMessages / 2)
      if race == .chunkObservationExpired {
        #expect(session.latestFrameSnapshot()?.geometryGeneration == snapshot.geometryGeneration)
        #expect(session.latestFrameSnapshot()?.contentGeneration == snapshot.contentGeneration)
        #expect(!session.preemptMCPInputAndReleaseHeldWithStatus().preempted)
      }
      #expect(try json(await fixture.leaseCall("rdp_lease_status", lease))["state"] == "released")
      return
    }
    if race == .enqueueFirst || race == .publicRevoke {
      helper.resize(.init(width: 200, height: 200))
      try await fixture.wait { writerBlocked.withLock { $0 } }
    }
    let input = fixture.input(lease, observation, ["x": 1, "y": 1])
      .setting("geometryGeneration", to: .number(String(snapshot.geometryGeneration)))
      .setting("contentGeneration", to: .number(String(snapshot.contentGeneration)))
    let grantFence = try #require(await fixture.agent.registry.liveFence(forGrantID: fixture.grant.id))
    let permissionFence = await fixture.agent.rdpInputPermissionFenceForTesting
    let paused = OSAllocatedUnfairLock(initialState: false)
    let resume = DispatchSemaphore(value: 0)
    defer { resume.signal() }
    let pause: @Sendable () -> Void = {
      paused.withLock { $0 = true }
      #expect(resume.wait(timeout: .now() + 5) == .success)
    }
    if race == .enqueueFirst || race == .publicRevoke {
      session.beforeMCPInputEnqueueForTesting = pause
    } else {
      session.beforeMCPInputAuthorizationForTesting = pause
    }
    let action = Task { await fixture.call("rdp_move_mouse", input) }
    try await fixture.wait { paused.withLock { $0 } }

    switch race {
    case .enqueueFirst:
      let revocationBlocked = OSAllocatedUnfairLock<Bool?>(initialState: nil)
      let revoked = OSAllocatedUnfairLock(initialState: false)
      DispatchQueue.global().async {
        let granted = grantFence.withLockIfAvailable { $0 }
        revocationBlocked.withLock { $0 = granted == nil }
        grantFence.withLock { $0 = false }
        revoked.withLock { $0 = true }
      }
      try await fixture.wait { revocationBlocked.withLock { $0 != nil } }
      #expect(revocationBlocked.withLock { $0 } == true)
      #expect(live.withLockIfAvailable { $0 } == nil)
      #expect(permissionFence.withLockIfAvailable { $0 } == nil)
      #expect(!revoked.withLock { $0 })
      resume.signal()
      try await fixture.wait { revoked.withLock { $0 } }
      unblockWriter.signal()
      #expect(try code(await action.value) == "ACCESS_DENIED")
      #expect(written.withLock { $0.isEmpty })
    case .publicRevoke:
      resume.signal()
      await fixture.agent.revokeGrant(grantID: fixture.grant.id)
      unblockWriter.signal()
      let result = await action.value
      #expect(try code(result) == "ACCESS_DENIED")
      #expect(try json(result)["effect"] == "none")
      #expect(written.withLock { $0.isEmpty })
    case .chunkContentChanged, .chunkObservationExpired:
      Issue.record("Chunk test should have returned before setting the race hook")
    case .grantRevoked, .epochEnded, .permissionDisabled, .resized, .contentChanged:
      switch race {
      case .grantRevoked: grantFence.withLock { $0 = false }
      case .epochEnded: live.withLock { $0 = false }
      case .permissionDisabled: await fixture.agent.setRDPInputEnabled(false)
      case .resized: session.deliverTestFrame(.init(width: 12, height: 7, bytesPerRow: 48, data: Data(count: 336)))
      case .contentChanged: session.deliverTestFrame(frame)
      case .enqueueFirst, .publicRevoke, .chunkContentChanged, .chunkObservationExpired: break
      }
      resume.signal()
      let result = await action.value
      let stale = race == .resized || race == .contentChanged
      #expect(try code(result) == (stale ? "STALE_OBSERVATION" : "ACCESS_DENIED"))
      #expect(try json(result)["effect"] == "none")
      #expect(written.withLock { $0.isEmpty })
    }
  }

  enum WriteRace: CaseIterable {
    case replacedGrant, expiredLease, newFrame, expiredObservation, replacedObservation
    case observationAtCommit, leaseAtCommit, grantAtCommit, partialBatch, timeoutAtCommit

    var expectedCode: String {
      switch self {
      case .replacedGrant, .grantAtCommit: return "ACCESS_DENIED"
      case .expiredLease, .leaseAtCommit: return "LEASE_EXPIRED"
      case .newFrame, .expiredObservation, .observationAtCommit, .replacedObservation: return "STALE_OBSERVATION"
      case .partialBatch: return "OUTCOME_UNKNOWN"
      case .timeoutAtCommit: return "DEADLINE_EXCEEDED"
      }
    }
  }

  @Test(arguments: WriteRace.allCases)
  func revalidatesQueuedInputAtWriteBoundary(_ race: WriteRace) async throws {
    var fds: [Int32] = [0, 0]
    try #require(socketpair(AF_UNIX, SOCK_STREAM, 0, &fds) == 0)
    let channel = RdpHelperChannel(fd: fds[0])
    let receiver = RdpHelperChannel(fd: fds[1])
    let unblock = DispatchSemaphore(value: 0)
    defer { unblock.signal(); channel.close(); receiver.close() }
    let blocked = OSAllocatedUnfairLock(initialState: false)
    let marker = RdpHelperMessage.resize(width: 200, height: 200, scaleFactor: 100)
    let barrier = RdpHelperMessage.resize(width: 202, height: 200, scaleFactor: 100)
    let press = RdpHelperMessage.unicodeKey(codeUnit: 65, isKeyUp: false)
    let release = RdpHelperMessage.unicodeKey(codeUnit: 65, isKeyUp: true)
    let helper = RdpHelperProcess(
      helperURL: URL(fileURLWithPath: "/unused"), host: "fixture", port: 3389,
      resolution: .init(width: 10, height: 7),
      callbacks: .init(onCertificate: { _, _ in }, onConnected: {}, onFrame: { _ in },
                       onEnded: { _, _, _ in }, onCrash: { _ in }),
      testChannel: channel, testSend: { message in
        if message == (race == .partialBatch ? press : marker) {
          blocked.withLock { $0 = true }
          #expect(unblock.wait(timeout: .now() + 5) == .success)
        }
        return channel.send(message)
      }
    )
    let session = NativeRdpSession(
      configuration: .init(host: "fixture.invalid", username: "fixture", credentialRefID: nil),
      certificateVerifier: UnusedCertificateVerifier(), credentialResolver: UnusedCredentialResolver()
    )
    session.attachTestHelper(helper)
    let frame = RdpFramebuffer(width: 10, height: 7, bytesPerRow: 40, data: Data(count: 280))
    session.deliverTestFrame(frame)
    let fixture = try await Fixture(
      duration: race == .grantAtCommit ? 5 : 60, session: session,
      epochIsLive: OSAllocatedUnfairLock(initialState: true), observesRegistry: false
    )
    let lease = try leaseID(await fixture.acquire(duration: 10_000))
    let snapshot = try #require(session.latestFrameSnapshot())
    let observation = await fixture.observe(geometry: snapshot.geometryGeneration, content: snapshot.contentGeneration)
    let commitAdvance: UInt64
    switch race {
    case .observationAtCommit: commitAdvance = 2_000_000_001
    case .leaseAtCommit: commitAdvance = 10_000_000_000
    case .grantAtCommit: commitAdvance = 5_000_000_000
    case .timeoutAtCommit: commitAdvance = 1_001_000_000
    default: commitAdvance = 0
    }
    if commitAdvance > 0 {
      helper.beforeInFlightCommitForTesting = { [clock = fixture.clock] in clock.advance(commitAdvance) }
    }
    if race != .partialBatch {
      helper.resize(.init(width: 200, height: 200))
      try await fixture.wait { blocked.withLock { $0 } }
    }
    let input = fixture.input(lease, observation, race == .partialBatch ? ["text": "A"] : ["x": 1, "y": 1])
      .setting("geometryGeneration", to: .number(String(snapshot.geometryGeneration)))
      .setting("contentGeneration", to: .number(String(snapshot.contentGeneration)))
      .setting("timeoutMs", to: race == .timeoutAtCommit ? 1_000 : 10_000)
    let action = Task { await fixture.call(race == .partialBatch ? "rdp_type" : "rdp_click", input) }
    if race == .partialBatch {
      try await fixture.wait { blocked.withLock { $0 } }
    } else {
      try await fixture.wait { helper.pendingMCPMessageCountForTesting == 3 }
    }

    switch race {
    case .replacedGrant:
      _ = try await fixture.agent.registry.grantSession(
        peerID: fixture.peer.peerID, sessionID: fixture.sessionID, expectedEpoch: fixture.epoch,
        capabilities: [.sessionMetadata, .rdpSnapshot, .rdpInput], durationSeconds: 60
      )
    case .expiredLease: fixture.clock.advance(10_000_000_000)
    case .newFrame, .partialBatch: session.deliverTestFrame(frame)
    case .expiredObservation: fixture.clock.advance(2_000_000_001)
    case .replacedObservation:
      let replacement = await fixture.observe(geometry: snapshot.geometryGeneration, content: snapshot.contentGeneration)
      #expect(replacement != observation)
    case .observationAtCommit, .leaseAtCommit, .grantAtCommit, .timeoutAtCommit: break
    }
    unblock.signal()
    let result = await action.value
    #expect(try code(result) == race.expectedCode)
    #expect(try json(result)["effect"] == (race == .partialBatch ? "unknown" : "none"))

    if race == .timeoutAtCommit {
      #expect(await fixture.agent.snapshot().activeRDPLeases.map(\.id) == [lease])
      #expect(await fixture.call("rdp_click", input) == result)
    }
    helper.resize(.init(width: 202, height: 200))
    var pollDescriptor = pollfd(fd: fds[1], events: Int16(POLLIN), revents: 0)
    var received: [RdpHelperMessage] = []
    while received.last != barrier, received.count < 5 {
      try #require(poll(&pollDescriptor, 1, 3000) == 1)
      received.append(try #require(try receiver.receive()))
    }
    if race == .partialBatch {
      #expect(received == [press, .cleanupInput(id: 1, messages: [release]), barrier])
    } else {
      #expect(received == [marker, barrier])
    }
  }

  @Test func acquireRetryExclusivityAndFreshConsent() async throws {
    let fixture = try await Fixture()
    let action = UUID()
    let first = await fixture.acquire(action: action)
    let firstLease = try leaseID(first)
    #expect(await fixture.acquire(action: action) == first)
    #expect(try code(await fixture.acquire(action: action, duration: 999)) == "ACTION_ID_REUSED")
    #expect(try code(await fixture.acquire()) == "LEASE_BUSY")

    let secondPeer = try await fixture.newPeer()
    let secondGrant = try await fixture.share(peer: secondPeer)
    #expect(try code(await fixture.acquire(grant: secondGrant, peer: secondPeer)) == "LEASE_BUSY")
    #expect(try code(await fixture.leaseCall("rdp_lease_status", firstLease, grant: secondGrant, peer: secondPeer)) == "ACCESS_DENIED")
    #expect(try json(await fixture.leaseCall("rdp_lease_release", firstLease))["state"] == "released")
    #expect(try json(await fixture.leaseCall("rdp_lease_release", firstLease))["state"] == "released")
    #expect(try json(await fixture.leaseCall("rdp_lease_status", firstLease))["state"] == "released")
    #expect(try code(await fixture.acquire()) == "CONSENT_REQUIRED")
    #expect(await fixture.acquire(action: action) == first)

    let refreshed = try await fixture.share(peer: fixture.peer)
    #expect(try code(await fixture.acquire(action: action, grant: refreshed)) == "ACTION_ID_REUSED")
    let next = try leaseID(await fixture.acquire(grant: refreshed))
    await fixture.agent.takeControl(sessionID: fixture.sessionID)
    #expect(try json(await fixture.leaseCall("rdp_lease_status", next, grant: refreshed))["state"] == "released")
    #expect(try code(await fixture.acquire(grant: refreshed)) == "CONSENT_REQUIRED")
    #expect(await fixture.agent.snapshot().activity.contains { $0.tool == "take_control" })
    #expect(fixture.transport.preemptions == 2)
  }

  @Test func expiryClampsToGrantAndDoesNotRestoreConsent() async throws {
    let fixture = try await Fixture(duration: 3)
    #expect(try code(await fixture.acquire(duration: 30_001)) == "INVALID_REQUEST")
    #expect(try code(await fixture.acquire(duration: 0)) == "INVALID_REQUEST")
    let lease = try leaseID(await fixture.acquire(duration: 1_000))
    fixture.clock.advance(1_000_000_000)
    #expect(try json(await fixture.leaseCall("rdp_lease_status", lease))["state"] == "expired")
    #expect(try json(await fixture.leaseCall("rdp_lease_release", lease))["state"] == "released")
    #expect(try code(await fixture.acquire()) == "CONSENT_REQUIRED")

    let grant = try await fixture.share(peer: fixture.peer, duration: 1)
    _ = try leaseID(await fixture.acquire(duration: 30_000, grant: grant))
    fixture.clock.advance(1_000_000_000)
    #expect(await fixture.agent.snapshot().activeRDPLeases.isEmpty)
    #expect(fixture.transport.preemptions == 2)
  }

  @Test func deadlinePublishesWithoutAToolCall() async throws {
    let fixture = try await Fixture()
    let snapshots = await fixture.agent.onSnapshotChange
    _ = try leaseID(await fixture.acquire(duration: 25))
    fixture.clock.advance(25_000_000)
    try await fixture.wait { fixture.transport.preemptions == 1 }
    var iterator = snapshots.makeAsyncIterator()
    #expect(await iterator.next()?.activeRDPLeases.isEmpty == true)
  }

  @Test func pointerAndKeyboardSequences() async throws {
    let fixture = try await Fixture()
    let lease = try leaseID(await fixture.acquire())
    let observation = await fixture.observe()
    let click = fixture.input(lease, observation, ["x": 2, "y": 1, "count": 2, "button": "middle"])
    #expect(try json(await fixture.call("rdp_click", click))["effect"] == "dispatched")
    #expect(fixture.transport.messages.last == [
      .pointer(x: 6, y: 3, buttonFlags: 0), .pointer(x: 6, y: 3, buttonFlags: 9),
      .pointer(x: 6, y: 3, buttonFlags: 10), .pointer(x: 6, y: 3, buttonFlags: 9),
      .pointer(x: 6, y: 3, buttonFlags: 10),
    ])
    let move = fixture.input(lease, observation, ["x": 1, "y": 0])
    let dispatched = await fixture.call("rdp_move_mouse", move)
    #expect(!dispatched.isError)
    #expect(await fixture.call("rdp_move_mouse", move) == dispatched)
    #expect(fixture.transport.messages.count == 2)
    #expect(fixture.transport.messages.last == [.pointer(x: 3, y: 0, buttonFlags: 0)])
    #expect(try code(await fixture.call("rdp_move_mouse", move.setting("x", to: 2))) == "ACTION_ID_REUSED")
    #expect(!(await fixture.call("rdp_scroll", fixture.input(lease, observation, [
      "x": 0, "y": 0, "direction": "left", "amount": 2,
    ]))).isError)
    #expect(fixture.transport.messages.last == [
      .pointer(x: 0, y: 0, buttonFlags: 0), .pointer(x: 0, y: 0, buttonFlags: 0x80),
      .pointer(x: 0, y: 0, buttonFlags: 0x80),
    ])
    #expect(!(await fixture.call("rdp_drag", fixture.input(lease, observation, [
      "fromX": 2, "fromY": 1, "toX": 0, "toY": 0, "steps": 2, "button": "right",
    ]))).isError)
    #expect(fixture.transport.messages.last == [
      .pointer(x: 6, y: 3, buttonFlags: 0), .pointer(x: 6, y: 3, buttonFlags: 4),
      .pointer(x: 3, y: 1, buttonFlags: 0), .pointer(x: 0, y: 0, buttonFlags: 0), .pointer(x: 0, y: 0, buttonFlags: 8),
    ])
    #expect(!(await fixture.call("rdp_key", fixture.input(lease, observation, ["key": "f12", "modifiers": ["shift"]]))).isError)
    #expect(fixture.transport.messages.last?.count == 4)
    #expect(!(await fixture.call("rdp_type", fixture.input(lease, observation, ["text": "ệ"]))).isError)
    #expect(fixture.transport.messages.last == [.unicodeKey(codeUnit: 0x1EC7, isKeyUp: false),
                                                 .unicodeKey(codeUnit: 0x1EC7, isKeyUp: true)])
    #expect(await fixture.agent.snapshot().lastActingSessionID == fixture.sessionID)
  }

  @Test func staleFrameAndObservationFences() async throws {
    let fixture = try await Fixture(duration: 10)
    let lease = try leaseID(await fixture.acquire(duration: 10_000))
    let observation = await fixture.observe()
    let input = fixture.input(lease, observation, ["x": 1, "y": 1])
    for generations in [(2, 1), (1, 2), (0, 0)] {
      fixture.transport.setFrame(geometry: UInt64(generations.0), content: UInt64(generations.1))
      let call = input.setting("actionId", to: .string(UUID().uuidString))
      #expect(try code(await fixture.call("rdp_move_mouse", call)) == "STALE_OBSERVATION")
    }
    fixture.transport.setFrame(geometry: 1, content: 1)
    let forged = input.setting("geometryGeneration", to: 2)
    #expect(try code(await fixture.call("rdp_move_mouse", forged)) == "STALE_OBSERVATION")
    fixture.clock.advance(2_000_000_001)
    #expect(try code(await fixture.call("rdp_move_mouse", input.setting("actionId", to: .string(UUID().uuidString)))) == "STALE_OBSERVATION")
    let oldObservation = await fixture.observe()
    let replacement = try await fixture.share(peer: fixture.peer)
    let next = try leaseID(await fixture.acquire(grant: replacement))
    let wrongGrant = fixture.input(next, oldObservation, ["x": 1, "y": 1], grant: replacement)
    #expect(try code(await fixture.call("rdp_move_mouse", wrongGrant)) == "STALE_OBSERVATION")
    #expect(fixture.transport.messages.isEmpty)
  }

  @Test func validationAndActivityKeepPayloadPrivate() async throws {
    let fixture = try await Fixture()
    let lease = try leaseID(await fixture.acquire())
    let observation = await fixture.observe()
    let password = "CANARY_PASSWORD_833"
    let key = "CANARY_KEY_791"
    let badX = 784625
    let cases: [(String, MCPJSONValue, String)] = [
      ("rdp_type", ["text": .string(password + "\u{85}")], "INVALID_REQUEST"),
      ("rdp_type", ["text": "😀"], "UNAVAILABLE"),
      ("rdp_key", ["key": .string(key)], "UNSUPPORTED_KEY"),
      ("rdp_key", ["key": "a", "modifiers": ["shift", "shift"]], "INVALID_REQUEST"),
      ("rdp_move_mouse", ["x": .number(String(badX)), "y": 1], "INVALID_REQUEST"),
      ("rdp_move_mouse", ["x": 0, "y": 1, "unknown": true], "INVALID_REQUEST"),
    ]
    for (tool, payload, expected) in cases {
      let result = await fixture.call(tool, fixture.input(lease, observation, payload))
      #expect(try code(result) == expected)
      #expect(try json(result)["effect"] == "none")
      for canary in [password, key, String(badX), Fixture.alias] {
        #expect(!result.jsonValue.compactText.contains(canary))
      }
    }
    #expect(!(await fixture.call("rdp_type", fixture.input(lease, observation, ["text": .string(password)]))).isError)
    let activity = String(describing: await fixture.agent.snapshot().activity)
    for canary in [password, key, String(badX), Fixture.alias] { #expect(!activity.contains(canary)) }
  }

  @Test func viewOnlyTransportAndUnapprovedPeerCannotAcquire() async throws {
    let fixture = try await Fixture()
    let unapproved = MCPClientIdentity(executablePath: "/test/unapproved", isInitialized: true)
    await fixture.agent.attachPeer(unapproved.peerID, executablePath: unapproved.executablePath)
    #expect(try code(await fixture.acquire(peer: unapproved)) == "ACCESS_DENIED")
    fixture.transport.setViewOnly(true)
    #expect(try code(await fixture.acquire()) == "VIEW_ONLY")
    fixture.transport.setViewOnly(false)
    _ = try leaseID(await fixture.acquire())
  }

  @Test(arguments: [false, true])
  func localHeldInputBlocksLeaseAcquireUntilReleased(mouseButtonHeld: Bool) async throws {
    let session = NativeRdpSession(
      configuration: .init(host: "fixture.invalid", username: "fixture", credentialRefID: nil),
      certificateVerifier: UnusedCertificateVerifier(), credentialResolver: UnusedCredentialResolver()
    )
    var fds: [Int32] = [0, 0]
    try #require(socketpair(AF_UNIX, SOCK_STREAM, 0, &fds) == 0)
    let channel = RdpHelperChannel(fd: fds[0])
    defer { channel.close(); close(fds[1]) }
    let helper = RdpHelperProcess(
      helperURL: URL(fileURLWithPath: "/unused"), host: "fixture", port: 3389,
      resolution: .init(width: 2, height: 2),
      callbacks: .init(onCertificate: { _, _ in }, onConnected: {}, onFrame: { _ in },
                       onEnded: { _, _, _ in }, onCrash: { _ in }), testChannel: channel
    )
    session.attachTestHelper(helper)
    session.deliverTestFrame(.init(width: 2, height: 2, bytesPerRow: 8, data: Data(count: 16)))
    let fixture = try await Fixture(session: session, epochIsLive: OSAllocatedUnfairLock(initialState: true))

    if mouseButtonHeld {
      session.sendPointerEvent(x: 10, y: 10, buttonFlags: 1)
    } else {
      session.sendKeyEvent(.init(scancode: 0x1D, isExtended: false, isKeyUp: false))
    }
    #expect(try code(await fixture.acquire()) == "UNAVAILABLE")
    #expect(await fixture.agent.snapshot().activeRDPLeases.isEmpty)
    #expect(helper.issueMCPFenceGeneration() == 1)

    if mouseButtonHeld {
      session.sendPointerEvent(x: 10, y: 10, buttonFlags: 2)
    } else {
      session.sendKeyEvent(.init(scancode: 0x1D, isExtended: false, isKeyUp: true))
    }
    _ = try leaseID(await fixture.acquire())
  }

  @Test(arguments: [false, true])
  func localInputAtomicallyPreemptsLeaseAndOrdersCleanupBeforeLocalEvent(pointer: Bool) async throws {
    var fds: [Int32] = [0, 0]
    try #require(socketpair(AF_UNIX, SOCK_STREAM, 0, &fds) == 0)
    let channel = RdpHelperChannel(fd: fds[0])
    let receiver = RdpHelperChannel(fd: fds[1])
    defer { channel.close(); receiver.close() }
    let helper = RdpHelperProcess(
      helperURL: URL(fileURLWithPath: "/unused"), host: "fixture", port: 3389,
      resolution: .init(width: 2, height: 2),
      callbacks: .init(onCertificate: { _, _ in }, onConnected: {}, onFrame: { _ in },
                       onEnded: { _, _, _ in }, onCrash: { _ in }), testChannel: channel
    )
    let session = NativeRdpSession(
      configuration: .init(host: "fixture.invalid", username: "fixture", credentialRefID: nil),
      certificateVerifier: UnusedCertificateVerifier(), credentialResolver: UnusedCredentialResolver()
    )
    session.attachTestHelper(helper)
    session.deliverTestFrame(.init(width: 2, height: 2, bytesPerRow: 8, data: Data(count: 16)))
    let fixture = try await Fixture(session: session, epochIsLive: OSAllocatedUnfairLock(initialState: true))
    #expect(!session.preemptMCPInputAndReleaseHeldWithStatus().preempted)
    let fence = helper.issueMCPFenceGeneration() + 1
    let lease = try leaseID(await fixture.acquire(duration: 10_000))
    let snapshot = try #require(session.latestFrameSnapshot())
    let press = RdpHelperMessage.key(scancode: 0x1E, isExtended: false, isKeyUp: false)
    let release = RdpHelperMessage.key(scancode: 0x1E, isExtended: false, isKeyUp: true)
    try #require(await session.dispatchMCPInput(
      [press], fenceGeneration: fence, expectedGeometryGeneration: snapshot.geometryGeneration,
      expectedContentGeneration: snapshot.contentGeneration, withAuthorizationFence: { $0({ nil }) }
    ) == .dispatched)

    let generation = session.localInputGeneration
    let local: RdpHelperMessage
    if pointer {
      session.sendPointerEvent(x: 10, y: 10, buttonFlags: 1)
      local = .pointer(x: 10, y: 10, buttonFlags: 1)
    } else {
      session.sendKeyEvent(.init(scancode: 0x1D, isExtended: false, isKeyUp: false))
      local = .key(scancode: 0x1D, isExtended: false, isKeyUp: false)
    }
    var pollDescriptor = pollfd(fd: fds[1], events: Int16(POLLIN), revents: 0)
    for expected in [press, .cleanupInput(id: 1, messages: [release]), local] {
      try #require(poll(&pollDescriptor, 1, 3000) == 1)
      try #require(try receiver.receive() == expected)
    }

    let deadline = ContinuousClock.now + .seconds(3)
    while !(await fixture.agent.snapshot().activeRDPLeases.isEmpty) {
      try #require(ContinuousClock.now < deadline)
      await Task.yield()
    }
    #expect(session.localInputGeneration != generation)
    let observation = await fixture.observe()
    let move = fixture.input(lease, observation, ["x": 0, "y": 0])
    #expect(try code(await fixture.call("rdp_move_mouse", move)) == "LEASE_EXPIRED")

    helper.deliverTestMessage(.cleanupInputResult(id: 1, succeeded: true))
    try await fixture.wait { !session.isControlCleanupLocked }
    let grant = try await fixture.share(peer: fixture.peer)
    #expect(try code(await fixture.acquire(grant: grant)) == "UNAVAILABLE")
  }

  enum HelperInputResult: CaseIterable {
    case firstInputFails, secondInputFails, success, eof, stalledAck, lateAck
  }

  @Test(arguments: [HelperInputResult.firstInputFails, .secondInputFails, .success, .eof])
  func partialFreeRDPFailureReturnsOutcomeUnknownAndCachesIt(_ scenario: HelperInputResult) async throws {
    try await checkHelperInputResult(scenario)
  }

  @Test func stalledHelperAckTimesOutToUnknownAndIgnoresLateAck() async throws {
    try await checkHelperInputResult(.stalledAck)
  }

  @Test func ackAfterEarlierLeaseExpiryBeforeRequestTimeoutReturnsUnknown() async throws {
    try await checkHelperInputResult(.lateAck)
  }

  private func checkHelperInputResult(_ scenario: HelperInputResult) async throws {
    let session = NativeRdpSession(
      configuration: .init(host: "fixture.invalid", username: "fixture", credentialRefID: nil),
      certificateVerifier: UnusedCertificateVerifier(), credentialResolver: UnusedCredentialResolver()
    )
    var fds: [Int32] = [0, 0]
    try #require(socketpair(AF_UNIX, SOCK_STREAM, 0, &fds) == 0)
    let channel = RdpHelperChannel(fd: fds[0])
    let receiver = RdpHelperChannel(fd: fds[1])
    let helper = RdpHelperProcess(
      helperURL: URL(fileURLWithPath: "/unused"), host: "fixture", port: 3389,
      resolution: .init(width: 2, height: 2),
      callbacks: .init(onCertificate: { _, _ in }, onConnected: {}, onFrame: { _ in },
                       onEnded: { _, _, _ in }, onCrash: { _ in },
                       onInputSendFailed: { [weak session] message, fence in session?.handleInputSendFailure(message, mcpFence: fence) }),
      testChannel: channel, awaitsInputAck: true
    )
    defer { helper.finishTestOutgoing(); receiver.close(); channel.close() }
    session.attachTestHelper(helper)
    session.deliverTestFrame(.init(width: 2, height: 2, bytesPerRow: 8, data: Data(count: 16)))

    let fixture = try await Fixture(session: session, epochIsLive: OSAllocatedUnfairLock(initialState: true))
    let lease = try leaseID(await fixture.acquire(duration: scenario == .lateAck ? 2_000 : 10_000))
    let snapshot = try #require(session.latestFrameSnapshot())
    let observation = await fixture.observe(geometry: snapshot.geometryGeneration, content: snapshot.contentGeneration)
    let actionID = UUID()
    let chord = scenario == .firstInputFails
    let tool = chord ? "rdp_key" : "rdp_type"
    let arguments = fixture.input(lease, observation, chord ? ["key": "c", "modifiers": ["control"]] : ["text": "ệ"])
      .setting("timeoutMs", to: scenario == .stalledAck ? 40 : 10_000)
      .setting("actionId", to: .string(actionID.uuidString))
      .setting("geometryGeneration", to: .number(String(snapshot.geometryGeneration)))
      .setting("contentGeneration", to: .number(String(snapshot.contentGeneration)))
    let completed = OSAllocatedUnfairLock<MCPToolResult?>(initialState: nil)
    let action = Task {
      let result = await fixture.call(tool, arguments)
      completed.withLock { $0 = result }
      return result
    }
    defer { action.cancel() }

    var descriptor = pollfd(fd: fds[1], events: Int16(POLLIN), revents: 0)
    func receive(allowCompletedAction: Bool = false) async throws -> RdpHelperMessage {
      try await fixture.wait {
        poll(&descriptor, 1, 0) == 1 || (!allowCompletedAction && completed.withLock { $0?.isError == true })
      }
      try #require(poll(&descriptor, 1, 0) == 1, "Action completed before writing: \(String(describing: completed.withLock { $0?.content }))")
      let message = try receiver.receive()
      return try #require(message)
    }
    var messages: [RdpHelperMessage] = []
    for _ in 0..<(chord ? 4 : scenario == .stalledAck ? 1 : 2) { messages.append(try await receive()) }
    if scenario != .stalledAck { #expect(completed.withLock { $0 == nil }) }
    if scenario == .stalledAck {
      guard case .mcpInput? = messages.first else { throw POSIXError(.EIO) }
    } else if scenario == .lateAck {
      fixture.clock.advance(3_000_000_000)
      helper.deliverTestMessage(.mcpInputResult(id: 1, succeeded: true))
      helper.deliverTestMessage(.mcpInputResult(id: 2, succeeded: true))
    } else if scenario == .eof {
      receiver.close()
      helper.readTestChannelToEnd(channel)
    } else {
      var dispatcher = RdpHelperMCPInputDispatcher()
      var attempted: [RdpHelperMessage] = []
      for (index, message) in messages.enumerated() {
        guard case .mcpInput(let id, let batchID, let fence, let input) = message else {
          Issue.record("Expected acknowledged MCP input")
          return
        }
        #expect(id == UInt64(index + 1))
        #expect(batchID == 1)
        dispatcher.handle(id: id, batchID: batchID, fence: fence, message: input, send: {
          attempted.append($0)
          return scenario == .success || (scenario == .secondInputFails && index == 0)
        }, reply: { helper.deliverTestMessage($0) })
        if index == 0 && !chord { #expect(completed.withLock { $0 == nil }) }
      }
      if chord {
        #expect(attempted == [.key(scancode: 0x1D, isExtended: false, isKeyUp: false)])
      } else {
        #expect(attempted == [.unicodeKey(codeUnit: 0x1EC7, isKeyUp: false),
                              .unicodeKey(codeUnit: 0x1EC7, isKeyUp: true)])
      }
    }

    try await fixture.wait { completed.withLock { $0 != nil } }
    let result = await action.value
    if scenario == .success {
      #expect(!result.isError)
      #expect(try json(result)["effect"] == "dispatched")
      return
    }
    #expect(try code(result) == "OUTCOME_UNKNOWN")
    #expect(try json(result)["effect"] == "unknown")
    #expect(await fixture.agent.snapshot().activeRDPLeases.isEmpty)
    if scenario == .secondInputFails || scenario == .stalledAck {
      #expect(session.isControlCleanupLocked)
      var message = try await receive(allowCompletedAction: true)
      if scenario == .stalledAck, case .mcpInput = message { message = try await receive(allowCompletedAction: true) }
      #expect(message == .cleanupInput(id: 1, messages: [.unicodeKey(codeUnit: 0x1EC7, isKeyUp: true)]))
    }
    if scenario == .stalledAck {
      helper.deliverTestMessage(.mcpInputResult(id: 1, succeeded: true))
      helper.deliverTestMessage(.mcpInputResult(id: 2, succeeded: true))
    }
    #expect(await fixture.call(tool, arguments) == result)
  }

  @Test func timeoutBeforeWriteAndQueueHeadIsolation() async throws {
    var queue = MCPRDPInputLeaseService(clock: LeaseClock())
    let session = UUID(), head = UUID(), waiting = UUID()
    var headTurn = try queue.enqueue(sessionID: session, id: head).makeAsyncIterator()
    var waitingTurn = try queue.enqueue(sessionID: session, id: waiting).makeAsyncIterator()
    let removedHead = queue.dequeueWaiting(sessionID: session, id: head)
    #expect(!removedHead)
    let removedWaiting = queue.dequeueWaiting(sessionID: session, id: waiting)
    #expect(removedWaiting)
    #expect(await waitingTurn.next() == nil)
    #expect(await headTurn.next() != nil)
    queue.dequeue(sessionID: session, id: head)

    let fixture = try await Fixture()
    let lease = try leaseID(await fixture.acquire(duration: 10_000))
    let observation = await fixture.observe()
    let (gate, release) = AsyncStream<Void>.makeStream()
    defer { release.finish() }
    fixture.transport.configure(outcome: .timedOut)
    fixture.transport.block(on: gate, ignoringCancellation: true)
    let firstInput = fixture.input(lease, observation, ["x": 0, "y": 0, "timeoutMs": 40])
    let first = Task { await fixture.call("rdp_move_mouse", firstInput) }
    try await fixture.wait { fixture.transport.messages.count == 1 }
    let secondInput = fixture.input(lease, observation, ["x": 1, "y": 0, "timeoutMs": 2_000])
    let second = Task { await fixture.call("rdp_move_mouse", secondInput) }
    let third = await fixture.call("rdp_move_mouse", fixture.input(lease, observation, ["x": 2, "y": 0, "timeoutMs": 25]))
    #expect(try code(third) == "DEADLINE_EXCEEDED")
    #expect(try json(third)["effect"] == "none")
    #expect(fixture.transport.messages.count == 1)
    try await Task.sleep(for: .milliseconds(50))
    #expect(fixture.transport.messages.count == 1)
    fixture.transport.configure()
    release.finish()
    #expect(try code(await first.value) == "DEADLINE_EXCEEDED")
    #expect(!(await second.value).isError)
    #expect(fixture.transport.messages.count == 2)

    for invalid in [0, 30_001] {
      let args = fixture.input(lease, observation, ["x": 0, "y": 0, "timeoutMs": .number(String(invalid))])
      #expect(try code(await fixture.call("rdp_move_mouse", args)) == "INVALID_REQUEST")
    }
  }

  @Test func ipcQueuedInputDeadlineCompletesWhileEarlierRequestIsBlocked() async throws {
    let directory = "/tmp/mrw-\(UUID().uuidString)"
    let path = directory + "/mcp.sock"
    let clock = LeaseClock()
    let registry = MCPLiveSessionRegistry(clock: clock)
    let agent = MCPAgentService(
      socketPath: path, registry: registry,
      permissions: .init(isEnabled: true, allowRDPSnapshot: true, allowRDPInput: true),
      clock: clock, authenticator: MCPStaticPeerAuthenticator()
    )
    defer { try? FileManager.default.removeItem(atPath: directory) }
    await agent.start()
    let listenError = await agent.snapshot().listenError
    let server = try #require(await agent.socketServerForTesting, Comment(rawValue: listenError ?? "Missing MCP listener"))
    defer { server.stop() }
    let fd = try connectIPC(path)
    defer { close(fd) }

    try sendIPC([
      "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": [
        "protocolVersion": "2025-06-18", "capabilities": [:],
        "clientInfo": ["name": "RDP fixture", "version": "1"],
      ],
    ], to: fd)
    let handshake = try await readIPC(fd)
    try #require(handshake["result"] != nil)
    try sendIPC(["jsonrpc": "2.0", "method": "notifications/initialized"], to: fd)
    try sendIPC(ipcCall("sessions_list", id: 2), to: fd)
    try await waitUntil { await agent.snapshot().pendingApproval != nil }
    let approval = try #require(await agent.snapshot().pendingApproval)
    await agent.resolveApproval(id: approval.id, allow: true)
    _ = try await readIPC(fd)

    let session = NativeRdpSession(
      configuration: .init(host: "fixture.invalid", username: "fixture", credentialRefID: nil),
      certificateVerifier: UnusedCertificateVerifier(), credentialResolver: UnusedCredentialResolver()
    )
    defer { withExtendedLifetime(session) {} }
    let transport = LeaseTransport()
    session.deliverTestFrame(.init(width: 10, height: 7, bytesPerRow: 40, data: Data(count: 280)))
    let snapshot = try #require(session.latestFrameSnapshot())
    transport.setFrame(geometry: snapshot.geometryGeneration, content: snapshot.contentGeneration)
    let record = await registry.register(protocolKind: .rdp)
    let epoch = UUID()
    await registry.updateState(sessionID: record.id, state: .connected, newEpoch: epoch, rdpSession: session,
                               epochIsLive: OSAllocatedUnfairLock(initialState: true))
    await agent.setRDPInputTransportForTesting(transport, sessionID: record.id)
    let grant = try await agent.grantSession(
      peerID: approval.peerID, sessionID: record.id, expectedEpoch: epoch,
      capabilities: [.sessionMetadata, .rdpSnapshot, .rdpInput], durationSeconds: 60
    )
    let common: MCPJSONValue = [
      "sessionId": .string(record.id.uuidString), "epoch": .string(epoch.uuidString),
      "grantId": .string(grant.id.uuidString),
    ]
    let acquire = common.setting("actionId", to: .string(UUID().uuidString)).setting("durationMs", to: 10_000)
    try sendIPC(ipcCall("rdp_lease_acquire", id: 3, arguments: acquire), to: fd)
    let leaseReply = try await readIPC(fd)
    let lease = try #require(ipcPayload(leaseReply)["leaseId"])
    try sendIPC(ipcCall("rdp_screenshot", id: 4, arguments: common.removing("grantId")), to: fd)
    let screenshot = try await readIPC(fd)
    let observation = try ipcPayload(screenshot, contentIndex: 1)

    var input = common.setting("leaseId", to: lease).setting("x", to: 0).setting("y", to: 0)
    for key in ["observationId", "geometryGeneration", "contentGeneration"] {
      let value = try #require(observation[key])
      input = input.setting(key, to: value)
    }
    let (gate, release) = AsyncStream<Void>.makeStream()
    defer { release.finish() }
    transport.block(on: gate)
    let first = input.setting("actionId", to: .string(UUID().uuidString))
    try sendIPC(ipcCall("rdp_move_mouse", id: 10, arguments: first), to: fd)
    try await waitUntil { transport.messages.count == 1 }
    let second = input.setting("actionId", to: .string(UUID().uuidString)).setting("timeoutMs", to: 25)
    try sendIPC(ipcCall("rdp_move_mouse", id: 11, arguments: second), to: fd)

    let secondReply = try await readIPC(fd)
    try #require(secondReply["id"] == 11)
    #expect(secondReply["result"]?["isError"] == true)
    let failure = try ipcPayload(secondReply)
    #expect(failure["code"] == "DEADLINE_EXCEEDED")
    #expect(failure["effect"] == "none")
    #expect(transport.messages.count == 1)

    release.finish()
    let firstReply = try await readIPC(fd)
    await agent.shutdown()
    #expect(firstReply["id"] == 10)
    #expect(firstReply["result"]?["isError"] == false)
    #expect(try ipcPayload(firstReply)["effect"] == "dispatched")
    #expect(transport.messages.count == 1)
  }

  private func ipcPayload(_ reply: MCPJSONValue, contentIndex: Int = 0) throws -> MCPJSONValue {
    let content = try #require(reply["result"]?["content"]?.arrayValue)
    try #require(content.indices.contains(contentIndex))
    let payload = try #require(content[contentIndex]["text"]?.stringValue)
    return try MCPJSONValue.parse(Data(payload.utf8)).value
  }

  private func ipcCall(_ name: String, id: Int, arguments: MCPJSONValue = [:]) -> MCPJSONValue {
    ["jsonrpc": "2.0", "id": .number(String(id)), "method": "tools/call",
     "params": ["name": .string(name), "arguments": arguments]]
  }

  private func waitUntil(sourceLocation: SourceLocation = #_sourceLocation,
                         _ predicate: () async -> Bool) async throws {
    let deadline = ContinuousClock.now + .seconds(3)
    while !(await predicate()) {
      try #require(ContinuousClock.now < deadline, sourceLocation: sourceLocation)
      try await Task.sleep(for: .milliseconds(5))
    }
  }

  private func connectIPC(_ path: String) throws -> Int32 {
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

  private func sendIPC(_ frame: MCPJSONValue, to fd: Int32) throws {
    let data = Data((frame.compactText + "\n").utf8)
    let written = data.withUnsafeBytes { Darwin.write(fd, $0.baseAddress, $0.count) }
    try #require(written == data.count)
  }

  private func readIPC(_ fd: Int32, sourceLocation: SourceLocation = #_sourceLocation) async throws -> MCPJSONValue {
    let deadline = ContinuousClock.now + .seconds(3)
    var data = Data()
    while true {
      try #require(ContinuousClock.now < deadline, sourceLocation: sourceLocation)
      var byte: UInt8 = 0
      let count = Darwin.recv(fd, &byte, 1, MSG_DONTWAIT)
      if count < 0, errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR {
        try await Task.sleep(for: .milliseconds(5))
        continue
      }
      try #require(count == 1, sourceLocation: sourceLocation)
      if byte == 10 { return try MCPJSONValue.parse(data).value }
      data.append(byte)
    }
  }

  @Test func delayedPreemptionCallbackDoesNotRevokeNewerLease() async throws {
    let fixture = try await Fixture()
    let leaseA = try leaseID(await fixture.acquire())
    let fenceA = try #require(fixture.transport.activeFence)
    try #require(!(await fixture.leaseCall("rdp_lease_release", leaseA)).isError)
    let grant = try await fixture.share(peer: fixture.peer)
    let leaseB = try leaseID(await fixture.acquire(grant: grant))
    try #require(fixture.transport.activeFence != fenceA)

    await fixture.agent.preemptRDPLease(
      sessionID: fixture.sessionID, transportID: fixture.transport.transportID, matchingFence: fenceA
    )

    #expect(await fixture.agent.snapshot().activeRDPLeases.map(\.id) == [leaseB])
    let observation = await fixture.observe(grant: grant)
    let move = fixture.input(leaseB, observation, ["x": 0, "y": 0], grant: grant)
    #expect(!(await fixture.call("rdp_move_mouse", move)).isError)
  }

  @Test func cancelledInFlightActionReportsUnknownAndEndsLease() async throws {
    let fixture = try await Fixture()
    let lease = try leaseID(await fixture.acquire())
    let observation = await fixture.observe()
    let (blocked, release) = AsyncStream<Void>.makeStream()
    defer { release.finish() }
    fixture.transport.block(on: blocked)
    let input = fixture.input(lease, observation, ["x": 0, "y": 0])
    let call = Task { await fixture.call("rdp_move_mouse", input) }
    try await fixture.wait { fixture.transport.messages.count == 1 }
    call.cancel()
    let outcome = await call.value
    #expect(try code(outcome) == "OUTCOME_UNKNOWN")
    #expect(try json(outcome)["effect"] == "unknown")
    #expect(await fixture.agent.snapshot().activeRDPLeases.isEmpty)
    #expect(fixture.transport.preemptions == 1)
  }

  @Test func dispatchOutcomesAndCleanupLockout() async throws {
    let fixture = try await Fixture()
    let lease = try leaseID(await fixture.acquire())
    let observation = await fixture.observe()
    fixture.transport.configure(outcome: .notDispatched)
    let input = fixture.input(lease, observation, ["text": "x"])
    let failed = await fixture.call("rdp_type", input)
    #expect(try code(failed) == "DISPATCH_FAILED")
    #expect(try json(failed)["effect"] == "none")
    #expect(await fixture.call("rdp_type", input) == failed)
    fixture.transport.configure(outcome: .uncertain)
    let uncertain = await fixture.call("rdp_type", fixture.input(lease, observation, ["text": "x"]))
    #expect(try code(uncertain) == "OUTCOME_UNKNOWN")
    #expect(try json(uncertain)["effect"] == "unknown")
    #expect(fixture.transport.preemptions == 1)
    #expect(try code(await fixture.call("rdp_type", fixture.input(lease, observation, ["text": "x"]))) == "LEASE_EXPIRED")
    let refreshed = try await fixture.share(peer: fixture.peer)
    fixture.transport.configure(cleanupLocked: true)
    #expect(try code(await fixture.acquire(grant: refreshed)) == "UNAVAILABLE")
  }

  @Test(arguments: ["view-only", "peer-death", "takeover", "disable-input", "disable-snapshot", "stop", "epoch", "revoke"])
  func revocationFlushesLease(_ reason: String) async throws {
    let fixture = try await Fixture()
    _ = try leaseID(await fixture.acquire())
    switch reason {
    case "view-only": await fixture.agent.updateSessionViewOnly(sessionID: fixture.sessionID, isViewOnly: true)
    case "peer-death": await fixture.agent.disconnectPeer(fixture.peer.peerID)
    case "takeover": await fixture.agent.preemptRDPLease(sessionID: fixture.sessionID)
    case "disable-input": await fixture.agent.setRDPInputEnabled(false)
    case "disable-snapshot": await fixture.agent.setRDPSnapshotsEnabled(false)
    case "stop": await fixture.agent.stopAgents()
    case "epoch":
      await fixture.agent.registry.updateState(sessionID: fixture.sessionID, state: .connected, newEpoch: UUID())
      try await fixture.wait { fixture.transport.preemptions == 1 }
    default: await fixture.agent.revokeGrant(grantID: fixture.grant.id)
    }
    #expect(await fixture.agent.snapshot().activeRDPLeases.isEmpty)
    #expect(fixture.transport.preemptions == 1)
    if reason == "takeover" { #expect(try code(await fixture.acquire()) == "CONSENT_REQUIRED") }
  }

  @Test func actionCapacitySurvivesReplacement() async throws {
    let fixture = try await Fixture()
    let lease = try leaseID(await fixture.acquire())
    let observation = await fixture.observe()
    for _ in 0..<1023 {
      let result = await fixture.call("rdp_move_mouse", fixture.input(lease, observation, ["x": 0, "y": 0]))
      try #require(!result.isError)
    }
    let replacement = try await fixture.share(peer: fixture.peer)
    #expect(try code(await fixture.acquire(grant: replacement)) == "BUSY")
    #expect(fixture.transport.messages.count == 1023)
  }

  @Test func queueIsBoundedAndTakeoverDiscardsPendingActions() async throws {
    let fixture = try await Fixture()
    let lease = try leaseID(await fixture.acquire())
    let observation = await fixture.observe()
    let (blocked, release) = AsyncStream<Void>.makeStream()
    defer { release.finish() }
    fixture.transport.block(on: blocked)
    let original = fixture.input(lease, observation, ["x": 0, "y": 0])
    let first = Task { await fixture.call("rdp_move_mouse", original) }
    try await fixture.wait { fixture.transport.messages.count == 1 }
    #expect(try code(await fixture.call("rdp_move_mouse", original)) == "BUSY")
    let completed = OSAllocatedUnfairLock<[MCPToolResult]>(initialState: [])
    let waiting = (0..<16).map { _ in
      Task {
        let result = await fixture.call("rdp_move_mouse", fixture.input(lease, observation, ["x": 0, "y": 0]))
        completed.withLock { $0.append(result) }
      }
    }
    try await fixture.wait { completed.withLock { $0.count == 1 } }
    let overflow = try #require(completed.withLock { $0.first })
    #expect(try code(overflow) == "BUSY")
    await fixture.agent.preemptRDPLease(sessionID: fixture.sessionID)
    try await fixture.wait { completed.withLock { $0.count == 16 } }
    release.finish()
    _ = await first.value
    for task in waiting { await task.value }
    #expect(fixture.transport.messages.count == 1)
    for result in completed.withLock({ $0 }) where result != overflow {
      #expect(try code(result) == "LEASE_EXPIRED")
    }
  }

  private func json(_ result: MCPToolResult) throws -> MCPJSONValue {
    let text = try #require(result.content.first?["text"]?.stringValue)
    return try MCPJSONValue.parse(Data(text.utf8)).value
  }

  private func code(_ result: MCPToolResult) throws -> String {
    try #require(result.isError)
    return try #require(json(result)["code"]?.stringValue)
  }

  private func leaseID(_ result: MCPToolResult) throws -> UUID {
    try #require(!result.isError)
    return try #require(json(result)["leaseId"]?.stringValue.flatMap(UUID.init(uuidString:)))
  }
}

private struct Fixture: Sendable {
  static let alias = "CANARY_ALIAS_947"
  let clock: LeaseClock
  let transport: LeaseTransport
  let agent: MCPAgentService
  let peer: MCPClientIdentity
  let sessionID: UUID
  let epoch: UUID
  let grant: MCPSessionGrant

  init(duration: Int = 60, session rdpSession: NativeRdpSession? = nil,
       epochIsLive: OSAllocatedUnfairLock<Bool>? = nil, observesRegistry: Bool = true) async throws {
    let clock = LeaseClock()
    let agent = MCPAgentService(socketPath: "", permissions: .init(
      isEnabled: true, allowRDPSnapshot: true, allowRDPInput: true
    ), clock: clock)
    if !observesRegistry { await agent.disableRegistryObservationForTesting() }
    let peer = try await Self.approve(agent)
    let session = await agent.registry.register(protocolKind: .rdp, sharingAlias: Self.alias)
    let epoch = UUID()
    await agent.registry.updateState(sessionID: session.id, state: .connected, newEpoch: epoch,
                                     rdpSession: rdpSession, epochIsLive: epochIsLive)
    let transport = LeaseTransport()
    if rdpSession == nil { await agent.setRDPInputTransportForTesting(transport, sessionID: session.id) }
    self.grant = try await agent.grantSession(peerID: peer.peerID, sessionID: session.id, expectedEpoch: epoch,
      capabilities: [.sessionMetadata, .rdpSnapshot, .rdpInput], durationSeconds: duration)
    self.agent = agent
    self.peer = peer
    self.sessionID = session.id
    self.epoch = epoch
    self.transport = transport
    self.clock = clock
  }

  static func approve(_ agent: MCPAgentService) async throws -> MCPClientIdentity {
    let peer = MCPClientIdentity(executablePath: "/test/peer", isInitialized: true)
    await agent.attachPeer(peer.peerID, executablePath: peer.executablePath)
    let pending = Task { await agent.callTool("sessions_list", arguments: [:], client: peer) }
    let deadline = ContinuousClock.now + .seconds(3)
    while ContinuousClock.now < deadline {
      if let entry = await agent.snapshot().pendingApproval {
        await agent.resolveApproval(id: entry.id, allow: true)
        _ = await pending.value
        return peer
      }
      await Task.yield()
    }
    await agent.stopAgents()
    throw MCPRDPInputFailure.Code.accessDenied
  }

  func newPeer() async throws -> MCPClientIdentity { try await Self.approve(agent) }

  func share(peer: MCPClientIdentity, duration: Int = 60) async throws -> MCPSessionGrant {
    try await agent.grantSession(peerID: peer.peerID, sessionID: sessionID, expectedEpoch: epoch,
      capabilities: [.sessionMetadata, .rdpSnapshot, .rdpInput], durationSeconds: duration)
  }

  func wait(_ condition: () -> Bool) async throws {
    let deadline = ContinuousClock.now + .seconds(3)
    while !condition() {
      try #require(ContinuousClock.now < deadline)
      await Task.yield()
    }
  }

  func call(_ tool: String, _ arguments: MCPJSONValue, peer: MCPClientIdentity? = nil) async -> MCPToolResult {
    await agent.callTool(tool, arguments: arguments, client: peer ?? self.peer)
  }

  func common(_ grant: MCPSessionGrant?) -> MCPJSONValue {
    ["sessionId": .string(sessionID.uuidString), "epoch": .string(epoch.uuidString),
     "grantId": .string((grant ?? self.grant).id.uuidString)]
  }

  func acquire(action: UUID = UUID(), duration: Int = 1000, grant: MCPSessionGrant? = nil,
               peer: MCPClientIdentity? = nil) async -> MCPToolResult {
    await call("rdp_lease_acquire", common(grant).setting("actionId", to: .string(action.uuidString))
      .setting("durationMs", to: .number(String(duration))), peer: peer)
  }

  func leaseCall(_ tool: String, _ lease: UUID, grant: MCPSessionGrant? = nil,
                 peer: MCPClientIdentity? = nil) async -> MCPToolResult {
    await call(tool, common(grant).setting("leaseId", to: .string(lease.uuidString)), peer: peer)
  }

  func observe(geometry: UInt64 = 1, content: UInt64 = 1, grant: MCPSessionGrant? = nil) async -> UUID {
    let id = UUID()
    await agent.storeRDPObservationForTesting(.init(
      observationID: id, peerID: peer.peerID, grantID: (grant ?? self.grant).id, sessionID: sessionID, epoch: epoch,
      geometryGeneration: geometry, contentGeneration: content, width: 3, height: 2, remoteWidth: 10, remoteHeight: 7,
      mimeType: "image/png", capturedAt: Date(), capturedAtMonotonic: clock.nowNanoseconds()
    ))
    return id
  }

  func input(_ lease: UUID, _ observation: UUID, _ extra: MCPJSONValue, grant: MCPSessionGrant? = nil) -> MCPJSONValue {
    let arguments = common(grant)
      .setting("actionId", to: .string(UUID().uuidString)).setting("leaseId", to: .string(lease.uuidString))
      .setting("observationId", to: .string(observation.uuidString))
      .setting("geometryGeneration", to: 1).setting("contentGeneration", to: 1)
    return (extra.objectValue ?? []).reduce(arguments) { $0.setting($1.key, to: $1.value) }
  }
}

private struct MCPStaticPeerAuthenticator: MCPPeerAuthenticator {
  func authenticate(socketFD: Int32) -> MCPAuthenticatedPeer? {
    .init(executablePath: "/test/rdp")
  }
}

private final class LeaseClock: MCPMonotonicClock {
  private let now = OSAllocatedUnfairLock(initialState: UInt64(0))
  func nowNanoseconds() -> UInt64 { now.withLock { $0 } }
  func advance(_ delta: UInt64) { now.withLock { $0 += delta } }
}

private final class LeaseTransport: MCPRDPInputTransport {
  let transportID = UUID()
  private struct State {
    var geometry: UInt64 = 1
    var content: UInt64 = 1
    var fence: UInt64 = 0
    var activeFence: UInt64?
    var preemptions = 0
    var messages: [[RdpHelperMessage]] = []
    var outcome: RdpInputDispatchOutcome = .dispatched
    var cleanupLocked = false
    var viewOnly = false
    var blocked: AsyncStream<Void>?
    var ignoresCancellation = false
  }

  private let state = OSAllocatedUnfairLock(initialState: State())
  var isViewOnly: Bool { state.withLock { $0.viewOnly } }
  func setViewOnly(_ enabled: Bool) { state.withLock { $0.viewOnly = enabled } }
  var isControlCleanupLocked: Bool { state.withLock { $0.cleanupLocked } }
  var messages: [[RdpHelperMessage]] { state.withLock { $0.messages } }
  var preemptions: Int { state.withLock { $0.preemptions } }
  var activeFence: UInt64? { state.withLock { $0.activeFence } }

  func setFrame(geometry: UInt64, content: UInt64) {
    state.withLock { value in
      value.geometry = geometry
      value.content = content
    }
  }

  func configure(outcome: RdpInputDispatchOutcome = .dispatched, cleanupLocked: Bool = false) {
    state.withLock { value in
      value.outcome = outcome
      value.cleanupLocked = cleanupLocked
    }
  }

  func block(on stream: AsyncStream<Void>, ignoringCancellation: Bool = false) {
    state.withLock {
      $0.blocked = stream
      $0.ignoresCancellation = ignoringCancellation
    }
  }

  func latestFrameSnapshot() -> (frame: RdpFramebuffer, geometryGeneration: UInt64, contentGeneration: UInt64)? {
    state.withLock { value in
      guard value.geometry != 0 else { return nil }
      return (.init(width: 10, height: 7, bytesPerRow: 40, data: Data()), value.geometry, value.content)
    }
  }

  var localInputGeneration: UInt64 { state.withLock { UInt64($0.preemptions) } }

  func acquireMCPInputFence(expectedLocalInputGeneration: UInt64?) -> UInt64? {
    state.withLock { value in
      guard value.activeFence == nil,
        expectedLocalInputGeneration == nil || expectedLocalInputGeneration == UInt64(value.preemptions) else { return nil }
      value.fence += 1
      value.activeFence = value.fence
      return value.fence
    }
  }

  func dispatchMCPInput(
      _ messages: [RdpHelperMessage], fenceGeneration: UInt64,
      expectedGeometryGeneration: UInt64, expectedContentGeneration: UInt64,
      withAuthorizationFence: @escaping @Sendable ((@escaping @Sendable () -> RdpInputDispatchOutcome?) -> RdpInputDispatchOutcome?) -> RdpInputDispatchOutcome?
  ) async -> RdpInputDispatchOutcome {
    let dispatch = state.withLock { value -> (RdpInputDispatchOutcome, AsyncStream<Void>?, Bool) in
      guard value.activeFence == fenceGeneration else { return (.notDispatched, nil, false) }
      value.messages.append(messages)
      return (value.outcome, value.blocked, value.ignoresCancellation)
    }
    if let blocked = dispatch.1 {
      if dispatch.2 {
        await Task.detached { for await _ in blocked { break } }.value
      } else {
        for await _ in blocked { break }
      }
      if state.withLock({ $0.activeFence != fenceGeneration }) { return .uncertain }
    }
    return dispatch.0
  }

  func preemptMCPInputAndReleaseHeld() -> Bool {
    state.withLock { value in
      value.preemptions += 1
      value.activeFence = nil
      return !value.cleanupLocked
    }
  }
}
#endif
