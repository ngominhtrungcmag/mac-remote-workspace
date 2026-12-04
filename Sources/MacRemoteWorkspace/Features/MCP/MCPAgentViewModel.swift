import AppCore
import Foundation
import Observation
import os

@MainActor
@Observable
final class MCPAgentViewModel {
  static let enabledKey = "mrw.mcp.enabled"
  static let allowRDPInputKey = "MacRemoteWorkspace.mcp.allowRDPInput"
  typealias Approval = MCPApprovalQueue<MCPApprovalPrompt>.Entry

  struct ClientStatus: Identifiable, Sendable {
    let client: MCPAgentClient
    let status: MCPClientConfigEditor.Status
    var id: String { client.id }
  }

  struct ConfigReview: Identifiable, Sendable {
    let id = UUID()
    let client: MCPAgentClient
    let path: String
    let remove: Bool
    let snapshot: MCPClientConfigEditor.FileSnapshot
  }

  struct BatchConfigReview: Identifiable, Sendable {
    let id = UUID()
    let items: [ConfigReview]
    fileprivate let captureErrors: [String]
  }

  private let service: MCPAgentService
  private let defaults: UserDefaults
  private let homeDirectory: String
  private let helperPath: String
  private let helperExistsCheck: (String) -> Bool
  let socketPath: String
  @ObservationIgnored private var subscription: Task<Void, Never>?
  @ObservationIgnored private var actingTimeout: Task<Void, Never>?
  @ObservationIgnored private var noticeTimeout: Task<Void, Never>?
  private(set) var actingSessionID: UUID?
  private var isShuttingDown = false
  private(set) var isChangingService = false
  private(set) var isEnabled = false
  private(set) var snapshot: MCPAgentSnapshot?
  private(set) var detectedClients: [ClientStatus] = []
  private(set) var isCheckingClients = false
  private(set) var isEditingConfig = false
  private(set) var configReview: ConfigReview?
  private(set) var configError: String?
  private(set) var batchConfigReview: BatchConfigReview?
  private(set) var configNotice: String?

  var helperExists: Bool { helperExistsCheck(helperPath) }
  var jsonConfigSnippet: String { MCPClientConfigEditor.jsonSnippet(command: helperPath) }
  var tomlConfigSnippet: String { MCPClientConfigEditor.tomlSnippet(command: helperPath) }
  var claudeCodeCommandSnippet: String { MCPClientConfigEditor.claudeCodeCLICommand(command: helperPath) }
  var helperPathSnippet: String { helperPath }

  var installableDetectedClients: [MCPAgentClient] {
    detectedClients.compactMap { entry in
      switch entry.status {
      case .detected, .outdated: entry.client
      default: nil
      }
    }
  }

  var isListening: Bool { snapshot?.isListening ?? false }
  var listenError: String? { snapshot?.listenError }
  var isStopped: Bool { snapshot?.permissions.isEmergencyStopped ?? false }
  var connectedClients: [MCPConnectedPeerSummary] { snapshot?.connectedPeers ?? [] }
  var pendingApprovals: [Approval] { snapshot?.pendingApproval.map { [$0] } ?? [] }
  private var approvalPresenters: [(id: UUID, isEligible: Bool, isKey: Bool)] = []

  func updateApprovalPresenter(id: UUID, isEligible: Bool, isKey: Bool) {
    let presenter = (id: id, isEligible: isEligible, isKey: isKey)
    if let index = approvalPresenters.firstIndex(where: { $0.id == id }) {
      guard approvalPresenters[index] != presenter else { return }
      approvalPresenters[index] = presenter
    } else {
      approvalPresenters.append(presenter)
    }
  }

  func unmountApprovalPresenter(_ id: UUID) {
    approvalPresenters.removeAll { $0.id == id }
  }

