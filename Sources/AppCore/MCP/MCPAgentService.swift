import Foundation
import os

public struct MCPConnectedPeerSummary: Identifiable, Equatable, Sendable {
  public var id: UUID { peerID }
  public let peerID: UUID
  public let executablePath: String
  public let isApproved: Bool
  public let connectedAt: Date
}

public struct MCPApprovalPrompt: Equatable, Sendable {
  public let peerID: UUID
  /// Local executable attribution. This path is not a trust decision.
  public let executablePath: String
  public let requestedTool: String
}

public enum MCPActivityOutcome: String, Equatable, Sendable { case allowed, denied, error }

public struct MCPActivityEntry: Identifiable, Equatable, Sendable {
  public let id: UUID
  public let timestamp: Date
  public let peerIDShort: String
  public let tool: String
  public let sessionIDShort: String
  public let outcome: MCPActivityOutcome
  public let errorCode: String
  public let durationMs: Int
  public let byteCount: Int
}

public struct MCPAgentSnapshot: Equatable, Sendable {
  public let isEnabled: Bool
  public let isListening: Bool
  public let listenError: String?
  public let permissions: GlobalPermissions
  public let connectedPeers: [MCPConnectedPeerSummary]
  public let pendingApproval: MCPApprovalQueue<MCPApprovalPrompt>.Entry?
  public let activity: [MCPActivityEntry]
  public let sessions: [MCPLiveSessionRecord]
  public let grants: [MCPSessionGrant]
  public let pendingSSHProposals: [MCPSSHProposal]
  public var lastActingSessionID: UUID?
  public var lastActingAt: Date?
  public var activeRDPLeases: [MCPRDPLeaseSummary] = []
}

