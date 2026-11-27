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
    case line(UUID, Data)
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

  private struct Peer {
    let executablePath: String
    let connectedAt = Date()
    let session: MCPSession
    var frames: [Data] = []
    var processing: Task<Void, Never>?
    var metadataReply: MetadataReply?
    var screenshotReply: ScreenshotReply?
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
  private var rdpObservation: MCPRDPObservationService
  private var rdpPermissionFence: OSAllocatedUnfairLock<Bool>
  private let authenticator: any MCPPeerAuthenticator
  private var permissions: GlobalPermissions
  private var server: MCPSocketServer?
  #if DEBUG
  var socketServerForTesting: MCPSocketServer? { server }
  #endif
  private var socketEvents: Task<Void, Never>?
  private var listenerID: UUID?
  private var listenError: String?
  private var peers: [UUID: Peer] = [:]
  private var approvedPeers: [UUID: OSAllocatedUnfairLock<Bool>] = [:]
  private var approvals = MCPApprovalQueue<MCPApprovalPrompt>()
  private var approvalWaiters: [UUID: [CheckedContinuation<Code, Never>]] = [:]
  private var approvalIDsByPeer: [UUID: UUID] = [:]
  private var activity: [MCPActivityEntry] = []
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
    rdpPermissionFence = OSAllocatedUnfairLock(initialState: permissions.allowRDPSnapshot)
    self.authenticator = authenticator
    self.registry = registry ?? MCPLiveSessionRegistry(clock: clock)
    self.permissions = permissions
  }

  deinit {
    socketEvents?.cancel()
    registryObserver?.cancel()
    proposalExpiry?.cancel()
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
    let server = MCPSocketServer(
      socketPath: socketPath, clock: clock, authenticator: authenticator,
      onConnect: { emit(.connect($0, $1)) }, onLine: { emit(.line($0, $1)) }, onClose: { emit(.close($0)) }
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
          !capabilities.contains(.rdpSnapshot) || permissions.allowRDPSnapshot else {
      throw MCPLiveSessionRegistry.SharingError.peerNotApproved
    }
    if capabilities.contains(.sshPropose) {
      guard permissions.allowSSHPropose,
            let session = await registry.allSessions().first(where: { $0.id == sessionID }),
            session.protocolKind == .ssh, !session.isViewOnly,
            permissions.isEnabled, permissions.allowSSHPropose, !permissions.isEmergencyStopped,
            approvedPeers[peerID] != nil else { throw MCPLiveSessionRegistry.SharingError.peerNotApproved }
    }
    let grant = try await replaceSessionGrant(registry: registry, proposals: sshProposals,
      peerID: peerID, sessionID: sessionID, expectedEpoch: expectedEpoch, capabilities: capabilities,
      durationSeconds: durationSeconds,
      allowProductionOverride: allowProductionOverride
    )
    guard permissions.isEnabled, !permissions.isEmergencyStopped, approvedPeers[peerID] != nil,
          !capabilities.contains(.rdpSnapshot) || permissions.allowRDPSnapshot else {
      await revokeGrant(grantID: grant.id)
      throw MCPLiveSessionRegistry.SharingError.peerNotApproved
    }
    return grant
  }

  private func replaceSessionGrant(
    registry: isolated MCPLiveSessionRegistry, proposals: MCPSSHProposalService,
    peerID: UUID, sessionID: UUID, expectedEpoch: UUID, capabilities: Set<MCPCapability>,
    durationSeconds: Int, allowProductionOverride: Bool
  ) throws -> MCPSessionGrant {
    let previousID = registry.sharedSession(peerID: peerID, sessionID: sessionID)?.shareGrantID
    return try proposals.replacingGrant(previousID, sessionID: sessionID) {
      try registry.grantSession(
        peerID: peerID, sessionID: sessionID, expectedEpoch: expectedEpoch, capabilities: capabilities,
        durationSeconds: durationSeconds, allowProductionOverride: allowProductionOverride
      )
    }
  }

  public func setSSHProposalsEnabled(_ enabled: Bool) {
    if !enabled { sshProposals.invalidate() }
    permissions.allowSSHPropose = enabled
    publish()
  }

  public func setRDPSnapshotsEnabled(_ enabled: Bool) {
    permissions.allowRDPSnapshot = enabled
    updateRDPPermission(enabled && !permissions.isEmergencyStopped)
    publish()
  }

  private func updateRDPPermission(_ enabled: Bool) {
    if enabled {
      if !rdpPermissionFence.withLock({ $0 }) {
        rdpPermissionFence = OSAllocatedUnfairLock(initialState: true)
      }
    } else {
      rdpPermissionFence.withLock { $0 = false }
    }
  }

  public func revokeGrant(grantID: UUID) async {
    sshProposals.invalidate(grantID: grantID)
    await revokeRegistryGrants(registry: registry, proposals: sshProposals, grantID: grantID) {
      $0.revokeGrant(grantID: grantID)
    }
    publish()
  }

  public func revokeGrants(peerID: UUID) async {
    sshProposals.invalidate(peerID: peerID)
    await revokeRegistryGrants(registry: registry, proposals: sshProposals, peerID: peerID) {
      $0.revokeGrants(peerID: peerID)
    }
    publish()
  }

  public func revokeGrants(sessionID: UUID) async {
    sshProposals.invalidate(sessionID: sessionID)
    await revokeRegistryGrants(registry: registry, proposals: sshProposals, sessionID: sessionID) {
      $0.revokeGrants(sessionID: sessionID)
    }
    publish()
  }

  public func revokeAllGrants() async {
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
    makeSnapshot(await sshProposals.refresh(registry: registry))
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
    "Read explicitly shared session metadata and RDP screenshots, and propose SSH commands for human review."
  }

  public func callTool(_ name: String, arguments: MCPJSONValue, client: MCPClientIdentity) async -> MCPToolResult {
    await callTool(name, arguments: arguments, client: client, deferMetadata: false)
  }

  func callTool(
    _ name: String, arguments: MCPJSONValue, client: MCPClientIdentity, deferMetadata: Bool
  ) async -> MCPToolResult {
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
        peers[peerID]?.metadataReply = .init(tool: name, started: started, sessions: visible)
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
          peers[peerID]?.metadataReply = .init(tool: name, started: started, sessions: [session])
          return .text("")
        }
        authorizedTarget = session.id
        return complete(.none, result: .text(Self.sessionJSON(session).compactText))
      }
      let category = MCPToolGate.category(for: name)
      if category == .rdpSnapshot {
        guard session.protocolKind == .rdp,
              let (provider, grantFence, clock) = await registry.rdpObservation(for: session),
              let deadline = session.shareExpiresAtNanoseconds else { return complete(.accessDenied) }
        if let code = refusalCode(for: name) { return complete(code) }
        guard approvedPeers[peerID] != nil else { return complete(.accessDenied) }
        let permissionFence = rdpPermissionFence
        let fence: MCPSocketServer.FirstWriteFence = { write in
          permissionFence.withLockUnchecked { enabled in
            guard enabled else { return nil }
            return grantFence.withLockUnchecked { granted in
              guard granted else { return nil }
              return provider.epochIsLive.withLockUnchecked { live in
                guard live else { return nil }
                return provider.session.withConnectedFrame {
                  clock.nowNanoseconds() < deadline ? write() : nil
                }
              }
            }
          }
        }
        do {
          let options = try MCPRDPObservationService.Options(arguments: arguments)
          guard let snapshot = provider.session.latestFrameSnapshot() else {
            return complete(.toolError, result: .error(MCPRDPObservationService.CaptureError.unavailable.rawValue))
          }
          guard fence({ 0 }) == 0 else { return complete(.accessDenied) }
          try rdpObservation.reserve(sessionID: session.id)
          let result = try await Task.detached(priority: .userInitiated) {
            try MCPRDPObservationService.encode(snapshot.frame, options: options)
          }.value
          if let code = refusalCode(for: name) { return complete(code) }
          guard approvedPeers[peerID] != nil, fence({ 0 }) == 0 else { return complete(.accessDenied) }
          if deferMetadata {
            let sessionID = session.id
            peers[peerID]?.screenshotReply = ScreenshotReply(fence: fence) { [weak self] outcome in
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
  ]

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
    guard !Task.isCancelled, let peer = peers[peerID] else { return .accessDenied }
    return await withCheckedContinuation { waiter in
      let id = approvalIDsByPeer[peerID] ?? approvals.enqueue(
        peerID: peerID, request: .init(peerID: peerID, executablePath: peer.executablePath, requestedTool: tool)
      )
      approvalIDsByPeer[peerID] = id
      approvalWaiters[id, default: []].append(waiter)
      publish()
    }
  }

  private func finishApproval(_ id: UUID, code: Code) {
    for waiter in approvalWaiters.removeValue(forKey: id) ?? [] { waiter.resume(returning: code) }
  }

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
    server = nil
  }

  private func disconnectAll(reason: Code) {
    for id in Array(peers.keys) { detachPeer(id, reason: reason) }
    approvedPeers.removeAll()
    approvalIDsByPeer.removeAll()
    for id in approvals.cancelAll() { finishApproval(id, code: reason) }
  }

  private func removePeer(_ id: UUID, reason: Code) async {
    detachPeer(id, reason: reason)
    await revokeGrants(peerID: id)
  }

  private func detachPeer(_ id: UUID, reason: Code) {
    guard let peer = peers.removeValue(forKey: id) else { return }
    peer.screenshotReply?.onFirstWriteOutcome(reason == .stopped ? .stopped : .discarded)
    sshProposals.invalidate(peerID: id)
    approvedPeers.removeValue(forKey: id)?.withLock { $0 = false }
    approvalIDsByPeer[id] = nil
    for approval in approvals.cancel(peerID: id) { finishApproval(approval, code: reason) }
    peer.processing?.cancel()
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
    durationMs: Int = 0, byteCount: Int = 0
  ) {
    activity.append(.init(
      id: UUID(), timestamp: Date(), peerIDShort: String(peerID.uuidString.prefix(8)),
      tool: tool, sessionIDShort: sessionID.map { String($0.uuidString.prefix(8)) } ?? "none",
      outcome: outcome, errorCode: code.rawValue, durationMs: durationMs, byteCount: byteCount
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
      grants: grants, pendingSSHProposals: proposals
    )
  }

  private func updateObservedRegistry() async {
    observedRegistry = await sshProposals.refresh(registry: registry)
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
    case let .line(id, frame):
      guard let peer = peers[id] else { return }
      guard peer.frames.count < 8 else {
        await disconnectPeer(id)
        return
      }
      peers[id]?.frames.append(frame)
      processNextFrame(id)
    }
  }

  private func socketEventsEnded(listenerID: UUID) async {
    guard self.listenerID == listenerID else { return }
    stopListening(reason: .accessDenied)
    listenError = "The MCP listener exceeded its pending event limit."
    await revokeAllGrants()
    publish()
  }

  private func processNextFrame(_ id: UUID) {
    guard let peer = peers[id], peer.processing == nil, !peer.frames.isEmpty else { return }
    guard let frame = peers[id]?.frames.removeFirst() else { return }
    let session = peer.session
    peers[id]?.processing = Task { [weak self] in
      let reply = await session.handle(frame)
      let initialized = await session.identity.isInitialized
      await self?.finishFrame(id, reply: reply, initialized: initialized)
    }
  }

  private func finishFrame(_ id: UUID, reply: MCPJSONValue?, initialized: Bool) async {
    guard let server, peers[id] != nil else { return }
    if initialized { server.markAuthenticated(id) }
    let sent: Bool
    if let screenshot = peers[id]?.screenshotReply {
      peers[id]?.screenshotReply = nil
      if let reply {
        let denial: MCPJSONValue = [
          "jsonrpc": "2.0", "id": reply["id"] ?? .null,
          "error": ["code": .number("-32000"), "message": .string(Code.accessDenied.rawValue)],
        ]
        sent = server.send(Data(reply.compactText.utf8), to: id, firstWriteFence: screenshot.fence,
                           fallbackDenialFrame: Data(denial.compactText.utf8),
                           onFirstWriteOutcome: screenshot.onFirstWriteOutcome)
      } else {
        screenshot.onFirstWriteOutcome(.discarded)
        sent = true
      }
    } else if let reply {
      sent = await emitFrame(id, reply: reply, server: server, send: { frame in
        server.send(Data(frame.compactText.utf8), to: id)
      })
    } else {
      sent = true
    }
    if !sent {
      await removePeer(id, reason: .accessDenied)
      return
    }
    peers[id]?.processing = nil
    processNextFrame(id)
  }

  func emitFrame(
    _ id: UUID, reply: MCPJSONValue, server: MCPSocketServer? = nil,
    send: @Sendable (MCPJSONValue) -> Bool
  ) async -> Bool {
    guard let metadata = peers[id]?.metadataReply else { return send(reply) }
    peers[id]?.metadataReply = nil
    let (sent, immediateResult) = await Self.emitMetadata(
      registry: registry, peerID: id, metadata: metadata, reply: reply,
      approvalFence: permissions.isEmergencyStopped ? nil : approvedPeers[id],
      permissions: permissions, server: server, send: send
    ) { [weak self] outcome, result, sessionID in
      Task {
        await self?.recordMetadataDelivery(outcome, peerID: id, metadata: metadata,
                                           result: result, sessionID: sessionID)
      }
    }
    if let immediateResult {
      recordMetadataDelivery(sent ? .committed : .discarded, peerID: id, metadata: metadata,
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
    approvalFence: OSAllocatedUnfairLock<Bool>?, permissions: GlobalPermissions, server: MCPSocketServer?,
    send: @Sendable (MCPJSONValue) -> Bool,
    onDelivery: @escaping @Sendable (MCPSocketServer.FirstWriteOutcome, MCPToolResult, UUID?) -> Void
  ) -> (Bool, (result: MCPToolResult, sessionID: UUID?)?) {
    let fallback = metadataResult(tool: metadata.tool, peerID: peerID, sessions: [], permissions: permissions)
    let visible = approvalFence?.withLock({ $0 }) == true
      ? registry.revalidateMetadata(metadata.sessions, for: peerID) : []
    guard !visible.isEmpty else {
      return (send(reply.setting("result", to: fallback.jsonValue)), (fallback, nil))
    }
    let result = metadataResult(tool: metadata.tool, peerID: peerID, sessions: visible, permissions: permissions)
    let sessionID = metadata.tool == "sessions_status" ? visible.first?.id : nil
    let frame = reply.setting("result", to: result.jsonValue)
    guard let server else { return (send(frame), (result, sessionID)) }
    guard let approvalFence, let validateGrants = registry.metadataValidationFence(for: visible) else {
      return (send(reply.setting("result", to: fallback.jsonValue)), (fallback, nil))
    }

    // The socket holds its stop lock while invoking this fence and writing byte zero.
    let sent = server.send(
      Data(frame.compactText.utf8), to: peerID,
      firstWriteFence: { write in
        approvalFence.withLockUnchecked { approved in approved ? validateGrants(write) : nil }
      },
      fallbackDenialFrame: Data(reply.setting("result", to: fallback.jsonValue).compactText.utf8)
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