  func approval(for presenter: UUID) -> Approval? {
    let selected = approvalPresenters.first { $0.isEligible && $0.isKey }
      ?? approvalPresenters.first { $0.isEligible }
    return selected?.id == presenter ? pendingApprovals.first : nil
  }

  var allowsSSHProposals: Bool { snapshot?.permissions.allowSSHPropose ?? false }
  var allowsRDPSnapshots: Bool { snapshot?.permissions.allowRDPSnapshot ?? false }

  var allowsRDPInput: Bool { snapshot?.permissions.allowRDPInput ?? false }
  var activeRDPLeases: [MCPRDPLeaseSummary] { snapshot?.activeRDPLeases ?? [] }

  func activeRDPLease(for sessionID: UUID) -> MCPRDPLeaseSummary? {
    activeRDPLeases.first { $0.sessionID == sessionID }
  }

  func takeControl(sessionID: UUID) async {
    await service.takeControl(sessionID: sessionID)
  }

  func takeControl(sessionID: UUID, transportID: UUID, matchingFence fence: UInt64) async {
    await service.takeControl(sessionID: sessionID, transportID: transportID, matchingFence: fence)
  }

  func takeControl(sessionID: UUID, matchingLeaseID leaseID: UUID) async {
    await service.takeControl(sessionID: sessionID, matchingLeaseID: leaseID)
  }

  func setSSHProposalsEnabled(_ enabled: Bool) async {
    await service.setSSHProposalsEnabled(enabled)
  }

  func setRDPSnapshotsEnabled(_ enabled: Bool) async {
    if !enabled { defaults.set(false, forKey: Self.allowRDPInputKey) }
    await service.setRDPSnapshotsEnabled(enabled)
  }

  func setRDPInputEnabled(_ enabled: Bool) async {
    defaults.set(enabled, forKey: Self.allowRDPInputKey)
    await service.setRDPInputEnabled(enabled)
  }

  func pendingProposal(sessionID: UUID, epoch: UUID) -> MCPSSHProposal? {
    snapshot?.pendingSSHProposals.first { $0.sessionID == sessionID && $0.epoch == epoch }
  }

  func approveProposal(_ proposal: MCPSSHProposal, session: SSHSessionViewModel) async -> MCPSSHProposalSendResult {
    guard let send = session.prepareApprovedProposalSend(sessionID: proposal.sessionID, expectedEpoch: proposal.epoch) else {
      await service.rejectSSHProposal(proposal)
      return .cancelled
    }
    return await service.approveSSHProposal(proposal, send: send)
  }

  func rejectProposal(_ proposal: MCPSSHProposal) async {
    await service.rejectSSHProposal(proposal)
  }

  var activeGrants: [MCPSessionGrant] { snapshot?.grants ?? [] }
  var recentActivity: [MCPActivityEntry] { snapshot?.activity ?? [] }
  var sessions: [MCPLiveSessionRecord] { snapshot?.sessions ?? [] }

  init(
    service: MCPAgentService, defaults: UserDefaults = .standard,
    socketPath: String = MCPAgentService.defaultSocketPath, homeDirectory: String = NSHomeDirectory(),
    helperPath: String = Bundle.main.executableURL?.deletingLastPathComponent().appendingPathComponent("mrw-mcp").path ?? "",
    helperExistsCheck: @escaping (String) -> Bool = { FileManager.default.isExecutableFile(atPath: $0) }
  ) {
    self.service = service
    self.defaults = defaults
    self.socketPath = socketPath
    self.homeDirectory = homeDirectory
    self.helperPath = helperPath
    self.helperExistsCheck = helperExistsCheck
    isEnabled = defaults.bool(forKey: Self.enabledKey)
    subscription = Task { [weak self, service] in
      for await snapshot in await service.onSnapshotChange {
        guard let self, !Task.isCancelled else { return }
        self.updateActing(from: snapshot)
        self.snapshot = snapshot
      }
    }
  }