public actor MCPAgentService: MCPToolHost {
  public static var defaultSocketPath: String {
    FileManager.default.homeDirectoryForCurrentUser
      .appendingPathComponent("Library/Application Support/MacRemoteWorkspace/mcp/mcp.sock").path
  }

  public nonisolated let registry: MCPLiveSessionRegistry

  private enum Code: String {
    case none = "NONE"
    case accessDenied = "ACCESS_DENIED"
    case consentDeclined = "CONSENT_DECLINED"
    case stopped = "STOPPED"
    case staleEpoch = "STALE_EPOCH"
    case disabled = "DISABLED"
    case invalidRequest = "INVALID_REQUEST"
    case toolError = "TOOL_ERROR"
  }

  private enum SocketEvent: Sendable {
    case connect(UUID, MCPAuthenticatedPeer)
    case line(UUID, Data, UInt64)
    case close(UUID)
  }

  private struct MetadataReply: Sendable {
    let tool: String
    let started: UInt64
    let sessions: [MCPLiveSessionRecord]
  }

  private struct ScreenshotReply {
    let fence: MCPSocketServer.FirstWriteFence
    let onFirstWriteOutcome: @Sendable (MCPSocketServer.FirstWriteOutcome) -> Void
  }

  private struct QueuedFrame {
    let data: Data
    let receivedAt: UInt64
  }

  private struct FrameContext: Sendable {
    let id: UUID
    let receivedAt: UInt64
  }

  @TaskLocal private static var currentFrame: FrameContext?
  private static let legacyFrameID = UUID(uuidString: "00000000-0000-0000-0000-000000000000")!

  private static let maxOutstandingCallsPerPeer = 8
  private static let maxOutstandingCallsGlobal = 32

  private struct Peer {
    let executablePath: String
    let connectedAt = Date()
    let session: MCPSession
    var isInitialized = false
    var frames: [QueuedFrame] = []
    var inFlight: [UUID: Task<Void, Never>] = [:]
    var cleanupReplyFrames: Set<UUID> = []
    var releaseAttemptFrames: Set<UUID> = []
    var inputReplyLeases: [UUID: (leaseID: UUID, owner: RDPOwner)] = [:]
    var dropOnOutboundOverflowFrames: Set<UUID> = []
    var cleanupInFlight: [UUID: Task<Void, Never>] = [:]
    var metadataReplies: [UUID: MetadataReply] = [:]
    var screenshotReplies: [UUID: ScreenshotReply] = [:]
  }

  // An attachment must not keep the service alive through the session's tool host.
  private struct ToolHost: MCPToolHost {
    weak var service: MCPAgentService?

    func toolDefinitions() async -> [MCPToolDefinition] { await service?.toolDefinitions() ?? [] }
    func serverInstructions() async -> String { await service?.serverInstructions() ?? "" }
    func callTool(_ name: String, arguments: MCPJSONValue, client: MCPClientIdentity) async -> MCPToolResult {
      await service?.callTool(name, arguments: arguments, client: client, deferMetadata: true) ?? .error(Code.disabled.rawValue)
    }
  }

  private let socketPath: String
  private let clock: any MCPMonotonicClock
  private let sshProposals: MCPSSHProposalService
  private var rdpInput: MCPRDPInputLeaseService
  private var leaseExpiry: Task<Void, Never>?
  private var scheduledLeaseDeadline: UInt64?
  private var takeoverGenerationBySession: [UUID: UInt64] = [:]
  private var rdpRevocations: [UUID: RDPRevocation] = [:]
  private var rdpObservation: MCPRDPObservationService
  private var rdpPermissionFence: OSAllocatedUnfairLock<Bool>
  private var rdpSnapshotPermissionFence: OSAllocatedUnfairLock<Bool>
  private let authenticator: any MCPPeerAuthenticator
  private var permissions: GlobalPermissions
  private var server: MCPSocketServer?
  #if DEBUG
  private var observesRegistryForTesting = true
  func disableRegistryObservationForTesting() { observesRegistryForTesting = false }
  var outstandingFrameCountForTesting: Int { totalInitializedInFlight }
  var socketServerForTesting: MCPSocketServer? { server }
  var rdpInputPermissionFenceForTesting: OSAllocatedUnfairLock<Bool> { rdpPermissionFence }
  private var afterSessionHandleBeforeFinishFrameForTesting: (@Sendable (UUID, MCPJSONValue?) async -> Void)?
  func setAfterSessionHandleBeforeFinishFrameForTesting(_ hook: (@Sendable (UUID, MCPJSONValue?) async -> Void)?) {
    afterSessionHandleBeforeFinishFrameForTesting = hook
  }
  private var onFinishFrameSendForTesting:
    (@Sendable (MCPJSONValue?, MCPSocketServer.SendOverflowPolicy, MCPSocketServer.SendResult) -> Void)?
  func setOnFinishFrameSendForTesting(
    _ hook: (@Sendable (MCPJSONValue?, MCPSocketServer.SendOverflowPolicy, MCPSocketServer.SendResult) -> Void)?
  ) {
    onFinishFrameSendForTesting = hook
  }
  private var beforeMetadataRDPFenceForTesting: (@Sendable () -> Void)?
  func setBeforeMetadataRDPFenceForTesting(_ hook: (@Sendable () -> Void)?) {
    beforeMetadataRDPFenceForTesting = hook
  }
  private var rdpInputTransportsForTesting: [UUID: any MCPRDPInputTransport] = [:]
  func setRDPInputTransportForTesting(_ transport: any MCPRDPInputTransport, sessionID: UUID) {
    rdpInputTransportsForTesting[sessionID] = transport
  }
  func storeRDPObservationForTesting(_ observation: MCPRDPObservationRecord) { rdpObservation.store(observation) }
  var observationCountForTesting: Int { rdpObservation.countForTesting }
  private var beforeRDPInitialAuthorization: (@Sendable () async -> Void)?
  func setBeforeRDPInitialAuthorizationForTesting(_ hook: @escaping @Sendable () async -> Void) {
    beforeRDPInitialAuthorization = hook
  }

  private var beforeRDPLeaseAllowanceConsumption: (@Sendable () async -> Void)?
  func setBeforeRDPLeaseAllowanceConsumptionForTesting(_ hook: @escaping @Sendable () async -> Void) {
    beforeRDPLeaseAllowanceConsumption = hook
  }

  private var afterRDPLeaseAllowanceConsumption: (@Sendable () async -> Void)?
  func setAfterRDPLeaseAllowanceConsumptionForTesting(_ hook: @escaping @Sendable () async -> Void) {
    afterRDPLeaseAllowanceConsumption = hook
  }

  private var screenshotEncodingHook: (@Sendable () async -> Void)?
  func setScreenshotEncodingHookForTesting(_ hook: @escaping @Sendable () async -> Void) {
    screenshotEncodingHook = hook
  }

  private var screenshotWriteHook: (@Sendable (OSAllocatedUnfairLock<Bool>) -> Void)?
  func setScreenshotWriteHookForTesting(_ hook: @escaping @Sendable (OSAllocatedUnfairLock<Bool>) -> Void) {
    screenshotWriteHook = hook
  }
  #endif
  private var socketEvents: Task<Void, Never>?
  private var listenerID: UUID?
  private var listenError: String?
  private var peers: [UUID: Peer] = [:]
  private var approvedPeers: [UUID: OSAllocatedUnfairLock<Bool>] = [:]
  private static let approvalTimeoutNanoseconds: UInt64 = 30_000_000_000
  private var approvalDeadlines: [UUID: UInt64] = [:]
  private var approvalExpiry: Task<Void, Never>?
  private var scheduledApprovalDeadline: UInt64?
  private var approvals = MCPApprovalQueue<MCPApprovalPrompt>()
  private var approvalWaiters: [UUID: [CheckedContinuation<Code, Never>]] = [:]
  private var approvalIDsByPeer: [UUID: UUID] = [:]
  private var activity: [MCPActivityEntry] = []
  private var lastActingSessionID: UUID?
  private var lastActingAt: Date?
  private var observers: [UUID: AsyncStream<MCPAgentSnapshot>.Continuation] = [:]
  private var registryObserver: Task<Void, Never>?
  private var proposalExpiry: Task<Void, Never>?
  private var observedRegistry: (sessions: [MCPLiveSessionRecord], grants: [MCPSessionGrant]) = ([], [])

  public init(
    socketPath: String = MCPAgentService.defaultSocketPath,
    registry: MCPLiveSessionRegistry? = nil, permissions: GlobalPermissions = .init(),
    clock: any MCPMonotonicClock = SystemMCPMonotonicClock(),
    authenticator: any MCPPeerAuthenticator = DarwinMCPPeerAuthenticator()
  ) {
    self.socketPath = socketPath
    self.clock = clock
    sshProposals = MCPSSHProposalService(clock: clock)
    rdpObservation = MCPRDPObservationService(clock: clock)
    rdpInput = MCPRDPInputLeaseService(clock: clock)
    rdpSnapshotPermissionFence = OSAllocatedUnfairLock(initialState: permissions.allowRDPSnapshot)
    rdpPermissionFence = OSAllocatedUnfairLock(initialState:
      permissions.isEnabled && !permissions.isEmergencyStopped && permissions.allowRDPSnapshot && permissions.allowRDPInput)
    self.authenticator = authenticator
    self.registry = registry ?? MCPLiveSessionRegistry(clock: clock)
    self.permissions = permissions
  }

  deinit {
    approvalExpiry?.cancel()
    approvalDeadlines.removeAll()
    scheduledApprovalDeadline = nil
    socketEvents?.cancel()
    registryObserver?.cancel()
    proposalExpiry?.cancel()
    leaseExpiry?.cancel()
    rdpInput.revokeLease()
    for observer in observers.values { observer.finish() }
  }

  public func start() {
    guard permissions.isEnabled, server == nil else { return }
    updateRDPPermission(permissions.allowRDPSnapshot && !permissions.isEmergencyStopped)
    let id = UUID()
    let (events, sink) = AsyncStream<SocketEvent>.makeStream(bufferingPolicy: .bufferingOldest(32))
    let emit: @Sendable (SocketEvent) -> Void = { event in
      if case .dropped = sink.yield(event) { sink.finish() }
    }
    let clock = clock
    let server = MCPSocketServer(
      socketPath: socketPath, clock: clock, authenticator: authenticator,
      onConnect: { emit(.connect($0, $1)) },
      onLine: { emit(.line($0, $1, clock.nowNanoseconds())) },
      onClose: { emit(.close($0)) }
    )
    do {
      if socketPath == Self.defaultSocketPath {
        let appSupport = URL(fileURLWithPath: socketPath).deletingLastPathComponent().deletingLastPathComponent()
        try FileManager.default.createDirectory(at: appSupport, withIntermediateDirectories: true)
      }
      try server.start()
      self.server = server
      listenerID = id
      listenError = nil
      socketEvents = Task { [weak self] in
        for await event in events {
          await self?.receive(event, listenerID: id)
        }
        await self?.socketEventsEnded(listenerID: id)
      }
    } catch {
      sink.finish()
      listenError = (error as? MCPSocketServer.SocketError)?.errorDescription ?? "Unable to start the MCP listener."
    }
    publish()
  }

  public func setEnabled(_ enabled: Bool) async {
    permissions.isEnabled = enabled
    if enabled {
      start()
      publish()
    } else {
      await disable()
    }
  }

  public func updatePermissions(_ updated: GlobalPermissions) async {
    let wasStopped = permissions.isEmergencyStopped
    if !updated.isEnabled || !updated.allowSSHPropose || updated.isEmergencyStopped {
      sshProposals.invalidate()
    }
    permissions = updated
    if !updated.isEnabled {
      await disable()
    } else if updated.isEmergencyStopped && !wasStopped {
      start()
      await stopAgents()
    } else {
      updateRDPPermission(updated.allowRDPSnapshot && !updated.isEmergencyStopped)
      if !updated.allowRDPSnapshot || !updated.allowRDPInput {
        await setRDPInputEnabled(false)
      }
      start()
      publish()
    }
  }

  public func stopAgents() async {
    let wasListening = server != nil
    stopListening(reason: .stopped)
    await revokeAllGrants()
    if wasListening { start() }
    publish()
  }

  public func resumeAfterEmergencyStop() {
    permissions.isEmergencyStopped = false
    updateRDPPermission(permissions.allowRDPSnapshot)
    start()
    publish()
  }

  public func shutdown() async { await setEnabled(false) }

  public func disconnectPeer(_ peerID: UUID) async {
    server?.disconnect(peerID)
    await removePeer(peerID, reason: .accessDenied)
  }

  public func resolveApproval(id: UUID, allow: Bool) {
    expireDueApprovals()
    guard let entry = approvals.resolve(id) else { return }
    approvalIDsByPeer[entry.peerID] = nil
    let refusal = refusalCode(for: entry.request.requestedTool)
    let code: Code
    if let refusal {
      code = refusal
    } else if peers[entry.peerID] == nil {
      code = .accessDenied
    } else if allow {
      approvedPeers[entry.peerID] = OSAllocatedUnfairLock(initialState: true)
      code = .none
    } else {
      code = .consentDeclined
    }
    finishApproval(id, code: code)
    publish()
  }

  public func clearActivity() {
    activity.removeAll()
    publish()
  }

  @discardableResult
  public func grantSession(
    peerID: UUID, sessionID: UUID, expectedEpoch: UUID, capabilities: Set<MCPCapability>, durationSeconds: Int,
    allowProductionOverride: Bool = false
  ) async throws -> MCPSessionGrant {
    guard permissions.isEnabled, !permissions.isEmergencyStopped, approvedPeers[peerID] != nil,
          !capabilities.contains(.rdpSnapshot) || permissions.allowRDPSnapshot,
          !capabilities.contains(.rdpInput) || (permissions.allowRDPSnapshot && permissions.allowRDPInput) else {
      throw MCPLiveSessionRegistry.SharingError.peerNotApproved
    }
    if capabilities.contains(.sshPropose) {
      guard permissions.allowSSHPropose,
            let session = await registry.allSessions().first(where: { $0.id == sessionID }),
            session.protocolKind == .ssh, !session.isViewOnly,
            permissions.isEnabled, permissions.allowSSHPropose, !permissions.isEmergencyStopped,
            approvedPeers[peerID] != nil else { throw MCPLiveSessionRegistry.SharingError.peerNotApproved }
    }
    let (grant, previousID) = try await replaceSessionGrant(registry: registry, proposals: sshProposals,
      peerID: peerID, sessionID: sessionID, expectedEpoch: expectedEpoch, capabilities: capabilities,
      durationSeconds: durationSeconds,
      allowProductionOverride: allowProductionOverride
    )
    if let previousID {
      rdpObservation.invalidate(grantID: previousID)
      rdpInput.revokeLease(grantID: previousID)
      scheduleLeaseExpiry()
      publish()
    }
    guard permissions.isEnabled, !permissions.isEmergencyStopped, approvedPeers[peerID] != nil,
          !capabilities.contains(.rdpSnapshot) || permissions.allowRDPSnapshot,
          !capabilities.contains(.rdpInput) || (permissions.allowRDPSnapshot && permissions.allowRDPInput) else {
      await revokeGrant(grantID: grant.id)
      throw MCPLiveSessionRegistry.SharingError.peerNotApproved
    }
    return grant
  }

  private func replaceSessionGrant(
    registry: isolated MCPLiveSessionRegistry, proposals: MCPSSHProposalService,
    peerID: UUID, sessionID: UUID, expectedEpoch: UUID, capabilities: Set<MCPCapability>,
    durationSeconds: Int, allowProductionOverride: Bool
  ) throws -> (MCPSessionGrant, UUID?) {
    let previousID = registry.sharedSession(peerID: peerID, sessionID: sessionID)?.shareGrantID
    let grant = try proposals.replacingGrant(previousID, sessionID: sessionID) {
      try registry.grantSession(
        peerID: peerID, sessionID: sessionID, expectedEpoch: expectedEpoch, capabilities: capabilities,
        durationSeconds: durationSeconds, allowProductionOverride: allowProductionOverride
      )
    }
    return (grant, previousID)
  }

  public func setSSHProposalsEnabled(_ enabled: Bool) {
    if !enabled { sshProposals.invalidate() }
    permissions.allowSSHPropose = enabled
    publish()
  }

  public func setRDPSnapshotsEnabled(_ enabled: Bool) async {
    permissions.allowRDPSnapshot = enabled
    updateRDPPermission(enabled && !permissions.isEmergencyStopped)
    if !enabled { await setRDPInputEnabled(false) }
    publish()
  }

  public func setRDPInputEnabled(_ enabled: Bool) async {
    permissions.allowRDPInput = enabled
    updateRDPInputPermission(permissions.isEnabled && !permissions.isEmergencyStopped && permissions.allowRDPSnapshot && enabled)
    if !enabled {
      let revocation = beginRDPRevocation()
      defer { rdpRevocations[revocation] = nil }
      for grant in await registry.stripRDPInput() {
        rdpObservation.invalidate(grantID: grant.id)
      }
      await updateObservedRegistry()
    } else {
      publish()
    }
  }

  public func updateSessionViewOnly(sessionID: UUID, isViewOnly: Bool) async {
    let revocation = isViewOnly ? beginRDPRevocation(sessionID: sessionID) : nil
    defer { if let revocation { rdpRevocations[revocation] = nil } }
    let affected = await registry.updateViewOnly(sessionID: sessionID, isViewOnly: isViewOnly)
    for grant in affected {
      rdpObservation.invalidate(grantID: grant.id)
    }
    await updateObservedRegistry()
  }

  private func updateRDPInputPermission(_ enabled: Bool) {
    if enabled {
      // Suspended dispatches retain the invalidated fence after a permission toggle.
      if !rdpPermissionFence.withLock({ $0 }) {
        rdpPermissionFence = OSAllocatedUnfairLock(initialState: true)
      }
    } else {
      rdpPermissionFence.withLock { $0 = false }
    }
  }

  private func updateRDPPermission(_ enabled: Bool) {
    updateRDPInputPermission(enabled && permissions.isEnabled && permissions.allowRDPInput)
    if enabled {
      if !rdpSnapshotPermissionFence.withLock({ $0 }) {
        rdpSnapshotPermissionFence = OSAllocatedUnfairLock(initialState: true)
      }
    } else {
      rdpInput.revokeLease()
      scheduleLeaseExpiry()
      rdpSnapshotPermissionFence.withLock { $0 = false }
      rdpObservation.invalidate()
    }
  }

  public func revokeGrant(grantID: UUID) async {
    let revocation = beginRDPRevocation(grantID: grantID)
    defer { rdpRevocations[revocation] = nil }
    rdpObservation.invalidate(grantID: grantID)
    sshProposals.invalidate(grantID: grantID)
    await revokeRegistryGrants(registry: registry, proposals: sshProposals, grantID: grantID) {
      $0.revokeGrant(grantID: grantID)
    }
    publish()
  }

  public func revokeGrants(peerID: UUID) async {
    let revocation = beginRDPRevocation(peerID: peerID)
    defer { rdpRevocations[revocation] = nil }
    rdpObservation.invalidate(peerID: peerID)
    sshProposals.invalidate(peerID: peerID)
    await revokeRegistryGrants(registry: registry, proposals: sshProposals, peerID: peerID) {
      $0.revokeGrants(peerID: peerID)
    }
    publish()
  }

  public func revokeGrants(sessionID: UUID) async {
    let revocation = beginRDPRevocation(sessionID: sessionID)
    defer { rdpRevocations[revocation] = nil }
    rdpObservation.invalidate(sessionID: sessionID)
    sshProposals.invalidate(sessionID: sessionID)
    await revokeRegistryGrants(registry: registry, proposals: sshProposals, sessionID: sessionID) {
      $0.revokeGrants(sessionID: sessionID)
    }
    publish()
  }

  public func revokeAllGrants() async {
    let revocation = beginRDPRevocation()
    defer { rdpRevocations[revocation] = nil }
    rdpObservation.invalidate()
    sshProposals.invalidate()
    await revokeRegistryGrants(registry: registry, proposals: sshProposals) {
      $0.revokeAllGrants()
    }
    publish()
  }

  private func revokeRegistryGrants(
    registry: isolated MCPLiveSessionRegistry, proposals: MCPSSHProposalService,
    peerID: UUID? = nil, sessionID: UUID? = nil, grantID: UUID? = nil,
    revoke: @Sendable (isolated MCPLiveSessionRegistry) -> Void
  ) {
    proposals.invalidate(peerID: peerID, sessionID: sessionID, grantID: grantID)
    revoke(registry)
  }

  public func approveSSHProposal(
    _ proposal: MCPSSHProposal,
    send: @Sendable (String, MCPSSHProposalAuthorization) async -> MCPSSHProposalSendResult
  ) async -> MCPSSHProposalSendResult {
    guard refusalCode(for: "ssh_propose_command") == nil, approvedPeers[proposal.peerID] != nil else {
      return .cancelled
    }
    let fence = await sshProposals.beginSend(proposal, registry: registry)
    publish()
    guard let fence else { return .cancelled }
    guard refusalCode(for: "ssh_propose_command") == nil, approvedPeers[proposal.peerID] != nil else {
      sshProposals.finishSend(proposal, result: .cancelled)
      publish()
      return .cancelled
    }
    let result = await send(proposal.command + "\n", fence)
    sshProposals.finishSend(proposal, result: result)
    publish()
    return result
  }

  public func rejectSSHProposal(_ proposal: MCPSSHProposal) {
    sshProposals.reject(proposal)
    publish()
  }

  public func snapshot() async -> MCPAgentSnapshot {
    expireDueApprovals()
    let candidates = rdpLeaseCandidates
    let current = await sshProposals.refresh(registry: registry)
    reconcileRDPLeases(current, candidates: candidates)
    expireDueApprovals()
    return makeSnapshot(current)
  }

  public var onSnapshotChange: AsyncStream<MCPAgentSnapshot> {
    let id = UUID()
    let (stream, continuation) = AsyncStream<MCPAgentSnapshot>.makeStream(bufferingPolicy: .bufferingNewest(1))
    observers[id] = continuation
    continuation.onTermination = { [weak self] _ in
      Task { await self?.removeObserver(id) }
    }
    continuation.yield(makeSnapshot(observedRegistry))
    observeRegistry()
    return stream
  }

  private func observeRegistry() {
    #if DEBUG
    guard observesRegistryForTesting else { return }
    #endif
    if registryObserver == nil {
      registryObserver = Task { [weak self, registry] in
        for await _ in await registry.changes() {
          await self?.updateObservedRegistry()
        }
      }
    }
  }

  public func toolDefinitions() -> [MCPToolDefinition] { Self.builtInTools }

  public func serverInstructions() -> String {
    "Read explicitly shared session metadata and RDP screenshots, and propose SSH commands for human review. For supervised RDP control, call rdp_lease_acquire after local approval, capture rdp_screenshot, send input using the lease and fresh observation, then call rdp_lease_release."
  }

  public func callTool(_ name: String, arguments: MCPJSONValue, client: MCPClientIdentity) async -> MCPToolResult {
    await callTool(name, arguments: arguments, client: client, deferMetadata: false)
  }

  func callTool(
    _ name: String, arguments: MCPJSONValue, client: MCPClientIdentity, deferMetadata: Bool
  ) async -> MCPToolResult {
    if let tool = MCPRDPInputRequest.Tool(rawValue: name) {
      let frame = deferMetadata ? Self.currentFrame : nil
      return await callRDPControl(tool, arguments: arguments, client: client, frame: frame)
    }
    let started = clock.nowNanoseconds()
    let peerID = client.peerID
    let knownTool = toolDefinitions().contains { $0.name == name }
    var authorizedTarget: UUID?

    func complete(_ code: Code, result: MCPToolResult? = nil) -> MCPToolResult {
      let response = result ?? .error(code.rawValue)
      let outcome: MCPActivityOutcome
      switch code {
      case .none: outcome = .allowed
      case .invalidRequest, .toolError: outcome = .error
      default: outcome = .denied
      }
      if knownTool {
        let now = clock.nowNanoseconds()
        record(peerID: peerID, tool: name, sessionID: authorizedTarget, outcome: outcome, code: code,
               durationMs: Int((now >= started ? now - started : 0) / 1_000_000),
               byteCount: name == "rdp_screenshot" ? 0 : response.jsonValue.compactText.utf8.count)
        publish()
      }
      return response
    }

    if let code = refusalCode(for: name) { return complete(code) }
    guard peers[peerID] != nil, client.isInitialized else { return complete(.accessDenied) }
    guard knownTool, let members = arguments.objectValue else { return complete(.invalidRequest) }

    var requestedSessionID: UUID?
    var epoch: UUID?
    if name == "access_status" || name == "sessions_list" {
      guard members.isEmpty else { return complete(.invalidRequest) }
    } else {
      guard name != "sessions_status" || members.count == 2,
            let sessionID = arguments["sessionId"]?.stringValue.flatMap(UUID.init(uuidString:)),
            let requestedEpoch = arguments["epoch"]?.stringValue.flatMap(UUID.init(uuidString:))
      else { return complete(.invalidRequest) }
      requestedSessionID = sessionID
      epoch = requestedEpoch
    }

    if name != "access_status", approvedPeers[peerID] == nil {
      let consent = await requestApproval(peerID: peerID, tool: name)
      if let code = refusalCode(for: name) { return complete(code) }
      guard consent == .none else { return complete(consent) }
    }

    switch name {
    case "access_status", "sessions_list":
      let shares = approvedPeers[peerID] != nil && !permissions.isEmergencyStopped
        ? await registry.sharedSessions(for: peerID) : []
      if let code = refusalCode(for: name) { return complete(code) }
      guard peers[peerID] != nil else { return complete(.accessDenied) }
      let visible = approvedPeers[peerID] != nil && !permissions.isEmergencyStopped
        ? shares.filter { $0.sharedCapabilities.contains(.sessionMetadata) } : []
      if deferMetadata {
        let frameID = Self.currentFrame?.id ?? Self.legacyFrameID
        peers[peerID]?.metadataReplies[frameID] = .init(tool: name, started: started, sessions: visible)
        return .text("")
      }
      return complete(.none, result: Self.metadataResult(
        tool: name, peerID: peerID, sessions: visible, permissions: permissions
      ))
    default:
      guard let target = requestedSessionID, let epoch, let required = MCPToolGate.requiredCapabilities(for: name) else {
        return complete(.invalidRequest)
      }
      let session = await registry.authorizedSession(peerID: peerID, sessionID: target, epoch: epoch, requiredCapabilities: required)
      if let code = refusalCode(for: name) { return complete(code) }
      guard approvedPeers[peerID] != nil else { return complete(.accessDenied) }
      guard let session else {
        let current = await registry.sharedSession(peerID: peerID, sessionID: target)
        if let code = refusalCode(for: name) { return complete(code) }
        guard approvedPeers[peerID] != nil, let current, required.isSubset(of: current.sharedCapabilities),
              current.epoch != epoch else { return complete(.accessDenied) }
        return complete(.staleEpoch)
      }
      if name == "sessions_status" {
        if deferMetadata {
          let frameID = Self.currentFrame?.id ?? Self.legacyFrameID
          peers[peerID]?.metadataReplies[frameID] = .init(tool: name, started: started, sessions: [session])
          return .text("")
        }
        authorizedTarget = session.id
        return complete(.none, result: .text(Self.sessionJSON(session).compactText))
      }
      let category = MCPToolGate.category(for: name)
      if category == .rdpSnapshot {
        guard session.protocolKind == .rdp,
              let (provider, grantFence, clock) = await registry.rdpObservation(for: session),
              let grantID = session.shareGrantID,
              let deadline = session.shareExpiresAtNanoseconds else { return complete(.accessDenied) }
        if let code = refusalCode(for: name) { return complete(code) }
        guard approvedPeers[peerID] != nil else { return complete(.accessDenied) }
        do {
          let options = try MCPRDPObservationService.Options(arguments: arguments)
          guard let snapshot = provider.session.latestFrameSnapshot() else {
            return complete(.toolError, result: .error(MCPRDPObservationService.CaptureError.unavailable.rawValue))
          }
          let permissionFence = rdpSnapshotPermissionFence
          let expectedGeometry = snapshot.geometryGeneration
          let registryClock = clock
          let observationClock = self.clock
          #if DEBUG
          let writeHook = screenshotWriteHook
          #endif
          func makeFence(
            observationFence: OSAllocatedUnfairLock<Bool>? = nil,
            observationDeadline: UInt64? = nil
          ) -> MCPSocketServer.FirstWriteFence {
            { write in
              func performWrite() -> Int {
                #if DEBUG
                if let observationFence { writeHook?(observationFence) }
                #endif
                return write()
              }
              return grantFence.withLockUnchecked { granted in
                guard granted else { return nil }
                return provider.epochIsLive.withLockUnchecked { live in
                  guard live else { return nil }
                  return permissionFence.withLockUnchecked { enabled in
                    guard enabled else { return nil }
                    return provider.session.withConnectedFrame(matchingGeometryGeneration: expectedGeometry) {
                      guard let observationFence, let observationDeadline else {
                        return registryClock.nowNanoseconds() < deadline ? write() : nil
                      }
                      return observationFence.withLockUnchecked { liveObservation in
                        guard liveObservation,
                              registryClock.nowNanoseconds() < deadline,
                              observationClock.nowNanoseconds() <= observationDeadline else { return nil }
                        return performWrite()
                      }
                    }
                  }
                }
              }
            }
          }
          let fence = makeFence()
          guard fence({ 0 }) == 0 else { return complete(.accessDenied) }
          try rdpObservation.reserve(sessionID: session.id)
          defer { rdpObservation.finishCapture(sessionID: session.id) }
          let capturedAt = Date()
          let capturedAtMonotonic = self.clock.nowNanoseconds()
          #if DEBUG
          let encodingHook = screenshotEncodingHook
          #endif
          let encoded = try await Task.detached(priority: .userInitiated) {
            #if DEBUG
            await encodingHook?()
            #endif
            return try MCPRDPObservationService.encode(snapshot.frame, options: options)
          }.value
          let activeGrant = await registry.activeGrant(peerID: peerID, sessionID: target, epoch: epoch)
          guard activeGrant?.id == grantID, activeGrant?.capabilities.contains(.rdpSnapshot) == true else {
            return complete(.accessDenied)
          }
          if let code = refusalCode(for: name) { return complete(code) }
          guard approvedPeers[peerID] != nil else { return complete(.accessDenied) }
          let observation = MCPRDPObservationRecord(
            observationID: UUID(), peerID: peerID, grantID: grantID, sessionID: target, epoch: epoch,
            geometryGeneration: snapshot.geometryGeneration, contentGeneration: snapshot.contentGeneration,
            width: encoded.width, height: encoded.height, remoteWidth: encoded.remoteWidth,
            remoteHeight: encoded.remoteHeight, mimeType: encoded.mimeType, capturedAt: capturedAt,
            capturedAtMonotonic: capturedAtMonotonic
          )
          var result = encoded.result
          result.content.append(["type": "text", "text": .string(observation.metadata.compactText)])
          var storedFence: OSAllocatedUnfairLock<Bool>?
          let storeOutcome = fence {
            storedFence = rdpObservation.store(observation)
            return storedFence != nil ? 0 : 1
          }
          guard let storeOutcome else { return complete(.accessDenied) }
          guard storeOutcome == 0, let observationFence = storedFence else {
            return complete(.toolError, result: .error(MCPRDPObservationService.CaptureError.staleObservation.rawValue))
          }
          observeRegistry()
          if deferMetadata {
            let sessionID = session.id
            let deliveryFence = makeFence(
              observationFence: observationFence,
              observationDeadline: capturedAtMonotonic &+ 2_000_000_000
            )
            let frameID = Self.currentFrame?.id ?? Self.legacyFrameID
            peers[peerID]?.screenshotReplies[frameID] = ScreenshotReply(fence: deliveryFence) { [weak self] outcome in
              Task { await self?.recordScreenshotDeliveryOutcome(outcome, peerID: peerID, sessionID: sessionID,
                                                                 started: started) }
            }
            return result
          }
          authorizedTarget = session.id
          return complete(.none, result: result)
        } catch let error as MCPRDPObservationService.CaptureError {
          return complete(error == .invalidRequest ? .invalidRequest : .toolError, result: .error(error.rawValue))
        } catch {
          return complete(.toolError)
        }
      }
      if category == .sshPropose {
        guard session.protocolKind == .ssh, !session.isViewOnly else { return complete(.accessDenied) }
        guard members.count == 3 else { return complete(.invalidRequest) }
        authorizedTarget = session.id
        if name == "ssh_propose_command" {
          guard let command = arguments["command"]?.stringValue,
                MCPSSHProposalService.validate(command, sessionID: target) else { return complete(.invalidRequest) }
          guard let id = sshProposals.create(command: command, peerID: peerID, session: session) else {
            return complete(.toolError)
          }
          observeRegistry()
          scheduleProposalExpiry()
          return complete(.none, result: Self.proposalResult(id: id, status: .pending))
        }
        guard let id = arguments["proposalId"]?.stringValue.flatMap(UUID.init(uuidString:)) else {
          return complete(.invalidRequest)
        }
        guard let status = sshProposals.status(id: id, peerID: peerID, session: session, cancel: name == "ssh_proposal_cancel")
        else { return complete(.accessDenied) }
        return complete(.none, result: Self.proposalResult(id: id, status: status))
      }
      return complete(.accessDenied)
    }
  }

  private func scheduleProposalExpiry() {
    guard proposalExpiry == nil, let delay = sshProposals.nextExpiryDelay() else { return }
    proposalExpiry = Task { [weak self] in
      do { try await Task.sleep(for: .nanoseconds(Int64(delay))) }
      catch { return }
      await self?.proposalExpiryReached()
    }
  }

  private func proposalExpiryReached() {
    proposalExpiry = nil
    scheduleProposalExpiry()
    publish()
  }

  private static func proposalResult(id: UUID, status: MCPSSHProposalService.Status) -> MCPToolResult {
    let json: MCPJSONValue = ["proposalId": .string(id.uuidString), "status": .string(status.rawValue)]
    return .text(json.compactText)
  }

  private static func proposalTool(
    _ name: String, _ description: String, key: String, property: MCPJSONValue, readOnly: Bool = false
  ) -> MCPToolDefinition {
    .init(name: name, description: description, inputSchema: [
      "type": "object", "properties": [
        "sessionId": ["type": "string", "format": "uuid"], "epoch": ["type": "string", "format": "uuid"],
        key: property,
      ], "required": ["sessionId", "epoch", .string(key)], "additionalProperties": false,
    ], annotations: .init(readOnlyHint: readOnly, destructiveHint: false, openWorldHint: false))
  }

  private static let builtInTools: [MCPToolDefinition] = [
    .init(name: "access_status", description: "Get this attachment's access status.", inputSchema: emptySchema, annotations: readOnly),
    .init(name: "sessions_list", description: "List shared live sessions.", inputSchema: emptySchema, annotations: readOnly),
    .init(name: "sessions_status", description: "Get a shared live session's status.", inputSchema: [
      "type": "object", "properties": [
        "sessionId": ["type": "string", "format": "uuid"], "epoch": ["type": "string", "format": "uuid"],
      ], "required": ["sessionId", "epoch"], "additionalProperties": false,
    ], annotations: readOnly),
    proposalTool("ssh_propose_command", "Propose one SSH command for a person to review. Proposals expire after 60 seconds.",
                 key: "command", property: ["type": "string", "maxLength": 8192]),
    proposalTool("ssh_proposal_status", "Read the status of your SSH proposal.",
                 key: "proposalId", property: ["type": "string", "format": "uuid"], readOnly: true),
    proposalTool("ssh_proposal_cancel", "Cancel your pending SSH proposal.",
                 key: "proposalId", property: ["type": "string", "format": "uuid"]),
    .init(name: "rdp_screenshot", description: "Capture a screenshot of an explicitly shared RDP session.",
          inputSchema: [
            "type": "object", "properties": [
              "sessionId": ["type": "string", "format": "uuid"], "epoch": ["type": "string", "format": "uuid"],
              "max_width": ["type": "integer"], "format": ["type": "string", "enum": ["png", "jpeg"]],
            ], "required": ["sessionId", "epoch"], "additionalProperties": false,
          ], annotations: readOnly),
  ] + MCPRDPInputRequest.Tool.allCases.map(\.definition)

  private static let emptySchema: MCPJSONValue = ["type": "object", "properties": [:], "additionalProperties": false]
  private static let readOnly = MCPToolAnnotations(readOnlyHint: true, destructiveHint: false, openWorldHint: false)

  private static func permissionsJSON(_ permissions: GlobalPermissions) -> MCPJSONValue {
    [
      "isEnabled": .bool(permissions.isEnabled), "isEmergencyStopped": .bool(permissions.isEmergencyStopped),
      "allowSSHPropose": .bool(permissions.allowSSHPropose), "allowRDPSnapshot": .bool(permissions.allowRDPSnapshot),
      "allowRDPInput": .bool(permissions.allowRDPInput),
    ]
  }

  private static func metadataResult(
    tool: String, peerID: UUID, sessions: [MCPLiveSessionRecord],
    permissions: GlobalPermissions
  ) -> MCPToolResult {
    let body: MCPJSONValue
    switch tool {
    case "sessions_status":
      guard let session = sessions.first else { return .error(Code.accessDenied.rawValue) }
      body = sessionJSON(session)
    case "access_status":
      body = [
        "enabled": .bool(permissions.isEnabled), "emergencyStopped": .bool(permissions.isEmergencyStopped),
        "peerId": .string(peerID.uuidString), "permissions": permissionsJSON(permissions),
        "sharedSessions": .array(sessions.map { sessionJSON($0, includeLabel: false) }),
      ]
    default:
      body = ["items": .array(sessions.map { sessionJSON($0) })]
    }
    return .text(body.compactText)
  }

  private static func sessionJSON(_ session: MCPLiveSessionRecord, includeLabel: Bool = true) -> MCPJSONValue {
    var result: MCPJSONValue = [
      "sessionId": .string(session.sessionID.uuidString), "epoch": .string(session.epoch.uuidString),
      "protocol": .string(session.protocolKind.rawValue),
      "grantId": session.shareGrantID.map { .string($0.uuidString) } ?? .null,
      "capabilities": .array(session.sharedCapabilities.map(\.rawValue).sorted().map(MCPJSONValue.string)),
      "expiresAt": session.shareExpiresAtDate.map { .string($0.ISO8601Format()) } ?? .null,
    ]
    if includeLabel {
      result = result.setting("state", to: .string(session.state.rawValue)).setting("label", to: .string(session.sharingAlias))
    }
    return result
  }

  private func refusalCode(for tool: String) -> Code? {
    guard MCPToolGate.refusal(tool: tool, permissions: permissions) != nil else { return nil }
    if !permissions.isEnabled { return .disabled }
    if permissions.isEmergencyStopped { return .stopped }
    return MCPToolGate.category(for: tool) == .forbidden ? .invalidRequest : .accessDenied
  }

  private func requestApproval(peerID: UUID, tool: String) async -> Code {
    expireDueApprovals()
    guard !Task.isCancelled, let peer = peers[peerID] else { return .accessDenied }
    return await withCheckedContinuation { waiter in
      let id: UUID
      if let existing = approvalIDsByPeer[peerID] {
        id = existing
      } else {
        id = approvals.enqueue(
          peerID: peerID, request: .init(peerID: peerID, executablePath: peer.executablePath, requestedTool: tool)
        )
        approvalIDsByPeer[peerID] = id
        let (sum, overflow) = clock.nowNanoseconds().addingReportingOverflow(Self.approvalTimeoutNanoseconds)
        approvalDeadlines[id] = overflow ? UInt64.max : sum
        scheduleApprovalExpiry()
      }
      approvalWaiters[id, default: []].append(waiter)
      publish()
    }
  }

  private func finishApproval(_ id: UUID, code: Code, reschedule: Bool = true) {
    approvalDeadlines[id] = nil
    if reschedule { scheduleApprovalExpiry() }
    for waiter in approvalWaiters.removeValue(forKey: id) ?? [] { waiter.resume(returning: code) }
  }

  private func expireDueApprovals(upTo cutoff: UInt64? = nil) {
    let threshold = max(clock.nowNanoseconds(), cutoff ?? 0)
    let expired = approvalDeadlines.filter { $0.value <= threshold }.keys
    guard !expired.isEmpty else { return }
    for id in expired {
      if let entry = approvals.cancel(id: id), approvalIDsByPeer[entry.peerID] == id {
        approvalIDsByPeer[entry.peerID] = nil
      }
      finishApproval(id, code: .accessDenied, reschedule: false)
    }
    scheduleApprovalExpiry()
    publish()
  }

  private func scheduleApprovalExpiry() {
    let nextDeadline = approvalDeadlines.values.min()
    guard nextDeadline != scheduledApprovalDeadline else { return }
    approvalExpiry?.cancel()
    approvalExpiry = nil
    scheduledApprovalDeadline = nextDeadline
    guard let deadline = nextDeadline else { return }
    let now = clock.nowNanoseconds()
    let delay = deadline > now ? deadline - now : 0
    approvalExpiry = Task { [weak self] in
      do { try await Task.sleep(nanoseconds: delay) }
      catch { return }
      guard !Task.isCancelled else { return }
      await self?.approvalExpiryReached(deadline: deadline)
    }
  }

  private func approvalExpiryReached(deadline: UInt64) {
    guard scheduledApprovalDeadline == deadline else { return }
    scheduledApprovalDeadline = nil
    approvalExpiry = nil
    expireDueApprovals(upTo: deadline)
  }

  #if DEBUG
  func rescheduleApprovalDeadlinesForTesting(in delayNanoseconds: UInt64) {
    let now = clock.nowNanoseconds()
    let (sum, overflow) = now.addingReportingOverflow(delayNanoseconds)
    let target = overflow ? UInt64.max : sum
    for id in approvalDeadlines.keys { approvalDeadlines[id] = target }
    scheduledApprovalDeadline = nil
    scheduleApprovalExpiry()
  }
  #endif

  private func disable() async {
    sshProposals.invalidate()
    stopListening(reason: .disabled)
    listenError = nil
    await revokeAllGrants()
    publish()
  }

  private func stopListening(reason: Code) {
    server?.stop(emergency: reason == .stopped)
    if reason == .stopped {
      sshProposals.invalidate()
      permissions.isEmergencyStopped = true
      for id in Array(peers.keys) {
        record(peerID: id, tool: "stop", sessionID: nil, outcome: .denied, code: .stopped)
      }
    }
    listenerID = nil
    socketEvents?.cancel()
    socketEvents = nil
    updateRDPPermission(false)
    disconnectAll(reason: reason)
    approvalExpiry?.cancel()
    approvalExpiry = nil
    approvalDeadlines.removeAll()
    scheduledApprovalDeadline = nil
    server = nil
  }

  private func disconnectAll(reason: Code) {
    for id in Array(peers.keys) { detachPeer(id, reason: reason, rescheduleApprovals: false) }
    approvedPeers.removeAll()
    approvalIDsByPeer.removeAll()
    for id in approvals.cancelAll() { finishApproval(id, code: reason, reschedule: false) }
    scheduleApprovalExpiry()
  }

  private func removePeer(_ id: UUID, reason: Code) async {
    detachPeer(id, reason: reason)
    await revokeGrants(peerID: id)
  }

  private func detachPeer(_ id: UUID, reason: Code, rescheduleApprovals: Bool = true) {
    guard let peer = peers.removeValue(forKey: id) else { return }
    for screenshot in peer.screenshotReplies.values {
      screenshot.onFirstWriteOutcome(reason == .stopped ? .stopped : .discarded)
    }
    rdpInput.revokeLease(peerID: id)
    scheduleLeaseExpiry()
    rdpObservation.invalidate(peerID: id)
    sshProposals.invalidate(peerID: id)
    approvedPeers.removeValue(forKey: id)?.withLock { $0 = false }
    approvalIDsByPeer[id] = nil
    for approval in approvals.cancel(peerID: id) {
      finishApproval(approval, code: reason, reschedule: false)
    }
    if rescheduleApprovals { scheduleApprovalExpiry() }
    for task in peer.inFlight.values { task.cancel() }
    for task in peer.cleanupInFlight.values { task.cancel() }
    record(peerID: id, tool: "disconnect", sessionID: nil, outcome: .allowed, code: .none)
    publish()
  }

  private func recordScreenshotDeliveryOutcome(
    _ delivery: MCPSocketServer.FirstWriteOutcome, peerID: UUID, sessionID: UUID, started: UInt64
  ) {
    let code: Code
    switch delivery {
    case .committed: code = .none
    case .denied, .discarded: code = .accessDenied
    case .stopped: code = .stopped
    }
    let now = clock.nowNanoseconds()
    record(peerID: peerID, tool: "rdp_screenshot", sessionID: sessionID,
           outcome: code == .none ? .allowed : .denied, code: code,
           durationMs: Int((now >= started ? now - started : 0) / 1_000_000))
    publish()
  }

  private func record(
    peerID: UUID, tool: String, sessionID: UUID?, outcome: MCPActivityOutcome, code: Code,
    durationMs: Int = 0, byteCount: Int = 0, errorCode: String? = nil
  ) {
    if code == .none, let sessionID, ["ssh_propose_command", "rdp_screenshot"].contains(tool) {
      lastActingSessionID = sessionID
      lastActingAt = Date()
    }
    activity.append(.init(
      id: UUID(), timestamp: Date(), peerIDShort: String(peerID.uuidString.prefix(8)),
      tool: tool, sessionIDShort: sessionID.map { String($0.uuidString.prefix(8)) } ?? "none",
      outcome: outcome, errorCode: errorCode ?? code.rawValue, durationMs: durationMs, byteCount: byteCount
    ))
    if activity.count > 50 { activity.removeFirst() }
  }

  private func makeSnapshot(_ registry: (sessions: [MCPLiveSessionRecord], grants: [MCPSessionGrant])) -> MCPAgentSnapshot {
    let summaries = peers.map { id, peer in
      MCPConnectedPeerSummary(peerID: id, executablePath: peer.executablePath,
                              isApproved: approvedPeers[id] != nil, connectedAt: peer.connectedAt)
    }.sorted { $0.connectedAt < $1.connectedAt }
    let grants = registry.grants.filter { approvedPeers[$0.peerID] != nil }
    let proposals = refusalCode(for: "ssh_propose_command") == nil
      ? sshProposals.pending(sessions: registry.sessions, grants: grants) : []
    return MCPAgentSnapshot(
      isEnabled: permissions.isEnabled, isListening: server != nil, listenError: listenError,
      permissions: permissions, connectedPeers: summaries, pendingApproval: approvals.pending,
      activity: activity, sessions: registry.sessions,
      grants: grants, pendingSSHProposals: proposals,
      lastActingSessionID: lastActingSessionID, lastActingAt: lastActingAt,
      activeRDPLeases: rdpInput.activeSummaries
    )
  }

  private func updateObservedRegistry() async {
    let observedGrantIDs = rdpObservation.grantIDs
    let candidates = rdpLeaseCandidates
    observedRegistry = await sshProposals.refresh(registry: registry)
    reconcileRDPLeases(observedRegistry, candidates: candidates)
    let activeGrantIDs = Set(observedRegistry.grants.map(\.id))
    for id in observedGrantIDs.subtracting(activeGrantIDs) {
      rdpObservation.invalidate(grantID: id)
    }
    publish()
  }

  private func publish() {
    guard !observers.isEmpty else { return }
    let snapshot = makeSnapshot(observedRegistry)
    for observer in observers.values { observer.yield(snapshot) }
  }

  private func removeObserver(_ id: UUID) {
    observers[id] = nil
  }

  func attachPeer(_ id: UUID, executablePath: String) {
    guard permissions.isEnabled, peers[id] == nil else { return }
    peers[id] = Peer(executablePath: executablePath, session: .init(
      peerID: id, executablePath: executablePath, host: ToolHost(service: self)
    ))
    publish()
  }

  private func receive(_ event: SocketEvent, listenerID: UUID) async {
    guard self.listenerID == listenerID else { return }
    switch event {
    case let .connect(id, peer): attachPeer(id, executablePath: peer.executablePath)
    case let .close(id): await removePeer(id, reason: .accessDenied)
    case let .line(id, frame, receivedAt):
      guard let peer = peers[id] else { return }
      let queued = QueuedFrame(data: frame, receivedAt: receivedAt)
      if peer.isInitialized {
        if initializedCallsAtCapacity(peer) {
          await handleInitializedOverflow(peerID: id, frame: queued)
          return
        }
      } else if peer.frames.count + peer.inFlight.count >= Self.maxOutstandingCallsPerPeer {
        await disconnectPeer(id)
        return
      }
      peers[id]?.frames.append(queued)
      await processNextFrame(id)
    }
  }

  private func socketEventsEnded(listenerID: UUID) async {
    guard self.listenerID == listenerID else { return }
    stopListening(reason: .accessDenied)
    listenError = "The MCP listener exceeded its pending event limit."
    await revokeAllGrants()
    publish()
  }

  private var totalInitializedInFlight: Int {
    peers.values.reduce(0) { $0 + ($1.isInitialized ? $1.inFlight.count : 0) }
  }

  private func initializedCallsAtCapacity(_ peer: Peer) -> Bool {
    peer.inFlight.count >= Self.maxOutstandingCallsPerPeer
      || totalInitializedInFlight >= Self.maxOutstandingCallsGlobal
  }

  private static func inspectOverflowFrame(_ frame: Data) -> (isLeaseRelease: Bool, busyReply: MCPJSONValue?) {
    guard let request = try? MCPJSONValue.parse(frame).value, request["jsonrpc"] == "2.0",
          let method = request["method"]?.stringValue, let id = request["id"],
          id == .null || id.stringValue != nil || id.doubleValue != nil else { return (false, nil) }

    guard method == "tools/call" else {
      return (false, ["jsonrpc": "2.0", "id": id, "error": ["code": .number("-32000"), "message": "BUSY"]])
    }
    let tool = request["params"]?["name"]?.stringValue.flatMap(MCPRDPInputRequest.Tool.init(rawValue:))
    let result = tool == nil ? MCPToolResult.error("BUSY") : MCPRDPInputFailure(code: .busy, actionID: nil).result
    return (tool == .release, ["jsonrpc": "2.0", "id": id, "result": result.jsonValue])
  }

  private func handleInitializedOverflow(peerID id: UUID, frame: QueuedFrame) async {
    guard let peer = peers[id] else { return }
    let inspected = Self.inspectOverflowFrame(frame.data)
    if inspected.isLeaseRelease, peer.cleanupInFlight.isEmpty {
      launchFrame(frame, peerID: id, session: peer.session, usesCleanupSlot: true)
      return
    }
    if let reply = inspected.busyReply {
      _ = server?.send(Data(reply.compactText.utf8), to: id, overflowPolicy: .dropWithoutDisconnect)
    }
  }

  private func processNextFrame(_ id: UUID) async {
    while let peer = peers[id], !peer.frames.isEmpty {
      guard peer.isInitialized || peer.inFlight.isEmpty else { return }
      guard let frame = peers[id]?.frames.removeFirst() else { return }
      if peer.isInitialized, initializedCallsAtCapacity(peer) {
        await handleInitializedOverflow(peerID: id, frame: frame)
      } else {
        launchFrame(frame, peerID: id, session: peer.session)
      }
    }
  }

  private static func isLeaseReleaseAttempt(_ frame: Data) -> Bool {
    guard let request = try? MCPJSONValue.parse(frame).value else { return false }
    return request["method"]?.stringValue == "tools/call"
      && request["params"]?["name"]?.stringValue == MCPRDPInputRequest.Tool.release.rawValue
  }

  private func launchFrame(_ frame: QueuedFrame, peerID id: UUID, session: MCPSession, usesCleanupSlot: Bool = false) {
    let frameID = UUID()
    let context = FrameContext(id: frameID, receivedAt: frame.receivedAt)
    if usesCleanupSlot || Self.isLeaseReleaseAttempt(frame.data) {
      peers[id]?.releaseAttemptFrames.insert(frameID)
    }
    #if DEBUG
    let afterHandle = afterSessionHandleBeforeFinishFrameForTesting
    #endif
    let task = Task { [weak self] in
      let reply = await Self.$currentFrame.withValue(context) {
        await session.handle(frame.data)
      }
      let initialized = await session.identity.isInitialized
      #if DEBUG
      await afterHandle?(frameID, reply)
      #endif
      await self?.finishFrame(id, frameID: frameID, reply: reply, initialized: initialized)
    }
    if usesCleanupSlot {
      peers[id]?.cleanupInFlight[frameID] = task
    } else {
      peers[id]?.inFlight[frameID] = task
    }
  }

  private func finishFrame(_ id: UUID, frameID: UUID, reply: MCPJSONValue?, initialized: Bool) async {
    guard let server, peers[id] != nil else { return }
    let isCleanupReply = peers[id]?.cleanupReplyFrames.remove(frameID) != nil
    let isReleaseAttempt = peers[id]?.releaseAttemptFrames.remove(frameID) != nil
    let inputLease = peers[id]?.inputReplyLeases.removeValue(forKey: frameID)
    let inputLeaseInactive = inputLease.map {
      (try? rdpInput.ownedLease($0.leaseID, owner: $0.owner).state) != .active
    } ?? false
    let dropOnOverflow = (peers[id]?.dropOnOutboundOverflowFrames.remove(frameID) != nil)
      || isReleaseAttempt || inputLeaseInactive
    let overflowPolicy: MCPSocketServer.SendOverflowPolicy =
      isCleanupReply ? .reservedCleanup : (dropOnOverflow ? .dropWithoutDisconnect : .disconnect)
    let sendResult: MCPSocketServer.SendResult
    if let screenshot = peers[id]?.screenshotReplies.removeValue(forKey: frameID) {
      if let reply {
        let denial: MCPJSONValue = [
          "jsonrpc": "2.0", "id": reply["id"] ?? .null,
          "error": ["code": .number("-32000"), "message": .string(Code.accessDenied.rawValue)],
        ]
        sendResult = server.sendWithResult(
          Data(reply.compactText.utf8), to: id, firstWriteFence: screenshot.fence,
          fallbackDenialFrame: Data(denial.compactText.utf8), overflowPolicy: overflowPolicy,
          onFirstWriteOutcome: screenshot.onFirstWriteOutcome
        )
      } else {
        screenshot.onFirstWriteOutcome(.discarded)
        sendResult = .enqueued
      }
    } else if let reply {
      sendResult = await emitFrameWithResult(id, frameID: frameID, reply: reply, server: server,
                                             overflowPolicy: overflowPolicy) { frame in
        server.sendWithResult(Data(frame.compactText.utf8), to: id, overflowPolicy: overflowPolicy)
      }
    } else {
      sendResult = .enqueued
    }
    #if DEBUG
    onFinishFrameSendForTesting?(reply, overflowPolicy, sendResult)
    #endif
    if sendResult == .disconnected {
      await removePeer(id, reason: .accessDenied)
      return
    }
    // Count the frame against the peer limit while reply emission is suspended.
    peers[id]?.inFlight.removeValue(forKey: frameID)
    peers[id]?.cleanupInFlight.removeValue(forKey: frameID)
    if initialized, peers[id]?.isInitialized == false {
      peers[id]?.isInitialized = true
      server.markAuthenticated(id)
    }
    await processNextFrame(id)
  }

  func emitFrame(
    _ id: UUID, frameID: UUID? = nil, reply: MCPJSONValue, server: MCPSocketServer? = nil,
    send: @Sendable (MCPJSONValue) -> Bool
  ) async -> Bool {
    await emitFrameWithResult(id, frameID: frameID, reply: reply, server: server, overflowPolicy: .disconnect) {
      send($0) ? .enqueued : .disconnected
    } == .enqueued
  }

  private func emitFrameWithResult(
    _ id: UUID, frameID: UUID?, reply: MCPJSONValue, server: MCPSocketServer?,
    overflowPolicy: MCPSocketServer.SendOverflowPolicy,
    send: @Sendable (MCPJSONValue) -> MCPSocketServer.SendResult
  ) async -> MCPSocketServer.SendResult {
    let key = frameID ?? Self.legacyFrameID
    guard let metadata = peers[id]?.metadataReplies.removeValue(forKey: key) else { return send(reply) }
    #if DEBUG
    let beforeMetadataRDPFence = beforeMetadataRDPFenceForTesting
    #else
    let beforeMetadataRDPFence: (@Sendable () -> Void)? = nil
    #endif
    let (sent, immediateResult) = await Self.emitMetadata(
      registry: registry, peerID: id, metadata: metadata, reply: reply,
      approvalFence: permissions.isEmergencyStopped ? nil : approvedPeers[id],
      permissions: permissions, rdpPermissionFence: rdpPermissionFence, server: server,
      beforeMetadataRDPFence: beforeMetadataRDPFence, overflowPolicy: overflowPolicy, send: send
    ) { [weak self] outcome, result, sessionID in
      Task {
        await self?.recordMetadataDelivery(outcome, peerID: id, metadata: metadata,
                                           result: result, sessionID: sessionID)
      }
    }
    if let immediateResult {
      recordMetadataDelivery(sent == .enqueued ? .committed : .discarded, peerID: id, metadata: metadata,
                             result: immediateResult.result, sessionID: immediateResult.sessionID)
    }
    return sent
  }

  private func recordMetadataDelivery(
    _ delivery: MCPSocketServer.FirstWriteOutcome, peerID: UUID, metadata: MetadataReply,
    result: MCPToolResult, sessionID: UUID?
  ) {
    let code: Code
    switch delivery {
    case .committed, .denied: code = result.isError ? .accessDenied : .none
    case .discarded: code = .accessDenied
    case .stopped: code = .stopped
    }
    let hasResult = delivery == .committed || delivery == .denied
    let now = clock.nowNanoseconds()
    record(peerID: peerID, tool: metadata.tool, sessionID: delivery == .committed ? sessionID : nil,
           outcome: code == .none ? .allowed : .denied, code: code,
           durationMs: Int((now >= metadata.started ? now - metadata.started : 0) / 1_000_000),
           byteCount: hasResult ? result.jsonValue.compactText.utf8.count : 0)
    publish()
  }

  // Enqueue under registry isolation so revocation cannot interleave with revalidation.
  private static func emitMetadata(
    registry: isolated MCPLiveSessionRegistry, peerID: UUID, metadata: MetadataReply, reply: MCPJSONValue,
    approvalFence: OSAllocatedUnfairLock<Bool>?, permissions: GlobalPermissions,
    rdpPermissionFence: OSAllocatedUnfairLock<Bool>, server: MCPSocketServer?,
    beforeMetadataRDPFence: (@Sendable () -> Void)?,
    overflowPolicy: MCPSocketServer.SendOverflowPolicy,
    send: @Sendable (MCPJSONValue) -> MCPSocketServer.SendResult,
    onDelivery: @escaping @Sendable (MCPSocketServer.FirstWriteOutcome, MCPToolResult, UUID?) -> Void
  ) -> (MCPSocketServer.SendResult, (result: MCPToolResult, sessionID: UUID?)?) {
    let visible = approvalFence?.withLock({ $0 }) == true
      ? registry.revalidateMetadata(metadata.sessions, for: peerID) : []
    let advertisesRDPInput = visible.contains { $0.sharedCapabilities.contains(.rdpInput) }
      || (metadata.tool == "access_status" && permissions.allowRDPInput)
    let rdpInputFence = advertisesRDPInput ? rdpPermissionFence : nil
    var fallbackPermissions = permissions
    if rdpInputFence != nil { fallbackPermissions.allowRDPInput = false }
    let fallback = metadataResult(tool: metadata.tool, peerID: peerID, sessions: [], permissions: fallbackPermissions)
    let fallbackFrame = reply.setting("result", to: fallback.jsonValue)
    if visible.isEmpty && (server == nil || rdpInputFence == nil) {
      return (send(fallbackFrame), (fallback, nil))
    }
    let result = metadataResult(tool: metadata.tool, peerID: peerID, sessions: visible, permissions: permissions)
    let sessionID = metadata.tool == "sessions_status" ? visible.first?.id : nil
    let frame = reply.setting("result", to: result.jsonValue)
    guard let server else { return (send(frame), (result, sessionID)) }
    let additionalLock: (@Sendable (_ body: () -> Int?) -> Int?)? = rdpInputFence.map { fence in
      return { @Sendable body in
        #if DEBUG
        beforeMetadataRDPFence?()
        #endif
        return fence.withLockUnchecked { enabled in enabled ? body() : nil }
      }
    }
    let firstWriteFence: MCPSocketServer.FirstWriteFence
    if visible.isEmpty {
      firstWriteFence = { write in
        guard let additionalLock else { return write() }
        return additionalLock { write() }
      }
    } else {
      guard let approvalFence,
            let validateGrants = registry.metadataValidationFence(for: visible, additionalLock: additionalLock) else {
        return (send(fallbackFrame), (fallback, nil))
      }
      firstWriteFence = { write in
        approvalFence.withLockUnchecked { approved in
          approved ? validateGrants(write) : nil
        }
      }
    }

    // The socket holds its stop lock while invoking this fence and writing byte zero.
    let sent = server.sendWithResult(
      Data(frame.compactText.utf8), to: peerID,
      firstWriteFence: firstWriteFence,
      fallbackDenialFrame: Data(fallbackFrame.compactText.utf8), overflowPolicy: overflowPolicy
    ) { outcome in
      if outcome == .committed {
        onDelivery(outcome, result, sessionID)
      } else {
        onDelivery(outcome, fallback, nil)
      }
    }
    return (sent, nil)
  }
}

