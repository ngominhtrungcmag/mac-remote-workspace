@testable import AppCore
import AppKit
import Darwin
import SwiftUI
import Foundation
import os
import Testing
@testable import MacRemoteWorkspace

@MainActor
struct MCPAgentViewModelTests {
  #if DEBUG
  @Test func supervisedRDPInputPersistsAndCanBeTakenBack() async throws {
    let suite = "mcp-tests-\(UUID())"
    let defaults = UserDefaults(suiteName: suite)!
    defer { defaults.removePersistentDomain(forName: suite) }
    let service = MCPAgentService(socketPath: "", permissions: .init(allowRDPSnapshot: true))
    let model = MCPAgentViewModel(service: service, defaults: defaults, socketPath: "")
    await model.setEnabled(true)
    defer { Task { await model.shutdown() } }
    try #require(await waitUntil { model.allowsRDPSnapshots })
    #expect(!model.allowsRDPInput)
    await model.setRDPInputEnabled(true)
    #expect(defaults.bool(forKey: MCPAgentViewModel.allowRDPInputKey))
    await model.setEnabled(false)
    await model.setEnabled(true)
    try #require(await waitUntil { model.allowsRDPInput })

    let peer = MCPClientIdentity(executablePath: "/test/agent", isInitialized: true)
    await service.attachPeer(peer.peerID, executablePath: peer.executablePath)
    let request = Task { await service.callTool("sessions_list", arguments: [:], client: peer) }
    try #require(await waitUntil { model.pendingApprovals.first?.peerID == peer.peerID })
    let approval = try #require(model.pendingApprovals.first)
    await model.approveConnection(approval.id)
    #expect(!(await request.value).isError)

    let registration = MCPLiveSessionRegistration(registry: service.registry, protocolKind: .rdp,
                                                 environment: .development, service: service)
    registration.updateState(.connected)
    try #require(await waitUntil { registration.currentEpoch != nil })
    let id = try #require(registration.id)
    let epoch = try #require(registration.currentEpoch)
    let transport = TestRDPInputTransport()
    await service.setRDPInputTransportForTesting(transport, sessionID: id)

    func acquire() async throws {
      let grant = try await service.grantSession(
        peerID: peer.peerID, sessionID: id, expectedEpoch: epoch,
        capabilities: [.sessionMetadata, .rdpSnapshot, .rdpInput], durationSeconds: 60
      )
      let result = await service.callTool("rdp_lease_acquire", arguments: [
        "sessionId": .string(id.uuidString), "epoch": .string(epoch.uuidString),
        "grantId": .string(grant.id.uuidString), "actionId": .string(UUID().uuidString), "durationMs": 30_000,
      ], client: peer)
      try #require(!result.isError)
      try #require(await waitUntil { model.activeRDPLease(for: id) != nil })
    }

    try await acquire()
    #expect(model.activeRDPLease(for: UUID()) == nil)
    await model.takeControl(sessionID: id)
    try #require(await waitUntil { model.activeRDPLease(for: id) == nil })
    #expect(transport.preemptions == 1)
    try await acquire()
    registration.updateState(.connected, isViewOnly: true)
    try #require(await waitUntil {
      model.sessions.first(where: { $0.id == id })?.isViewOnly == true &&
        model.activeRDPLease(for: id) == nil
    })
    #expect(registration.currentEpoch == epoch)
    #expect(transport.preemptions == 2)
    registration.updateState(.connected, isViewOnly: false)
    try #require(await waitUntil { model.sessions.first(where: { $0.id == id })?.isViewOnly == false })
    try await acquire()
    await model.setRDPInputEnabled(false)
    #expect(await waitUntil {
      !model.allowsRDPInput && model.activeRDPLeases.isEmpty &&
        model.activeGrants.first?.capabilities == [.sessionMetadata, .rdpSnapshot]
    })
    #expect(transport.preemptions == 3)
    #expect(!defaults.bool(forKey: MCPAgentViewModel.allowRDPInputKey))
    await model.setRDPInputEnabled(true)
    await model.setRDPSnapshotsEnabled(false)
    #expect(await waitUntil { !model.allowsRDPSnapshots && !model.allowsRDPInput })
    #expect(!defaults.bool(forKey: MCPAgentViewModel.allowRDPInputKey))
  }

  @Test(arguments: [false, true])
  func localInputTakesOverBeforeViewModelObservesGrantOrLease(inFlight: Bool) async throws {
    try await verifyLocalRDPTakeover(inFlight: inFlight, fromToolbar: false)
  }

  @Test func sendCtrlAltDelPreemptsAtToolbarBoundaryBeforeFirstKeyEvent() async throws {
    try await verifyLocalRDPTakeover(inFlight: false, fromToolbar: true)
  }

  private func verifyLocalRDPTakeover(inFlight: Bool, fromToolbar: Bool) async throws {
    var fds: [Int32] = [0, 0]
    try #require(socketpair(AF_UNIX, SOCK_STREAM, 0, &fds) == 0)
    let channel = RdpHelperChannel(fd: fds[0])
    defer { channel.close(); close(fds[1]) }
    let (service, peer, native, record, epoch) = try await makeLiveRDPFixture(channel: channel)
    let grant = try await service.grantSession(
      peerID: peer.peerID, sessionID: record.id, expectedEpoch: epoch,
      capabilities: [.sessionMetadata, .rdpSnapshot, .rdpInput], durationSeconds: 60
    )
    let (reserved, signalReserved) = AsyncStream<Void>.makeStream()
    let (resume, signalResume) = AsyncStream<Void>.makeStream()
    defer { signalResume.finish() }
    if inFlight {
      await service.setBeforeRDPLeaseAllowanceConsumptionForTesting {
        signalReserved.finish()
        for await _ in resume {}
      }
    }
    let arguments: MCPJSONValue = [
      "sessionId": .string(record.id.uuidString), "epoch": .string(epoch.uuidString),
      "grantId": .string(grant.id.uuidString), "actionId": .string(UUID().uuidString), "durationMs": 30_000,
    ]
    let acquisition = Task {
      defer { signalReserved.finish() }
      return await service.callTool("rdp_lease_acquire", arguments: arguments, client: peer)
    }
    if inFlight {
      for await _ in reserved {}
      #expect(await service.snapshot().activeRDPLeases.isEmpty)
    } else {
      try #require(!(await acquisition.value).isError)
      #expect(native.acquireMCPInputFence() == nil)
    }
    let model = MCPAgentViewModel(service: service, socketPath: "")
    #expect(model.activeGrants.isEmpty)
    #expect(model.activeRDPLease(for: record.id) == nil)
    if fromToolbar {
      var delivered: [RdpKeyboardEvent] = []
      RdpEmbeddedSessionView.sendCtrlAltDel(
        session: native, sessionID: record.id, agentModel: model, service: service, sendKey: {
          if delivered.isEmpty {
            #expect(!native.preemptMCPInputAndReleaseHeldWithStatus().preempted)
          }
          delivered.append($0)
        }
      )
      #expect(delivered.count == 6)
      #expect(delivered == RdpScancodeMapper.ctrlAltDelSequence())
    } else {
      RdpEmbeddedSessionView.preemptMCPOnLocalInput(session: native, sessionID: record.id,
                                                    agentModel: model, service: service)
    }
    if inFlight {
      signalResume.finish()
      let result = await acquisition.value
      try #require(result.isError)
      let body = try #require(result.content.first?["text"]?.stringValue)
      #expect(try MCPJSONValue.parse(Data(body.utf8)).value["code"] == "CANCELLED")
      #expect(await service.snapshot().activeRDPLeases.isEmpty)
    } else {
      #expect(!native.preemptMCPInputAndReleaseHeldWithStatus().preempted)
    }
    let releaseDeadline = ContinuousClock.now + .seconds(3)
    while !(await service.snapshot().activeRDPLeases.isEmpty) {
      try #require(ContinuousClock.now < releaseDeadline)
      await Task.yield()
    }
  }

  enum DelayedPreemptionPath: CaseIterable {
    case physicalInput, toolbar, missingSession, takeControlButton, takeControlMissingSession
  }

  @Test(arguments: DelayedPreemptionPath.allCases)
  func delayedViewPreemptionTaskDoesNotRevokeNewerLease(path: DelayedPreemptionPath) async throws {
    var fds: [Int32] = [0, 0]
    try #require(socketpair(AF_UNIX, SOCK_STREAM, 0, &fds) == 0)
    let channel = RdpHelperChannel(fd: fds[0])
    defer { channel.close(); close(fds[1]) }
    let (service, peer, native, record, epoch) = try await makeLiveRDPFixture(channel: channel)
    let model = MCPAgentViewModel(service: service, socketPath: "")

    let leaseA = try await acquireRDPLease(service: service, peer: peer, sessionID: record.id, epoch: epoch)
    try #require(await waitUntil { model.activeRDPLease(for: record.id)?.id == leaseA.id })
    var queued: [@Sendable () async -> Void] = []
    func takeControl(session: NativeRdpSession?) {
      RdpEmbeddedSessionView.takeMCPControl(
        session: session, sessionID: record.id, agentModel: model, schedule: { queued.append($0) }
      )
    }
    switch path {
    case .physicalInput, .missingSession:
      RdpEmbeddedSessionView.preemptMCPOnLocalInput(
        session: path == .missingSession ? nil : native, sessionID: record.id, agentModel: model,
        service: service, schedule: { queued.append($0) }
      )
    case .toolbar:
      RdpEmbeddedSessionView.sendCtrlAltDel(
        session: native, sessionID: record.id, agentModel: model, service: service,
        schedule: { queued.append($0) }
      )
    case .takeControlButton:
      takeControl(session: native)
    case .takeControlMissingSession:
      takeControl(session: nil)
    }
    try #require(queued.count == 1)
    if path == .takeControlButton {
      takeControl(session: native)
      #expect(queued.count == 1)
    } else if path != .missingSession && path != .takeControlMissingSession {
      RdpEmbeddedSessionView.preemptMCPOnLocalInput(
        session: native, sessionID: record.id, agentModel: model, service: service, schedule: { queued.append($0) }
      )
      #expect(queued.count == 1)
    }

    let released = await service.callTool("rdp_lease_release", arguments: leaseA.target
      .setting("leaseId", to: .string(leaseA.id.uuidString)), client: peer)
    try #require(!released.isError)
    let leaseB = try await acquireRDPLease(service: service, peer: peer, sessionID: record.id, epoch: epoch)
    try #require(leaseA.id != leaseB.id)
    try #require(await service.snapshot().activeRDPLeases.map(\.id) == [leaseB.id])

    for revoke in queued { await revoke() }

    #expect(await service.snapshot().activeRDPLeases.map(\.id) == [leaseB.id])
    #expect(await service.snapshot().activity.allSatisfy { $0.tool != "take_control" })
    try await verifyMouseMove(service: service, peer: peer, sessionID: record.id, epoch: epoch, lease: leaseB)
  }

  @Test(arguments: [false, true])
  func delayedPreemptionAcrossReconnectWithSameFenceNumberDoesNotRevokeNewerLease(takeControl: Bool) async throws {
    var firstFDs: [Int32] = [-1, -1]
    try #require(socketpair(AF_UNIX, SOCK_STREAM, 0, &firstFDs) == 0)
    let firstChannel = RdpHelperChannel(fd: firstFDs[0])
    defer { firstChannel.close(); close(firstFDs[1]) }
    var nextFDs: [Int32] = [-1, -1]
    try #require(socketpair(AF_UNIX, SOCK_STREAM, 0, &nextFDs) == 0)
    let nextChannel = RdpHelperChannel(fd: nextFDs[0])
    defer { nextChannel.close(); close(nextFDs[1]) }
    let (service, peer, native1, record, epoch1) = try await makeLiveRDPFixture(channel: firstChannel)
    let leaseA = try await acquireRDPLease(service: service, peer: peer, sessionID: record.id, epoch: epoch1)
    try #require(native1.activeMCPFenceForTesting == 1)
    let model = MCPAgentViewModel(service: service, socketPath: "")
    var queued: [@Sendable () async -> Void] = []
    if takeControl {
      RdpEmbeddedSessionView.takeMCPControl(
        session: native1, sessionID: record.id, agentModel: model, schedule: { queued.append($0) }
      )
    } else {
      RdpEmbeddedSessionView.preemptMCPOnLocalInput(
        session: native1, sessionID: record.id, agentModel: model, service: service, schedule: { queued.append($0) }
      )
    }
    try #require(queued.count == 1)

    await service.registry.updateState(sessionID: record.id, state: .disconnected)
    try #require(await service.snapshot().activeRDPLeases.isEmpty)
    let native2 = makeNativeRDPTestSession(configuration: native1.configuration, channel: nextChannel)
    #expect(native1.transportID != native2.transportID)
    let epoch2 = UUID()
    await service.registry.updateState(sessionID: record.id, state: .connected, newEpoch: epoch2,
                                       rdpSession: native2, epochIsLive: OSAllocatedUnfairLock(initialState: true))
    let leaseB = try await acquireRDPLease(service: service, peer: peer, sessionID: record.id, epoch: epoch2)
    try #require(leaseA.id != leaseB.id)
    try #require(native2.activeMCPFenceForTesting == 1)

    await queued[0]()

    let snapshot = await service.snapshot()
    #expect(snapshot.activeRDPLeases.map(\.id) == [leaseB.id])
    #expect(snapshot.activity.allSatisfy { $0.tool != "take_control" })
    try await verifyMouseMove(service: service, peer: peer, sessionID: record.id, epoch: epoch2, lease: leaseB)
  }

  @Test(arguments: [false, true])
  func takeControlButtonRevokesLeaseAndAudits(missingSession: Bool) async throws {
    var fds: [Int32] = [-1, -1]
    try #require(socketpair(AF_UNIX, SOCK_STREAM, 0, &fds) == 0)
    let channel = RdpHelperChannel(fd: fds[0])
    defer { channel.close(); close(fds[1]) }
    let (service, peer, native, record, epoch) = try await makeLiveRDPFixture(channel: channel)
    let leaseA = try await acquireRDPLease(service: service, peer: peer, sessionID: record.id, epoch: epoch)
    let model = MCPAgentViewModel(service: service, socketPath: "")
    try #require(await waitUntil { model.activeRDPLease(for: record.id)?.id == leaseA.id })
    var queued: [@Sendable () async -> Void] = []
    RdpEmbeddedSessionView.takeMCPControl(
      session: missingSession ? nil : native, sessionID: record.id, agentModel: model, schedule: { queued.append($0) }
    )
    try #require(queued.count == 1)
    await queued[0]()

    let snapshot = await service.snapshot()
    #expect(snapshot.activeRDPLeases.isEmpty)
    let entries = snapshot.activity.filter { $0.tool == "take_control" }
    #expect(entries.count == 1)
    #expect(entries.first?.outcome == .allowed)
  }

  private func acquireRDPLease(
    service: MCPAgentService, peer: MCPClientIdentity, sessionID: UUID, epoch: UUID
  ) async throws -> (id: UUID, target: MCPJSONValue) {
    let grant = try await service.grantSession(
      peerID: peer.peerID, sessionID: sessionID, expectedEpoch: epoch,
      capabilities: [.sessionMetadata, .rdpSnapshot, .rdpInput], durationSeconds: 60
    )
    let target: MCPJSONValue = [
      "sessionId": .string(sessionID.uuidString), "epoch": .string(epoch.uuidString),
      "grantId": .string(grant.id.uuidString),
    ]
    let result = await service.callTool("rdp_lease_acquire", arguments: target
      .setting("actionId", to: .string(UUID().uuidString)).setting("durationMs", to: 30_000), client: peer)
    try #require(!result.isError)
    let lease = try #require(await service.snapshot().activeRDPLeases.first)
    return (lease.id, target)
  }

  private func verifyMouseMove(
    service: MCPAgentService, peer: MCPClientIdentity, sessionID: UUID, epoch: UUID,
    lease: (id: UUID, target: MCPJSONValue)
  ) async throws {
    let screenshot = await service.callTool("rdp_screenshot", arguments: [
      "sessionId": .string(sessionID.uuidString), "epoch": .string(epoch.uuidString),
    ], client: peer)
    try #require(!screenshot.isError)
    let text = try #require(screenshot.content.last?["text"]?.stringValue)
    let observation = try MCPJSONValue.parse(Data(text.utf8)).value
    let move = await service.callTool("rdp_move_mouse", arguments: lease.target
      .setting("leaseId", to: .string(lease.id.uuidString))
      .setting("actionId", to: .string(UUID().uuidString))
      .setting("observationId", to: try #require(observation["observationId"]))
      .setting("geometryGeneration", to: try #require(observation["geometryGeneration"]))
      .setting("contentGeneration", to: try #require(observation["contentGeneration"]))
      .setting("x", to: 0).setting("y", to: 0), client: peer)
    #expect(!move.isError)
  }

  private func makeLiveRDPFixture(channel: RdpHelperChannel) async throws
    -> (MCPAgentService, MCPClientIdentity, NativeRdpSession, MCPLiveSessionRecord, UUID) {
    let service = MCPAgentService(socketPath: "", permissions: .init(
      isEnabled: true, allowRDPSnapshot: true, allowRDPInput: true
    ))
    let peer = MCPClientIdentity(executablePath: "/test/agent", isInitialized: true)
    await service.attachPeer(peer.peerID, executablePath: peer.executablePath)
    let approvalRequest = Task { await service.callTool("sessions_list", arguments: [:], client: peer) }
    let deadline = ContinuousClock.now + .seconds(3)
    while await service.snapshot().pendingApproval == nil {
      try #require(ContinuousClock.now < deadline)
      await Task.yield()
    }
    let approval = try #require(await service.snapshot().pendingApproval)
    await service.resolveApproval(id: approval.id, allow: true)
    _ = await approvalRequest.value

    let native = makeNativeRDPTestSession(
      configuration: .init(host: "test.invalid", username: "test", credentialRefID: nil), channel: channel
    )
    let record = await service.registry.register(protocolKind: .rdp)
    let epoch = UUID()
    await service.registry.updateState(sessionID: record.id, state: .connected, newEpoch: epoch,
                                       rdpSession: native, epochIsLive: OSAllocatedUnfairLock(initialState: true))
    return (service, peer, native, record, epoch)
  }

  private func makeNativeRDPTestSession(
    configuration: RdpSessionConfiguration, channel: RdpHelperChannel
  ) -> NativeRdpSession {
    let native = NativeRdpSession(configuration: configuration,
      certificateVerifier: NativeRdpCertificateTrustService(repository: InMemoryRdpHostTrustRepository()),
      credentialResolver: RdpCredentialResolver(credentialLookup: { _ in nil }))
    native.attachTestHelper(RdpHelperProcess(
      helperURL: URL(fileURLWithPath: "/unused"), host: "test.invalid", port: 3389,
      resolution: .init(width: 2, height: 2),
      callbacks: .init(onCertificate: { _, _ in }, onConnected: {}, onFrame: { _ in },
                       onEnded: { _, _, _ in }, onCrash: { _ in }), testChannel: channel
    ))
    native.deliverTestFrame(.init(width: 2, height: 2, bytesPerRow: 8, data: Data(count: 16)))
    return native
  }

  private final class TestRDPInputTransport: MCPRDPInputTransport {
    let transportID = UUID()
    private let count = OSAllocatedUnfairLock(initialState: 0)
    var preemptions: Int { count.withLock { $0 } }
    var isViewOnly: Bool { false }
    var isControlCleanupLocked: Bool { false }
    func latestFrameSnapshot() -> (frame: RdpFramebuffer, geometryGeneration: UInt64, contentGeneration: UInt64)? { nil }
    var localInputGeneration: UInt64 { UInt64(preemptions) }
    func acquireMCPInputFence(expectedLocalInputGeneration: UInt64?) -> UInt64? {
      count.withLock { current in
        let generation = UInt64(current)
        return expectedLocalInputGeneration == nil || expectedLocalInputGeneration == generation ? generation + 1 : nil
      }
    }
    func dispatchMCPInput(
        _ messages: [RdpHelperMessage], fenceGeneration: UInt64,
        expectedGeometryGeneration: UInt64, expectedContentGeneration: UInt64,
        withAuthorizationFence: @escaping @Sendable (() -> RdpInputDispatchOutcome?) -> RdpInputDispatchOutcome?
    ) async -> RdpInputDispatchOutcome {
      .notDispatched
    }
    func preemptMCPInputAndReleaseHeld() -> Bool {
      count.withLock { $0 += 1 }
      return true
    }
  }

  #endif

  @Test func physicalRDPInputPreemptsBeforeForwarding() async throws {
    let renderer = RdpMetalRenderer()
    try renderer.uploadFrame(.init(width: 32, height: 32, bytesPerRow: 128, data: Data(count: 4096)))
    let view = RdpMetalHostingView(renderer: renderer, options: .init())
    let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 100, height: 100),
                          styleMask: [.titled], backing: .buffered, defer: false)
    window.isReleasedWhenClosed = false
    defer { window.close() }
    view.frame = NSRect(x: 0, y: 0, width: 100, height: 100)
    let screenPoint = CGPoint(x: 50, y: CGDisplayBounds(CGMainDisplayID()).height - 50)
    var calls: [String] = []
    view.onLocalUserInput = { calls.append("takeover") }
    view.onKeyEvent = { _ in calls.append("key") }
    view.onPointerEvent = { _, _, _ in calls.append("pointer") }

    func check(_ forwarded: String?, _ send: () -> Void, sourceLocation: SourceLocation = #_sourceLocation) {
      calls.removeAll()
      send()
      #expect(calls == ["takeover"] + (forwarded.map { [$0] } ?? []), sourceLocation: sourceLocation)
    }
    for type: NSEvent.EventType in [.mouseMoved, .leftMouseDragged, .rightMouseDragged,
                                     .otherMouseDragged, .leftMouseDown, .leftMouseUp,
                                     .rightMouseDown, .rightMouseUp, .otherMouseDown, .otherMouseUp] {
      let event = try #require(CGEvent(mouseEventSource: nil, mouseType: CGEventType(rawValue: UInt32(type.rawValue))!,
                                     mouseCursorPosition: screenPoint, mouseButton: .center))
      event.setIntegerValueField(.mouseEventButtonNumber, value: 2)
      let mouse = try #require(NSEvent(cgEvent: event))
      check("pointer") {
        switch type {
        case .mouseMoved: view.mouseMoved(with: mouse)
        case .leftMouseDragged: view.mouseDragged(with: mouse)
        case .rightMouseDragged: view.rightMouseDragged(with: mouse)
        case .otherMouseDragged: view.otherMouseDragged(with: mouse)
        case .leftMouseDown: view.mouseDown(with: mouse)
        case .leftMouseUp: view.mouseUp(with: mouse)
        case .rightMouseDown: view.rightMouseDown(with: mouse)
        case .rightMouseUp: view.rightMouseUp(with: mouse)
        case .otherMouseDown: view.otherMouseDown(with: mouse)
        case .otherMouseUp: view.otherMouseUp(with: mouse)
        default: Issue.record("Unexpected mouse event")
        }
      }
      if type == .leftMouseUp { check(nil) { view.mouseUp(with: mouse) } }
    }
    let scroll = try #require(CGEvent(scrollWheelEvent2Source: nil, units: .line, wheelCount: 1,
                                     wheel1: 1, wheel2: 0, wheel3: 0))
    scroll.location = screenPoint
    let wheel = try #require(NSEvent(cgEvent: scroll))
    check("pointer") { view.scrollWheel(with: wheel) }

    func key(_ type: NSEvent.EventType) throws -> NSEvent {
      try #require(NSEvent.keyEvent(with: type, location: .zero, modifierFlags: [], timestamp: 0,
                                   windowNumber: window.windowNumber, context: nil, characters: "a",
                                   charactersIgnoringModifiers: "a", isARepeat: false, keyCode: 0))
    }
    let down = try key(.keyDown)
    let up = try key(.keyUp)
    check("key") { view.keyDown(with: down) }
    check("key") { view.keyUp(with: up) }
    let modifier = try #require(CGEvent(keyboardEventSource: nil, virtualKey: 0x38, keyDown: true))
    modifier.type = .flagsChanged
    modifier.flags = [.maskShift, CGEventFlags(rawValue: 0x02)]
    let flags = try #require(NSEvent(cgEvent: modifier))
    check("key") { view.flagsChanged(with: flags) }
    modifier.flags = []
    let flagsUp = try #require(NSEvent(cgEvent: modifier))
    check("key") { view.flagsChanged(with: flagsUp) }

    window.contentView = view
    view.keyDown(with: down)
    let mouseDown = try #require(NSEvent.mouseEvent(with: .leftMouseDown, location: CGPoint(x: 50, y: 50),
                                                   modifierFlags: [], timestamp: 0, windowNumber: window.windowNumber,
                                                   context: nil, eventNumber: 0, clickCount: 1, pressure: 1))
    view.mouseDown(with: mouseDown)
    calls.removeAll()
    view.releasePressedInput()
    #expect(calls == ["key", "pointer"])

    view.keyDown(with: down)
    view.mouseDown(with: mouseDown)
    calls.removeAll()
    NotificationCenter.default.post(name: NSWindow.didResignKeyNotification, object: window)
    #expect(await waitUntil { calls.count >= 2 })
    #expect(calls == ["key", "pointer"])
    view.keyDown(with: down)
    calls.removeAll()
    view.setViewOnly(true)
    #expect(calls == ["key"])
  }

  @Test func missingHelperAndCopySnippets() async {
    let path = "/test/Mac Remote Workspace's/mrw-mcp"
    let model = MCPAgentViewModel(service: MCPAgentService(socketPath: ""), helperPath: path,
                                  helperExistsCheck: { _ in false })
    #expect(!model.helperExists)
    #expect(model.jsonConfigSnippet == MCPClientConfigEditor.jsonSnippet(command: path))
    #expect(model.tomlConfigSnippet == MCPClientConfigEditor.tomlSnippet(command: path))
    #expect(model.claudeCodeCommandSnippet == MCPClientConfigEditor.claudeCodeCLICommand(command: path))
    #expect(model.helperPathSnippet == path)
    await model.shutdown()
  }

  @Test func batchInstallsValidFilesAndReportsFailures() async throws {
    let home = URL(fileURLWithPath: "/private/tmp", isDirectory: true).appendingPathComponent(UUID().uuidString)
    let files = FileManager.default
    try files.createDirectory(at: home, withIntermediateDirectories: true)
    defer { try? files.removeItem(at: home) }

    let contents = Data("{}".utf8)
    func config(_ id: String, contents: Data) throws -> URL {
      let client = try #require(MCPAgentClient.all.first { $0.id == id })
      let url = URL(fileURLWithPath: try #require(client.configPath(homeDirectory: home.path)))
      try files.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
      try contents.write(to: url)
      return url
    }
    let valid = try ["gemini", "amazon-q"].map { try config($0, contents: contents) }
    let stale = try config("claude-code", contents: contents)
    let commentData = Data("{ // keep this comment\n}".utf8)
    let jsonc = try config("cline", contents: commentData)
    let link = try config("roo", contents: contents)
    let preReviewLink = try config("opencode", contents: contents)
    let model = MCPAgentViewModel(service: MCPAgentService(socketPath: ""), socketPath: "", homeDirectory: home.path,
                                  helperPath: "/test/mrw-mcp", helperExistsCheck: { _ in true })
    await model.refreshClients()
    try files.removeItem(at: preReviewLink)
    try files.createSymbolicLink(at: preReviewLink, withDestinationURL: valid[0])
    await model.prepareBatchConfigEdit()
    let review = try #require(model.batchConfigReview)
    #expect(Set(review.items.map(\.path)).isSuperset(of: (valid + [stale, jsonc, link]).map(\.path)))
    #expect(!review.items.contains { $0.path == preReviewLink.path })
    #expect(model.configError?.contains("opencode") == true)

    let newer = Data("{\"changed\":true}".utf8)
    try newer.write(to: stale)
    try files.removeItem(at: link)
    try files.createSymbolicLink(at: link, withDestinationURL: stale)
    await model.confirmBatchConfigEdit(review)

    for url in valid {
      #expect(try String(contentsOf: url, encoding: .utf8).contains(MCPAgentClient.serverName))
      let backup = url.path + ".mrw-backup"
      #expect(try Data(contentsOf: URL(fileURLWithPath: backup)) == contents)
      #expect(try files.attributesOfItem(atPath: backup)[.posixPermissions] as? Int == 0o600)
    }
    #expect(try Data(contentsOf: stale) == newer)
    #expect(try Data(contentsOf: jsonc) == commentData)
    #expect(try files.destinationOfSymbolicLink(atPath: link.path) == stale.path)
    for name in ["Claude Code", "Cline", "Roo Code", "opencode"] {
      #expect(model.configError?.contains(name) == true)
    }
    #expect(model.configNotice != nil)
    await model.shutdown()
  }

  @Test func connectedViewOnlyUpdateStripsInputWithoutChangingEpoch() async throws {
    let registry = MCPLiveSessionRegistry()
    let registration = MCPLiveSessionRegistration(registry: registry, protocolKind: .rdp, environment: .development)
    registration.updateState(.connected)
    try #require(await waitUntil { registration.currentEpoch != nil })
    let id = try #require(registration.id)
    let epoch = try #require(registration.currentEpoch)
    let peerID = UUID()
    let grant = try await registry.grantSession(peerID: peerID, sessionID: id, expectedEpoch: epoch,
                                                capabilities: [.sessionMetadata, .rdpSnapshot, .rdpInput],
                                                durationSeconds: 60)
    registration.updateState(.connected, isViewOnly: true)
    let deadline = ContinuousClock.now + .seconds(2)
    while await registry.snapshot().sessions.first?.isViewOnly != true, ContinuousClock.now < deadline {
      try await Task.sleep(for: .milliseconds(10))
    }
    #expect(await registry.snapshot().sessions.first?.isViewOnly == true)
    let updated = await registry.activeGrant(peerID: peerID, sessionID: id, epoch: epoch)
    #expect(updated?.id == grant.id)
    #expect(updated?.capabilities == [.sessionMetadata, .rdpSnapshot])
    #expect(updated?.remainingLeaseAllowance == 0)
    #expect(registration.currentEpoch == epoch)
  }

  @Test func disabledByDefaultAndShutdownPreservesPreference() async {
    let suite = "mcp-tests-\(UUID())"
    let defaults = UserDefaults(suiteName: suite)!
    defer { defaults.removePersistentDomain(forName: suite) }
    let service = MCPAgentService(socketPath: "")
    let model = MCPAgentViewModel(service: service, defaults: defaults, socketPath: "")
    #expect(!model.isEnabled)
    await model.launch()
    #expect(!(await service.snapshot()).isEnabled)
    await model.setEnabled(true)
    await model.shutdown()
    #expect(!(await service.snapshot()).isEnabled)
    #expect(defaults.bool(forKey: MCPAgentViewModel.enabledKey))
  }

  @Test func configRequiresConfirmationAndRejectsStaleFiles() async throws {
    let home = URL(fileURLWithPath: "/private/tmp", isDirectory: true).appendingPathComponent(UUID().uuidString)
    try FileManager.default.createDirectory(at: home, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: home) }
    let client = try #require(MCPAgentClient.all.first { $0.id == "claude-desktop" })
    let path = try #require(client.configPath(homeDirectory: home.path))
    let url = URL(fileURLWithPath: path)
    try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
    let model = MCPAgentViewModel(service: MCPAgentService(), homeDirectory: home.path, helperPath: "/test/mrw-mcp",
                                  helperExistsCheck: { _ in true })
    await model.prepareConfigEdit(client, remove: false)
    let review = try #require(model.configReview)
    #expect(review.path == path)
    #expect(!FileManager.default.fileExists(atPath: path))
    model.cancelConfigEdit()
    await model.confirmConfigEdit(review)
    #expect(!FileManager.default.fileExists(atPath: path))

    await model.prepareConfigEdit(client, remove: false)
    let stale = try #require(model.configReview)
    let changed = Data("{}".utf8)
    try changed.write(to: url)
    await model.confirmConfigEdit(stale)
    #expect(model.configError != nil)
    #expect(try Data(contentsOf: url) == changed)

    await model.prepareConfigEdit(client, remove: false)
    let fresh = try #require(model.configReview)
    await model.confirmConfigEdit(fresh)
    #expect(model.configError == nil)
    let backup = path + ".mrw-backup"
    #expect(try Data(contentsOf: URL(fileURLWithPath: backup)) == changed)
    let attributes = try FileManager.default.attributesOfItem(atPath: backup)
    #expect((attributes[.posixPermissions] as? NSNumber)?.intValue == 0o600)
  }

  @Test func pendingApprovalFollowsVisibleAndKeyWindows() async throws {
    let suite = "mcp-tests-\(UUID())"
    let defaults = UserDefaults(suiteName: suite)!
    defer { defaults.removePersistentDomain(forName: suite) }
    let service = MCPAgentService(socketPath: "")
    let model = MCPAgentViewModel(service: service, defaults: defaults, socketPath: "")
    await model.setEnabled(true)

    let primary = UUID()
    let secondary = UUID()
    model.updateApprovalPresenter(id: primary, isEligible: true, isKey: false)
    model.updateApprovalPresenter(id: secondary, isEligible: true, isKey: true)

    let client = MCPClientIdentity(reportedName: "test", executablePath: "/test/agent", isInitialized: true)
    await service.attachPeer(client.peerID, executablePath: client.executablePath)
    let request = Task { await service.callTool("sessions_list", arguments: [:], client: client) }
    do {
      #expect(await waitUntil { model.pendingApprovals.first?.peerID == client.peerID })
      let approval = try #require(model.pendingApprovals.first)
      #expect(model.approval(for: secondary)?.id == approval.id)

      model.updateApprovalPresenter(id: secondary, isEligible: true, isKey: false)
      model.updateApprovalPresenter(id: primary, isEligible: true, isKey: true)
      #expect(model.approval(for: primary)?.id == approval.id)

      model.updateApprovalPresenter(id: primary, isEligible: false, isKey: false)
      #expect(model.approval(for: primary) == nil)
      #expect(model.approval(for: secondary)?.id == approval.id)

      model.updateApprovalPresenter(id: secondary, isEligible: false, isKey: false)
      #expect(model.approval(for: secondary) == nil)
      model.updateApprovalPresenter(id: secondary, isEligible: true, isKey: false)
      model.updateApprovalPresenter(id: primary, isEligible: true, isKey: true)
      #expect(model.approval(for: primary)?.id == approval.id)
      #expect(model.approval(for: secondary) == nil)
    } catch {
      await model.shutdown()
      throw error
    }
    await model.shutdown()
    _ = await request.value
  }

  @Test func miniaturizingWindowHandsPendingApprovalToAnotherWindow() async throws {
    let suite = "mcp-tests-\(UUID())"
    let defaults = UserDefaults(suiteName: suite)!
    defer { defaults.removePersistentDomain(forName: suite) }
    let service = MCPAgentService(socketPath: "")
    let model = MCPAgentViewModel(service: service, defaults: defaults, socketPath: "")
    await model.setEnabled(true)

    func makeWindow() -> NSWindow {
      let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 400, height: 300),
                            styleMask: [.titled, .closable, .miniaturizable], backing: .buffered, defer: false)
      window.isReleasedWhenClosed = false
      window.contentView = NSHostingView(rootView: Text("Test").modifier(MCPApprovalDialogModifier(model: model)))
      window.makeKeyAndOrderFront(nil)
      return window
    }
    let windowA = makeWindow()
    let windowB = makeWindow()
    defer { windowA.close(); windowB.close() }

    #expect(await waitUntil { windowA.isVisible && windowB.isVisible })
    windowA.miniaturize(nil)
    #expect(await waitUntil { windowA.isMiniaturized })

    let client = MCPClientIdentity(reportedName: "test", executablePath: "/test/agent", isInitialized: true)
    await service.attachPeer(client.peerID, executablePath: client.executablePath)
    let request = Task { await service.callTool("sessions_list", arguments: [:], client: client) }
    #expect(await waitUntil { windowB.attachedSheet != nil })
    #expect(windowA.attachedSheet == nil)
    await model.shutdown()
    _ = await request.value
  }

  @Test func attachmentDecisionsGrantsAndEmergencyStop() async throws {
    let suite = "mcp-tests-\(UUID())"
    let defaults = UserDefaults(suiteName: suite)!
    defer { defaults.removePersistentDomain(forName: suite) }
    let service = MCPAgentService(socketPath: "")
    let model = MCPAgentViewModel(service: service, defaults: defaults, socketPath: "")
    await model.setEnabled(true)
    do {
      try await checkConsentAndGrants(model, service: service)
    } catch {
      await model.shutdown()
      throw error
    }
    await model.shutdown()
  }

  private func checkConsentAndGrants(_ model: MCPAgentViewModel, service: MCPAgentService) async throws {
    let primary = UUID()
    let secondary = UUID()
    model.updateApprovalPresenter(id: primary, isEligible: true, isKey: true)
    model.updateApprovalPresenter(id: secondary, isEligible: true, isKey: false)
    defer { model.unmountApprovalPresenter(secondary) }

    let denied = MCPClientIdentity(reportedName: "ignored", executablePath: "/test/agent", isInitialized: true)
    await service.attachPeer(denied.peerID, executablePath: denied.executablePath)
    await withTaskGroup(of: MCPToolResult.self) { group in
      group.addTask { await service.callTool("sessions_list", arguments: [:], client: denied) }
      guard await waitUntil({ model.pendingApprovals.first?.peerID == denied.peerID }),
        let approval = model.pendingApprovals.first else {
        await service.shutdown()
        Issue.record("No denial prompt")
        return
      }
      #expect(model.approval(for: primary)?.id == approval.id)
      #expect(model.approval(for: secondary) == nil)
      model.unmountApprovalPresenter(primary)
      #expect(model.approval(for: primary) == nil)
      #expect(model.approval(for: secondary)?.id == approval.id)
      await model.denyConnection(approval.id)
      #expect(await group.next() == .error("CONSENT_DECLINED"))
    }

    let approved = MCPClientIdentity(reportedName: "ignored", executablePath: "/test/agent", isInitialized: true)
    await service.attachPeer(approved.peerID, executablePath: approved.executablePath)
    await withTaskGroup(of: MCPToolResult.self) { group in
      group.addTask { await service.callTool("sessions_list", arguments: [:], client: approved) }
      guard await waitUntil({ model.pendingApprovals.first?.peerID == approved.peerID }),
        let approval = model.pendingApprovals.first else {
        await service.shutdown()
        Issue.record("No approval prompt")
        return
      }
      await model.approveConnection(approval.id)
      #expect(await group.next() != .error("CONSENT_DECLINED"))
    }
    #expect(await waitUntil { model.connectedClients.contains { $0.id == approved.peerID && $0.isApproved } })

    let registration = MCPLiveSessionRegistration(registry: service.registry, protocolKind: .rdp, environment: .production)
    registration.updateState(.connected)
    #expect(await waitUntil { model.sessions.first?.state == .connected })
    let reviewed = try #require(model.sessions.first)
    await #expect(throws: MCPLiveSessionRegistry.SharingError.productionOverrideRequired) {
      try await model.grantSessionAccess(peerID: approved.peerID, sessionID: reviewed.id, expectedEpoch: reviewed.epoch,
                                         capabilities: [.sessionMetadata])
    }
    registration.updateState(.disconnected)
    registration.updateState(.connected)
    #expect(await waitUntil {
      model.sessions.first?.state == .connected && model.sessions.first?.epoch != reviewed.epoch
    })
    await #expect(throws: MCPLiveSessionRegistry.SharingError.staleEpoch) {
      try await model.grantSessionAccess(peerID: approved.peerID, sessionID: reviewed.id, expectedEpoch: reviewed.epoch,
                                         capabilities: [.sessionMetadata], allowProductionOverride: true)
    }
    let current = try #require(model.sessions.first)
    try await model.grantSessionAccess(peerID: approved.peerID, sessionID: current.id, expectedEpoch: current.epoch,
                                       capabilities: [.sessionMetadata], allowProductionOverride: true)
    #expect(await waitUntil { model.activeGrants.count == 1 })

    await model.stopAllAgents()
    #expect(await waitUntil { model.isStopped && model.activeGrants.isEmpty && model.connectedClients.isEmpty })

    registration.close()
    #expect(await waitUntil { model.sessions.isEmpty })
  }

  @Test(.enabled(if: ProcessInfo.processInfo.environment["MRW_NATIVE_FIXTURE_ROOT"] != nil))
  func authenticatedSSHSessionCanGrantAndStopSharing() async throws {
    let env = ProcessInfo.processInfo.environment
    let address = try #require(env["MRW_NATIVE_SSH_HOST"])
    let port = try #require(env["MRW_NATIVE_SSH_PORT"].flatMap(Int.init))
    let username = try #require(env["MRW_NATIVE_SSH_USER"])
    let root = try #require(env["MRW_NATIVE_FIXTURE_ROOT"])
    let agentSocket = try #require(env["MRW_NATIVE_AGENT_SOCK"])
    let suite = "mcp-tests-\(UUID())"
    let defaults = UserDefaults(suiteName: suite)!
    defer { defaults.removePersistentDomain(forName: suite) }
    let service = MCPAgentService(socketPath: "")
    let model = MCPAgentViewModel(service: service, defaults: defaults, socketPath: "")
    await model.setEnabled(true)
    defer { Task { await model.shutdown() } }

    let peer = MCPClientIdentity(reportedName: "ignored", executablePath: "/test/agent", isInitialized: true)
    await service.attachPeer(peer.peerID, executablePath: peer.executablePath)
    await withTaskGroup(of: MCPToolResult.self) { group in
      group.addTask { await service.callTool("sessions_list", arguments: [:], client: peer) }
      if await waitUntil({ model.pendingApprovals.first?.peerID == peer.peerID }),
         let approval = model.pendingApprovals.first {
        await model.approveConnection(approval.id)
        #expect(await group.next() != .error("CONSENT_DECLINED"))
      } else {
        await model.shutdown()
        Issue.record("No approval prompt")
      }
    }

    let ssh = SSHSessionViewModel(
      host: HostRecord(id: "fixture", workspaceID: "fixture", displayName: "SSH fixture",
                       address: address, environment: .development, version: 1),
      mcpRegistry: service.registry
    )
    defer { ssh.disconnect() }
    ssh.startSSHSession(configuration: NativeSSHConfiguration(
      host: address, port: port, username: username,
      knownHostsFileURL: URL(fileURLWithPath: root).appendingPathComponent("known_hosts"),
      authentication: .agent(socketURL: URL(fileURLWithPath: agentSocket))
    ))
    #expect(await waitUntil { model.sessions.first?.state == .connected })
    let session = try #require(model.sessions.first)
    #expect(session.protocolKind == .ssh)
    try await model.grantSessionAccess(peerID: peer.peerID, sessionID: session.id, expectedEpoch: session.epoch,
                                       capabilities: [.sessionMetadata])
    #expect(await waitUntil {
      model.activeGrants.contains { $0.sessionID == session.id && $0.epoch == session.epoch }
    })
    await model.stopSharing(sessionID: session.id)
    #expect(await waitUntil { model.activeGrants.isEmpty })

    try await model.grantSessionAccess(peerID: peer.peerID, sessionID: session.id, expectedEpoch: session.epoch,
                                       capabilities: [.sessionMetadata])
    ssh.disconnect()
    #expect(await waitUntil {
      model.activeGrants.isEmpty && model.sessions.first?.state == .disconnected &&
        model.sessions.first?.epoch != session.epoch
    })
  }

  @Test func shutdownCancelsPendingApprovalAndObservation() async {
    let suite = "mcp-tests-\(UUID())"
    let defaults = UserDefaults(suiteName: suite)!
    defer { defaults.removePersistentDomain(forName: suite) }
    let service = MCPAgentService(socketPath: "")
    let model = MCPAgentViewModel(service: service, defaults: defaults, socketPath: "")
    await model.setEnabled(true)

    let peer = MCPClientIdentity(reportedName: "ignored", executablePath: "/test/agent", isInitialized: true)
    await service.attachPeer(peer.peerID, executablePath: peer.executablePath)
    async let result = service.callTool("sessions_list", arguments: [:], client: peer)
    #expect(await waitUntil { !model.pendingApprovals.isEmpty })
    await model.shutdown()
    #expect(await result == .error("DISABLED"))
    #expect(model.snapshot == nil)
    #expect(!(await service.snapshot()).isListening)
  }

  #if DEBUG
  enum QueuedProposal: CaseIterable {
    case enter, interrupt, replies, unfinished, delete, killLine, revoke, stop, partial
    case escaped, quoted, heredoc, binaryOperator, compound, opaque, balanced, interruptThenType
    case singleQuote, backtick, pipe, orOperator, parenthesis, brace, closedHeredoc, hereString, substitution

    case functionHeader, spacedFunctionHeader, namedFunction, namedFunctionWithParens, completeFunction
    case functionKeyword, functionWithSubshell, tabbedFunctionHeader

    var shellInput: String? {
      switch self {
      case .escaped: "echo \u{5C}\r"
      case .quoted: "echo \"unclosed\r"
      case .singleQuote: "echo 'unclosed\r"
      case .backtick: "echo `date\r"
      case .pipe: "echo ok | # comment\r"
      case .orOperator: "echo ok ||\r"
      case .parenthesis: "(echo ok\r"
      case .brace: "{ echo ok\r"
      case .closedHeredoc: "cat <<-'EOF'\r\tbody\r\tEOF\r"
      case .hereString: "cat <<< 'ok'\r"
      case .substitution: "echo \"$(echo\rhello)\"\r"
      case .heredoc: "cat <<EOF\r"
      case .binaryOperator: "echo ok &&\r"
      case .compound: "if true; then\r"
      case .opaque: "draft\u{15}\r"
      case .balanced: "if true; then\recho hello\rfi\r"
      case .interruptThenType: "echo \u{5C}\r\u{3}draft"
      case .functionHeader: "foo()\r"
      case .tabbedFunctionHeader: "foo\t()\r"
      case .spacedFunctionHeader: "foo ()\r"
      case .namedFunction: "function foo\r"
      case .namedFunctionWithParens: "function foo()\r"
      case .completeFunction: "foo() { echo hi; }\r"
      case .functionKeyword: "function\r"
      case .functionWithSubshell: "foo()\r(echo hi)\r"
      default: nil
      }
    }
  }

  @Test(.timeLimit(.minutes(1)), arguments: QueuedProposal.allCases)
  func approvedProposalUsesSSHIOQueue(_ scenario: QueuedProposal) async throws {
    var fds: [Int32] = [-1, -1]
    try #require(socketpair(AF_UNIX, SOCK_STREAM, 0, &fds) == 0)
    let reader = fds[0]
    let writer = fds[1]
    let session = NativeSSHSession(testWriteFD: writer)
    defer { session.close(); Darwin.close(reader) }
    try #require(fcntl(writer, F_SETFL, O_NONBLOCK) == 0)
    try #require(fcntl(reader, F_SETFL, O_NONBLOCK) == 0)
    if scenario == .partial {
      var capacity: Int32 = 4096
      try #require(setsockopt(writer, SOL_SOCKET, SO_SNDBUF, &capacity,
                              socklen_t(MemoryLayout<Int32>.size)) == 0)
    }

    let service = MCPAgentService(socketPath: "", permissions: .init(isEnabled: true, allowSSHPropose: true))
    let model = MCPAgentViewModel(service: service, socketPath: "")
    let ssh = SSHSessionViewModel(
      host: HostRecord(id: "fixture", workspaceID: "fixture", displayName: "SSH fixture",
                       address: "localhost", environment: .development, version: 1),
      mcpRegistry: service.registry
    )
    defer { ssh.disconnect() }
    ssh.installTestSSHSession(session)
    let peer = MCPClientIdentity(reportedName: "test", executablePath: "/test/agent", isInitialized: true)
    await service.attachPeer(peer.peerID, executablePath: peer.executablePath)
    let snapshots = await service.onSnapshotChange
    let request = Task { await service.callTool("sessions_list", arguments: [:], client: peer) }
    for await snapshot in snapshots {
      if let approval = snapshot.pendingApproval {
        await service.resolveApproval(id: approval.id, allow: true)
        break
      }
    }
    _ = await request.value
    try #require(await waitUntil { ssh.mcpRegistration.currentEpoch != nil })
    let id = try #require(ssh.mcpRegistration.id)
    let epoch = try #require(ssh.mcpRegistration.currentEpoch)
    let grant = try await service.grantSession(peerID: peer.peerID, sessionID: id, expectedEpoch: epoch,
                                               capabilities: [.sessionMetadata, .sshPropose], durationSeconds: 60)
    if scenario == .revoke || scenario == .stop {
      try #require(await waitUntil { model.activeGrants.contains { $0.id == grant.id } })
    }
    let command = scenario == .partial ? "echo " + String(repeating: "x", count: 8187) : "pwd"
    let response = await service.callTool(
      "ssh_propose_command", arguments: [
        "sessionId": .string(id.uuidString), "epoch": .string(epoch.uuidString), "command": .string(command),
      ], client: peer
    )
    try #require(!response.isError)
    if scenario == .revoke || scenario == .stop {
      #expect(await waitUntil { model.isActing(sessionID: id) })
      #expect(!model.isActing(sessionID: UUID()))
    }
    let proposal = try #require(await service.snapshot().pendingSSHProposals.first)

    let queueGate = DispatchSemaphore(value: 0)
    let replies = Array("\u{1B}[?1;2c\u{1B}[>0;1;0c\u{1B}[4;2R\u{1B}]10;rgb:00/00/00\u{7}\u{1B}]11;rgb:00/00/00\u{1B}\\"
      .utf8)
    let typed = Array("draft".utf8)
    if scenario != .partial {
      ssh.enqueueTestIO { _ = queueGate.wait(timeout: .now() + 8) }
      if scenario == .replies {
        ssh.sendRaw(replies[...])
      } else if let input = scenario.shellInput {
        ssh.send(input)
      } else {
        ssh.send("draft")
        switch scenario {
        case .enter, .revoke, .stop: ssh.sendRaw([UInt8(13)][...])
        case .interrupt: ssh.sendControlCharacter("C")
        case .delete: ssh.sendControlCharacter("D")
        case .killLine: ssh.sendControlCharacter("U")
        default: break
        }
      }
    }
    defer { queueGate.signal() }
    let approval = Task { await model.approveProposal(proposal, session: ssh) }
    if scenario != .partial {
      let arguments: MCPJSONValue = [
        "sessionId": .string(id.uuidString), "epoch": .string(epoch.uuidString),
        "proposalId": .string(proposal.id.uuidString),
      ]
      let deadline = ContinuousClock.now + .seconds(2)
      var sending = false
      repeat {
        let status = await service.callTool("ssh_proposal_status", arguments: arguments, client: peer)
        sending = status.jsonValue.compactText.contains("sending")
        if !sending { try await Task.sleep(for: .milliseconds(10)) }
      } while !sending && ContinuousClock.now < deadline
      #expect(sending)
      if scenario == .revoke { await service.revokeGrant(grantID: grant.id) }
      if scenario == .stop { await service.stopAgents() }
    }
    queueGate.signal()
    let result = await approval.value
    if scenario == .revoke || scenario == .stop {
      #expect(await waitUntil { !model.isActing(sessionID: id) })
    }

    var bytes = [UInt8](repeating: 0, count: 8193)
    var received: [UInt8] = []
    while true {
      let count = Darwin.read(reader, &bytes, bytes.count)
      guard count > 0 else { break }
      received.append(contentsOf: bytes.prefix(count))
    }
    switch scenario {
    case .balanced, .closedHeredoc, .hereString, .substitution, .completeFunction, .functionWithSubshell:
      #expect(result == .sent)
      #expect(received == Array((try #require(scenario.shellInput) + "pwd\n").utf8))
    case .escaped, .quoted, .heredoc, .binaryOperator, .compound, .opaque, .interruptThenType,
         .singleQuote, .backtick, .pipe, .orOperator, .parenthesis, .brace,
         .functionHeader, .spacedFunctionHeader, .namedFunction, .namedFunctionWithParens,
         .functionKeyword, .tabbedFunctionHeader:
      #expect(result == .unfinishedLine)
      #expect(received == Array(try #require(scenario.shellInput).utf8))
      #expect(ssh.status == .running && session.isAuthenticated)
      if scenario == .escaped || scenario == .functionHeader {
        ssh.sendControlCharacter("C")
        let retry = await service.callTool(
          "ssh_propose_command", arguments: [
            "sessionId": .string(id.uuidString), "epoch": .string(epoch.uuidString), "command": .string(command),
          ], client: peer
        )
        try #require(!retry.isError)
        let next = try #require(await service.snapshot().pendingSSHProposals.first)
        #expect(await model.approveProposal(next, session: ssh) == .sent)
        let count = Darwin.read(reader, &bytes, bytes.count)
        #expect(count == 5)
        #expect(Array(bytes.prefix(max(0, count))) == [3] + Array("pwd\n".utf8))
      }
    case .enter, .interrupt, .replies:
      #expect(result == .sent)
      let prefix = scenario == .replies ? replies : typed + [scenario == .enter ? 13 : 3]
      #expect(received == prefix + Array("pwd\n".utf8))
    case .unfinished, .delete, .killLine:
      #expect(result == .unfinishedLine)
      let suffix: [UInt8] = scenario == .delete ? [4] : scenario == .killLine ? [21] : []
      #expect(received == typed + suffix)
      #expect(ssh.status == .running && session.isAuthenticated)
    case .stop, .revoke:
      #expect(result == .cancelled)
      #expect(received == typed + [13])
      #expect(session.isAuthenticated)
    case .partial:
      #expect(result == .partialWriteDisconnected)
      #expect(ssh.status == .disconnected(exitCode: nil))
      #expect(!received.isEmpty && received.count < command.utf8.count + 1)
      #expect(!received.contains(10))
      #expect(!session.isAuthenticated)
    }
    await service.shutdown()
  }
  #endif

  private func waitUntil(_ predicate: () -> Bool) async -> Bool {
    let deadline = ContinuousClock.now + .seconds(2)
    while !predicate(), ContinuousClock.now < deadline {
      try? await Task.sleep(for: .milliseconds(10))
    }
    return predicate()
  }
}