  deinit {
    subscription?.cancel()
    actingTimeout?.cancel()
    noticeTimeout?.cancel()
  }

  func isActing(sessionID: UUID) -> Bool { actingSessionID == sessionID }

  private func updateActing(from incoming: MCPAgentSnapshot) {
    guard incoming.isEnabled, !incoming.permissions.isEmergencyStopped,
      let sessionID = incoming.lastActingSessionID,
      incoming.grants.contains(where: { $0.sessionID == sessionID }),
      let time = incoming.lastActingAt else {
      actingTimeout?.cancel()
      actingSessionID = nil
      return
    }
    guard snapshot?.lastActingAt.map({ time > $0 }) ?? true else { return }
    actingTimeout?.cancel()
    let remaining = 8 - Date().timeIntervalSince(time)
    guard remaining > 0, remaining <= 8 else {
      actingSessionID = nil
      return
    }
    actingSessionID = sessionID
    actingTimeout = Task { [weak self] in
      do {
        try await Task.sleep(for: .seconds(remaining))
        self?.actingSessionID = nil
      } catch {}
    }
  }

  func showConfigNotice(_ notice: String) {
    noticeTimeout?.cancel()
    configNotice = notice
    noticeTimeout = Task { [weak self] in
      do {
        try await Task.sleep(for: .seconds(6))
        self?.configNotice = nil
      } catch {}
    }
  }

  func launch() async {
    guard isEnabled else { return }
    await setEnabled(true)
  }

  func shutdown() async {
    isShuttingDown = true
    subscription?.cancel()
    subscription = nil
    configReview = nil
    batchConfigReview = nil
    actingTimeout?.cancel()
    actingSessionID = nil
    noticeTimeout?.cancel()
    configNotice = nil
    await service.shutdown()
    snapshot = nil
    isEnabled = false
  }

  func setEnabled(_ enabled: Bool) async {
    guard !isShuttingDown, !isChangingService else { return }
    isChangingService = true
    defer { isChangingService = false }
    isEnabled = enabled
    defaults.set(enabled, forKey: Self.enabledKey)
    if enabled {
      var permissions = await service.snapshot().permissions
      permissions.isEnabled = true
      permissions.allowRDPInput = permissions.allowRDPSnapshot && defaults.bool(forKey: Self.allowRDPInputKey)
      await service.updatePermissions(permissions)
    } else {
      await service.setEnabled(false)
    }
  }

  func approveConnection(_ id: UUID) async { await service.resolveApproval(id: id, allow: true) }
  func denyConnection(_ id: UUID) async { await service.resolveApproval(id: id, allow: false) }

  func grantSessionAccess(
    peerID: UUID, sessionID: UUID, expectedEpoch: UUID, capabilities: Set<MCPCapability>,
    allowProductionOverride: Bool = false
  ) async throws {
    _ = try await service.grantSession(
      peerID: peerID, sessionID: sessionID, expectedEpoch: expectedEpoch, capabilities: capabilities,
      durationSeconds: 900, allowProductionOverride: allowProductionOverride
    )
  }

  func revokeGrant(grantID: UUID) async { await service.revokeGrant(grantID: grantID) }
  func stopSharing(sessionID: UUID) async { await service.revokeGrants(sessionID: sessionID) }
  func disconnectPeer(peerID: UUID) async { await service.disconnectPeer(peerID) }

  func stopAllAgents() async {
    guard !isShuttingDown, !isChangingService else { return }
    isChangingService = true
    defer { isChangingService = false }
    await service.stopAgents()
  }

  func resumeAgents() async {
    guard !isShuttingDown, !isChangingService, isEnabled else { return }
    await service.resumeAfterEmergencyStop()
  }

  func clearActivity() async { await service.clearActivity() }