extension MCPAgentService {
  private typealias RDPFailure = MCPRDPInputFailure
  private typealias RDPOwner = MCPRDPInputLeaseService.Owner

  private struct RDPRevocation {
    let sessionID: UUID?
    let peerID: UUID?
    let grantID: UUID?

    func matches(_ owner: RDPOwner, grantID: UUID) -> Bool {
      (self.sessionID == nil || self.sessionID == owner.sessionID)
        && (self.peerID == nil || self.peerID == owner.peerID)
        && (self.grantID == nil || self.grantID == grantID)
    }
  }

  private func beginRDPRevocation(sessionID: UUID? = nil, peerID: UUID? = nil, grantID: UUID? = nil) -> UUID {
    let id = UUID()
    rdpRevocations[id] = .init(sessionID: sessionID, peerID: peerID, grantID: grantID)
    rdpInput.revokeLease(sessionID: sessionID, peerID: peerID, grantID: grantID)
    scheduleLeaseExpiry()
    publish()
    return id
  }

  private struct RDPAuthorization: Sendable {
    let grant: MCPSessionGrant
    let session: MCPLiveSessionRecord
    let provider: MCPLiveSessionRegistry.RDPFrameProvider?
    let grantFence: OSAllocatedUnfairLock<Bool>?

    func withLiveFence<T>(_ body: () throws -> T) throws -> T {
      guard let grantFence else { throw RDPFailure.Code.accessDenied }
      return try grantFence.withLockUnchecked { granted in
        guard granted else { throw RDPFailure.Code.accessDenied }
        guard let provider else { return try body() }
        return try provider.epochIsLive.withLockUnchecked { live in
          guard live else { throw RDPFailure.Code.accessDenied }
          return try body()
        }
      }
    }
  }