  func refreshClients() async {
    guard !isCheckingClients else { return }
    isCheckingClients = true
    defer { isCheckingClients = false }
    detectedClients = await Task.detached(priority: .utility) { [helperPath, homeDirectory] in
      MCPAgentClient.all.map {
        ClientStatus(client: $0, status: MCPClientConfigEditor.status(of: $0, command: helperPath, homeDirectory: homeDirectory))
      }
    }.value
  }

  static func displayProgramPath(_ path: String) -> String {
    String(String.UnicodeScalarView(path.unicodeScalars.map {
      switch $0.properties.generalCategory {
      case .control, .format, .lineSeparator, .paragraphSeparator: "�"
      default: $0
      }
    }))
  }

  func configSnippet(for client: MCPAgentClient) -> String {
    MCPClientConfigEditor.snippet(for: client, command: helperPath)
  }

  func prepareConfigEdit(_ client: MCPAgentClient, remove: Bool) async {
    guard !isShuttingDown, !isEditingConfig, configReview == nil, batchConfigReview == nil,
      remove || helperExists,
      let path = client.configPath(homeDirectory: homeDirectory) else { return }
    isEditingConfig = true
    defer { isEditingConfig = false }
    configError = nil
    do {
      let snapshot = try await Task.detached(priority: .utility) { [homeDirectory] in
        try MCPClientConfigEditor.captureSnapshot(for: client, homeDirectory: homeDirectory)
      }.value
      guard !Task.isCancelled, !isShuttingDown else { return }
      configReview = ConfigReview(client: client, path: path, remove: remove, snapshot: snapshot)
    } catch {
      configError = error.localizedDescription
    }
  }

  func cancelConfigEdit() { configReview = nil }

  func confirmConfigEdit(_ review: ConfigReview) async {
    guard !isShuttingDown, !isEditingConfig, configReview?.id == review.id else { return }
    configReview = nil
    guard review.remove || helperExists else { return }
    isEditingConfig = true
    defer { isEditingConfig = false }
    do {
      try await Task.detached(priority: .utility) { [helperPath, homeDirectory] in
        if review.remove {
          try MCPClientConfigEditor.uninstall(review.client, expectedSnapshot: review.snapshot, homeDirectory: homeDirectory)
        } else {
          try MCPClientConfigEditor.install(review.client, command: helperPath, expectedSnapshot: review.snapshot,
                                           homeDirectory: homeDirectory)
        }
      }.value
    } catch {
      configError = error.localizedDescription
    }
    await refreshClients()
  }

  func prepareBatchConfigEdit() async {
    guard !isShuttingDown, !isEditingConfig, configReview == nil, batchConfigReview == nil, helperExists else { return }
    let clients = installableDetectedClients
    guard !clients.isEmpty else { return }
    isEditingConfig = true
    defer { isEditingConfig = false }
    configError = nil
    let review = await Task.detached(priority: .utility) { [homeDirectory] in
      var items: [ConfigReview] = []
      var errors: [String] = []
      for client in clients {
        guard let path = client.configPath(homeDirectory: homeDirectory) else { continue }
        do {
          let snapshot = try MCPClientConfigEditor.captureSnapshot(for: client, homeDirectory: homeDirectory)
          items.append(ConfigReview(client: client, path: path, remove: false, snapshot: snapshot))
        } catch {
          errors.append("\(client.name): \(error.localizedDescription)")
        }
      }
      return BatchConfigReview(items: items, captureErrors: errors)
    }.value
    guard !isShuttingDown, !Task.isCancelled else { return }
    configError = review.captureErrors.isEmpty ? nil : review.captureErrors.joined(separator: "\n")
    if !review.items.isEmpty { batchConfigReview = review }
  }

  func cancelBatchConfigEdit() { batchConfigReview = nil }