  private func rdpAuthorization(
    registry: isolated MCPLiveSessionRegistry, owner: RDPOwner, grantID: UUID, requiresSnapshot: Bool
  ) -> RDPAuthorization? {
    var required: Set<MCPCapability> = [.sessionMetadata, .rdpInput]
    if requiresSnapshot { required.insert(.rdpSnapshot) }
    guard let grant = registry.activeGrant(peerID: owner.peerID, sessionID: owner.sessionID, epoch: owner.epoch),
          grant.id == grantID, required.isSubset(of: grant.capabilities),
          let session = registry.authorizedSession(
            peerID: owner.peerID, sessionID: owner.sessionID, epoch: owner.epoch, requiredCapabilities: required
          ), session.protocolKind == .rdp else { return nil }
    let observation = registry.rdpObservation(for: session)
    return .init(grant: grant, session: session, provider: observation?.0,
                 grantFence: registry.liveFence(forGrantID: grantID))
  }

  private func checkRDPAuthorization(_ request: MCPRDPInputRequest, owner: RDPOwner) throws {
    try checkRDPAccess(request.tool, peerID: owner.peerID)
    guard !rdpRevocations.values.contains(where: { $0.matches(owner, grantID: request.grantID) }) else {
      throw RDPFailure.Code.accessDenied
    }
  }

  private func checkRDPAccess(_ tool: MCPRDPInputRequest.Tool, peerID: UUID) throws {
    if let refusal = refusalCode(for: tool.rawValue) {
      throw RDPFailure.Code(rawValue: refusal.rawValue) ?? .accessDenied
    }
    guard approvedPeers[peerID] != nil, peers[peerID] != nil else { throw RDPFailure.Code.accessDenied }
  }

  private func callRDPControl(
    _ tool: MCPRDPInputRequest.Tool, arguments: MCPJSONValue, client: MCPClientIdentity, frame: FrameContext?
  ) async -> MCPToolResult {
    let started = frame?.receivedAt ?? clock.nowNanoseconds()
    var actionID: UUID?
    var target: UUID?
    var targetLeaseID: UUID?
    var targetOwner: RDPOwner?
    var claimedOwner: RDPOwner?
    var failureCode: RDPFailure.Code?
    let result: MCPToolResult
    do {
      try checkRDPAccess(tool, peerID: client.peerID)
      guard client.isInitialized else { throw RDPFailure.Code.accessDenied }
      let request = try MCPRDPInputRequest(tool: tool, arguments: arguments)
      actionID = request.actionID
      let owner = RDPOwner(peerID: client.peerID, sessionID: request.sessionID, epoch: request.epoch)
      targetLeaseID = request.leaseID
      targetOwner = owner
      try checkRDPAuthorization(request, owner: owner)
      let initialTakeoverGeneration = takeoverGenerationBySession[owner.sessionID, default: 0]
      var initialLocalInputGeneration = tool == .acquire
        ? registry.currentRDPLocalInputGeneration(sessionID: owner.sessionID) : nil
      #if DEBUG
      if tool == .acquire {
        initialLocalInputGeneration = initialLocalInputGeneration ?? rdpInputTransportsForTesting[owner.sessionID]?.localInputGeneration
        await beforeRDPInitialAuthorization?()
      }
      #endif
      let authorization = await rdpAuthorization(
        registry: registry, owner: owner, grantID: request.grantID, requiresSnapshot: tool.isInput || tool == .acquire
      )
      try checkRDPAuthorization(request, owner: owner)
      guard let authorization, authorization.grant.expiresAtNanoseconds > clock.nowNanoseconds(),
            authorization.grantFence?.withLock({ $0 }) == true else { throw RDPFailure.Code.accessDenied }
      target = owner.sessionID
      observeRegistry()
      if let actionID {
        let previous = try authorization.withLiveFence {
          try rdpInput.claim(owner: owner, actionID: actionID, request: request)
        }
        if let previous {
          classifyRDPReplyOverflow(tool: tool, peerID: client.peerID, frame: frame, result: previous,
                                   failureCode: nil, leaseID: targetLeaseID, owner: targetOwner)
          recordRDPCall(tool, peerID: client.peerID, target: target, result: previous, started: started)
          return previous
        }
        claimedOwner = owner
      }
      result = try await executeRDPControl(
        request, owner: owner, authorization: authorization, initialTakeoverGeneration: initialTakeoverGeneration,
        initialLocalInputGeneration: initialLocalInputGeneration, started: started
      )
    } catch let code as RDPFailure.Code {
      failureCode = code
      result = RDPFailure(code: code, actionID: actionID).result
    } catch {
      failureCode = .unavailable
      result = RDPFailure(code: .unavailable, actionID: actionID).result
    }
    if let claimedOwner, let actionID { rdpInput.complete(owner: claimedOwner, actionID: actionID, result: result) }
    classifyRDPReplyOverflow(tool: tool, peerID: client.peerID, frame: frame, result: result,
                             failureCode: failureCode, leaseID: targetLeaseID, owner: targetOwner)
    if tool.isInput, !result.isError {
      lastActingSessionID = target
      lastActingAt = Date()
    }
    scheduleLeaseExpiry()
    recordRDPCall(tool, peerID: client.peerID, target: target, result: result, started: started, failure: failureCode)
    return result
  }