  func confirmBatchConfigEdit(_ review: BatchConfigReview) async {
    guard !isShuttingDown, !isEditingConfig, let pending = batchConfigReview, pending.id == review.id else { return }
    batchConfigReview = nil
    guard helperExists else { return }
    isEditingConfig = true
    defer { isEditingConfig = false }
    let (installed, errors) = await Task.detached(priority: .utility) { [helperPath, homeDirectory] in
      var installed: [String] = []
      var errors = pending.captureErrors
      for item in pending.items {
        do {
          try MCPClientConfigEditor.install(item.client, command: helperPath, expectedSnapshot: item.snapshot,
                                           homeDirectory: homeDirectory)
          installed.append(item.client.name)
        } catch {
          errors.append("\(item.client.name): \(error.localizedDescription)")
        }
      }
      return (installed, errors)
    }.value
    guard !isShuttingDown else { return }
    configError = errors.isEmpty ? nil : errors.joined(separator: "\n")
    await refreshClients()
    guard !isShuttingDown, !installed.isEmpty else { return }
    showConfigNotice(AppLocalization.format("Added or updated configuration for %@.", ListFormatter.localizedString(byJoining: installed)))
  }
}

/// Serializes registry updates so an older connection state cannot restore sharing after disconnect.
@MainActor
@Observable
final class MCPLiveSessionRegistration {
  private let registry: MCPLiveSessionRegistry
  private let service: MCPAgentService?
  private let protocolKind: MCPLiveSessionProtocol
  private let environment: HostEnvironment
  private var state: MCPLiveSessionState?
  private var isViewOnly: Bool?
  private var generation = UUID()
  private(set) var id: UUID?
  private(set) var currentEpoch: UUID?
  @ObservationIgnored private(set) var epochIsLive: OSAllocatedUnfairLock<Bool>?
  @ObservationIgnored private var update: Task<UUID, Never>?

  init(registry: MCPLiveSessionRegistry, protocolKind: MCPLiveSessionProtocol, environment: HostEnvironment,
       service: MCPAgentService? = nil) {
    self.registry = registry
    self.service = service
    self.protocolKind = protocolKind
    self.environment = environment
  }

  func updateState(_ state: MCPLiveSessionState, isViewOnly: Bool = false, rdpSession: NativeRdpSession? = nil) {
    if self.state == state {
      guard state == .connected, self.isViewOnly != isViewOnly, let previous = update else { return }
      self.isViewOnly = isViewOnly
      update = Task { [registry, service] in
        let id = await previous.value
        if let service {
          await service.updateSessionViewOnly(sessionID: id, isViewOnly: isViewOnly)
        } else {
          await registry.updateViewOnly(sessionID: id, isViewOnly: isViewOnly)
        }
        return id
      }
      return
    }
    guard update != nil || state != .disconnected else { return }
    invalidateEpoch()
    self.state = state
    self.isViewOnly = isViewOnly
    generation = UUID()
    let epoch = UUID()
    let live = state == .connected ? OSAllocatedUnfairLock(initialState: true) : nil
    epochIsLive = live
    update = Task { [weak self, previous = update, registry, protocolKind, environment, generation] in
      let id: UUID
      if let previous {
        id = await previous.value
      } else {
        id = await registry.register(protocolKind: protocolKind, environmentTag: environment.rawValue,
                                     isViewOnly: isViewOnly).id
      }
      await registry.updateState(sessionID: id, state: state, newEpoch: epoch,
                                 rdpSession: rdpSession, epochIsLive: live, isViewOnly: isViewOnly)
      if let self, self.generation == generation {
        self.id = id
        if state == .connected {
          self.currentEpoch = epoch
        }
      }
      return id
    }
  }

  private func invalidateEpoch() {
    epochIsLive?.withLock { $0 = false }
    epochIsLive = nil
    currentEpoch = nil
  }

  func close() {
    invalidateEpoch()
    guard let update else { return }
    generation = UUID()
    id = nil
    state = nil
    isViewOnly = nil
    self.update = nil
    Task { [registry] in await registry.unregister(sessionID: update.value) }
  }

  isolated deinit { close() }
}