  private func classifyRDPReplyOverflow(
    tool: MCPRDPInputRequest.Tool, peerID: UUID, frame: FrameContext?, result: MCPToolResult,
    failureCode: RDPFailure.Code?, leaseID: UUID?, owner: RDPOwner?
  ) {
    guard let frame else { return }
    if tool == .release {
      if result.isError {
        peers[peerID]?.dropOnOutboundOverflowFrames.insert(frame.id)
      } else {
        peers[peerID]?.cleanupReplyFrames.insert(frame.id)
      }
    } else if tool.isInput {
      var leaseInactive = false
      if let leaseID, let owner {
        peers[peerID]?.inputReplyLeases[frame.id] = (leaseID: leaseID, owner: owner)
        leaseInactive = (try? rdpInput.ownedLease(leaseID, owner: owner).state) != .active
      }
      var code = failureCode
      if code == nil, result.isError, let text = result.content.first?["text"]?.stringValue,
         let body = try? MCPJSONValue.parse(Data(text.utf8)).value, let rawCode = body["code"]?.stringValue {
        code = RDPFailure.Code(rawValue: rawCode)
      }
      if leaseInactive || code == .leaseExpired || code == .outcomeUnknown {
        peers[peerID]?.dropOnOutboundOverflowFrames.insert(frame.id)
      }
    }
  }

  private func executeRDPControl(
    _ request: MCPRDPInputRequest, owner: RDPOwner, authorization: RDPAuthorization,
    initialTakeoverGeneration: UInt64, initialLocalInputGeneration: UInt64?, started: UInt64
  ) async throws -> MCPToolResult {
    if Task.isCancelled { throw RDPFailure.Code.cancelled }
    switch request.tool {
    case .status, .release:
      guard let leaseID = request.leaseID else { throw RDPFailure.Code.invalidRequest }
      return try authorization.withLiveFence {
        let lease = try rdpInput.ownedLease(leaseID, owner: owner)
        if request.tool == .status { return lease.result }
        rdpInput.release(leaseID)
        let response: MCPJSONValue = ["leaseId": .string(leaseID.uuidString), "state": "released"]
        return .text(response.compactText)
      }
    case .acquire:
      guard !authorization.session.isViewOnly else { throw RDPFailure.Code.viewOnly }
      var inputTransport: (any MCPRDPInputTransport)? = authorization.provider?.session
      #if DEBUG
      if let mock = rdpInputTransportsForTesting[owner.sessionID] { inputTransport = mock }
      #endif
      guard let transport = inputTransport else { throw RDPFailure.Code.unavailable }
      if let native = transport as? NativeRdpSession {
        let sessionID = owner.sessionID
        let transportID = native.transportID
        native.onMCPInputPreempted = { [weak self] preemptedFence in
          Task { await self?.preemptRDPLease(sessionID: sessionID, transportID: transportID, matchingFence: preemptedFence) }
        }
      }
      let startLocalInputGeneration = initialLocalInputGeneration ?? transport.localInputGeneration
      func checkAcquisitionCancellation() throws {
        guard !Task.isCancelled, takeoverGenerationBySession[owner.sessionID, default: 0] == initialTakeoverGeneration,
              transport.localInputGeneration == startLocalInputGeneration else { throw RDPFailure.Code.cancelled }
      }

      try checkAcquisitionCancellation()
      let token = UUID()
      try rdpInput.reserveAcquisition(
        owner: owner, grantID: request.grantID, token: token, transport: transport,
        startLocalInputGeneration: startLocalInputGeneration
      )
      defer { rdpInput.endAcquisition(sessionID: owner.sessionID, token: token) }
      #if DEBUG
      await beforeRDPLeaseAllowanceConsumption?()
      #endif
      try checkAcquisitionCancellation()
      let consumed = await registry.consumeLeaseAllowance(grantID: request.grantID)
      do {
        #if DEBUG
        await afterRDPLeaseAllowanceConsumption?()
        #endif
        try checkRDPAuthorization(request, owner: owner)
        try checkAcquisitionCancellation()
        return try authorization.withLiveFence {
          guard consumed else { throw RDPFailure.Code.consentRequired }
          return try rdpInput.acquire(
            grant: authorization.grant, durationMs: request.durationMs, token: token, transport: transport
          ).result
        }
      } catch {
        if consumed { await registry.restoreLeaseAllowance(grantID: request.grantID) }
        throw error
      }
    default:
      return try await dispatchRDPInput(request, owner: owner, started: started)
    }
  }

  private func dispatchRDPInput(
    _ request: MCPRDPInputRequest, owner: RDPOwner, started: UInt64
  ) async throws -> MCPToolResult {
    guard let leaseID = request.leaseID, let actionID = request.actionID else { throw RDPFailure.Code.invalidRequest }
    _ = try activeRDPLease(leaseID, owner: owner, grantID: request.grantID)
    let (sum, overflow) = started.addingReportingOverflow(UInt64(request.timeoutMs) * 1_000_000)
    let requestDeadline = overflow ? UInt64.max : sum
    let now = clock.nowNanoseconds()
    guard now < requestDeadline else { throw RDPFailure.Code.deadlineExceeded }
    let queueID = UUID()
    let ready = try rdpInput.enqueue(sessionID: owner.sessionID, id: queueID)
    defer { rdpInput.dequeue(sessionID: owner.sessionID, id: queueID) }
    let queueNow = clock.nowNanoseconds()
    let queueDelay = requestDeadline > queueNow ? requestDeadline - queueNow : 0
    var queueTimedOut = false
    let turn: Void?
    do {
      let queueWatchdog = Task {
        do { try await Task.sleep(for: .nanoseconds(Int64(queueDelay))) }
        catch { return }
        guard !Task.isCancelled else { return }
        queueTimedOut = rdpInput.dequeueWaiting(sessionID: owner.sessionID, id: queueID)
      }
      defer { queueWatchdog.cancel() }
      var iterator = ready.makeAsyncIterator()
      turn = await iterator.next()
    }
    if Task.isCancelled { throw RDPFailure.Code.cancelled }
    guard turn != nil else {
      throw (queueTimedOut || clock.nowNanoseconds() >= requestDeadline)
        ? RDPFailure.Code.deadlineExceeded : RDPFailure.Code.leaseExpired
    }
    let authorization = await rdpAuthorization(
      registry: registry, owner: owner, grantID: request.grantID, requiresSnapshot: true
    )
    if Task.isCancelled { throw RDPFailure.Code.cancelled }
    try checkRDPAuthorization(request, owner: owner)
    guard let authorization else { throw RDPFailure.Code.accessDenied }
    let (lease, transport) = try activeRDPLease(leaseID, owner: owner, grantID: request.grantID)
    let effectiveDeadline = min(requestDeadline, authorization.grant.expiresAtNanoseconds, lease.deadline)
    let (messages, observationDeadline, observationFence) = try authorization.withLiveFence {
      let now = clock.nowNanoseconds()
      guard now < authorization.grant.expiresAtNanoseconds else { throw RDPFailure.Code.accessDenied }
      guard now < lease.deadline else {
        rdpInput.expireDueLeases()
        throw RDPFailure.Code.leaseExpired
      }
      guard now < requestDeadline else { throw RDPFailure.Code.deadlineExceeded }
      guard !authorization.session.isViewOnly else { throw RDPFailure.Code.viewOnly }
      try MCPRDPInputLeaseService.check(transport)
      return try request.messages(owner: owner, observations: &rdpObservation, transport: transport)
    }
    let permissionFence = rdpPermissionFence
    let clock = clock
    let leaseDeadline = lease.deadline
    let checkDeadlines: @Sendable () -> RdpInputDispatchOutcome? = {
      let now = clock.nowNanoseconds()
      guard now < authorization.grant.expiresAtNanoseconds, now < leaseDeadline else { return .unauthorized }
      guard now < requestDeadline else { return .timedOut }
      guard now <= observationDeadline, observationFence.withLock({ $0 }) else { return .staleObservation }
      return nil
    }
    let dispatchTask = Task {
      await transport.dispatchMCPInput(
        messages, fenceGeneration: lease.fence,
        expectedGeometryGeneration: request.geometryGeneration, expectedContentGeneration: request.contentGeneration,
        withAuthorizationFence: { body in
          try? authorization.withLiveFence {
            permissionFence.withLockUnchecked { enabled in
              guard enabled else { return nil }
              if let rejection = checkDeadlines() { return rejection }
              return body(checkDeadlines)
            }
          }
        }
      )
    }
    let timedOut = OSAllocatedUnfairLock(initialState: false)
    let dispatchNow = clock.nowNanoseconds()
    let dispatchDelay = effectiveDeadline > dispatchNow ? effectiveDeadline - dispatchNow : 0
    let dispatchWatchdog = Task {
      do { try await Task.sleep(for: .nanoseconds(Int64(dispatchDelay))) }
      catch { return }
      guard !Task.isCancelled else { return }
      timedOut.withLock { $0 = true }
      dispatchTask.cancel()
    }
    defer { dispatchWatchdog.cancel() }
    let outcome = await withTaskCancellationHandler {
      await dispatchTask.value
    } onCancel: {
      dispatchTask.cancel()
    }
    switch outcome {
    case .timedOut:
      throw RDPFailure.Code.deadlineExceeded
    case .staleObservation:
      throw RDPFailure.Code.staleObservation
    case .unauthorized:
      if (try? authorization.withLiveFence {
        rdpPermissionFence.withLock { enabled in
          let now = clock.nowNanoseconds()
          return enabled && now < authorization.grant.expiresAtNanoseconds && now >= leaseDeadline
        }
      }) == true {
        rdpInput.expireDueLeases()
        throw RDPFailure.Code.leaseExpired
      }
      throw RDPFailure.Code.accessDenied
    case .notDispatched:
      if Task.isCancelled {
        rdpInput.release(leaseID)
        throw RDPFailure.Code.cancelled
      }
      if timedOut.withLock({ $0 }) {
        let now = clock.nowNanoseconds()
        if now >= authorization.grant.expiresAtNanoseconds || (try? authorization.withLiveFence {}) == nil {
          rdpInput.release(leaseID)
          throw RDPFailure.Code.accessDenied
        }
        if now >= leaseDeadline {
          rdpInput.expireDueLeases()
          throw RDPFailure.Code.leaseExpired
        }
        rdpInput.release(leaseID)
        throw RDPFailure.Code.deadlineExceeded
      }
      try checkRDPAuthorization(request, owner: owner)
      try authorization.withLiveFence {}
      throw RDPFailure.Code.dispatchFailed
    case .uncertain:
      rdpInput.release(leaseID)
      throw RDPFailure.Code.outcomeUnknown
    case .dispatched:
      if Task.isCancelled || timedOut.withLock({ $0 }) || clock.nowNanoseconds() >= effectiveDeadline {
        rdpInput.release(leaseID)
        throw RDPFailure.Code.outcomeUnknown
      }
      let response: MCPJSONValue = ["actionId": .string(actionID.uuidString), "state": "dispatched", "effect": "dispatched"]
      return .text(response.compactText)
    }
  }

  private func activeRDPLease(
    _ leaseID: UUID, owner: RDPOwner, grantID: UUID
  ) throws -> (MCPRDPInputLeaseService.Lease, any MCPRDPInputTransport) {
    let lease = try rdpInput.ownedLease(leaseID, owner: owner)
    guard lease.grantID == grantID else { throw RDPFailure.Code.accessDenied }
    guard lease.state == .active, let transport = lease.transport else { throw RDPFailure.Code.leaseExpired }
    return (lease, transport)
  }

  private func recordRDPCall(
    _ tool: MCPRDPInputRequest.Tool, peerID: UUID, target: UUID?, result: MCPToolResult, started: UInt64,
    failure: RDPFailure.Code? = nil
  ) {
    var code = failure
    if result.isError, code == nil, let text = result.content.first?["text"]?.stringValue,
       let json = try? MCPJSONValue.parse(Data(text.utf8)).value {
      code = json["code"]?.stringValue.flatMap(RDPFailure.Code.init(rawValue:))
    }
    let now = clock.nowNanoseconds()
    record(peerID: peerID, tool: tool.rawValue, sessionID: target,
           outcome: result.isError ? .denied : .allowed, code: result.isError ? .accessDenied : .none,
           durationMs: Int((now >= started ? now - started : 0) / 1_000_000), errorCode: code?.rawValue)
    publish()
  }

  public func preemptRDPLease(sessionID: UUID) {
    takeoverGenerationBySession[sessionID, default: 0] &+= 1
    rdpInput.revokeLease(sessionID: sessionID)
    scheduleLeaseExpiry()
    publish()
  }

  public func preemptRDPLease(sessionID: UUID, transportID: UUID, matchingFence fence: UInt64) {
    if rdpInput.revokeLease(sessionID: sessionID, transportID: transportID, matchingFence: fence) != nil {
      scheduleLeaseExpiry()
      publish()
    }
  }

  public func preemptRDPLease(sessionID: UUID, matchingLeaseID leaseID: UUID) {
    if rdpInput.revokeLease(sessionID: sessionID, matchingLeaseID: leaseID) != nil {
      scheduleLeaseExpiry()
      publish()
    }
  }

  public func takeControl(sessionID: UUID, transportID: UUID, matchingFence fence: UInt64) {
    guard let revoked = rdpInput.revokeLease(sessionID: sessionID, transportID: transportID, matchingFence: fence) else { return }
    record(peerID: revoked.peerID, tool: "take_control", sessionID: sessionID, outcome: .allowed, code: .none)
    scheduleLeaseExpiry()
    publish()
  }

  public func takeControl(sessionID: UUID, matchingLeaseID leaseID: UUID) {
    guard let revoked = rdpInput.revokeLease(sessionID: sessionID, matchingLeaseID: leaseID) else { return }
    record(peerID: revoked.peerID, tool: "take_control", sessionID: sessionID, outcome: .allowed, code: .none)
    scheduleLeaseExpiry()
    publish()
  }

  public func takeControl(sessionID: UUID) {
    if let holder = rdpInput.activeSummaries.first(where: { $0.sessionID == sessionID }) {
      record(peerID: holder.peerID, tool: "take_control", sessionID: sessionID, outcome: .allowed, code: .none)
    }
    preemptRDPLease(sessionID: sessionID)
  }

  private var rdpLeaseCandidates: (owners: Set<RDPOwner>, grants: Set<UUID>) {
    (rdpInput.owners, rdpInput.activeGrantIDs)
  }

  private func reconcileRDPLeases(
    _ registry: (sessions: [MCPLiveSessionRecord], grants: [MCPSessionGrant]),
    candidates: (owners: Set<RDPOwner>, grants: Set<UUID>)
  ) {
    rdpInput.expireDueLeases()
    let liveEpochs = Dictionary(uniqueKeysWithValues: registry.sessions.filter { $0.state == .connected }.map {
      ($0.id, $0.epoch)
    })
    for owner in candidates.owners where liveEpochs[owner.sessionID] != owner.epoch {
      rdpInput.clearEpoch(sessionID: owner.sessionID, epoch: owner.epoch)
    }
    let controlGrants = Set(registry.grants.filter { $0.capabilities.contains(.rdpInput) }.map(\.id))
    for id in candidates.grants.subtracting(controlGrants) { rdpInput.revokeLease(grantID: id) }
    scheduleLeaseExpiry()
  }

  private func scheduleLeaseExpiry() {
    let nextDeadline = rdpInput.nextExpiry
    guard nextDeadline != scheduledLeaseDeadline else { return }
    leaseExpiry?.cancel()
    leaseExpiry = nil
    scheduledLeaseDeadline = nextDeadline
    guard let deadline = nextDeadline else { return }
    let now = clock.nowNanoseconds()
    let delay = deadline > now ? deadline - now : 0
    leaseExpiry = Task { [weak self] in
      do { try await Task.sleep(for: .nanoseconds(Int64(delay))) }
      catch { return }
      guard !Task.isCancelled else { return }
      await self?.leaseExpiryReached(deadline: deadline)
    }
  }

  private func leaseExpiryReached(deadline: UInt64) {
    guard scheduledLeaseDeadline == deadline else { return }
    scheduledLeaseDeadline = nil
    leaseExpiry = nil
    rdpInput.expireDueLeases()
    scheduleLeaseExpiry()
    publish()
  }
}
