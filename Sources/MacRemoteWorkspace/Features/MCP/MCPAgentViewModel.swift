import AppCore
import Foundation
import Observation
import os

@MainActor
@Observable
final class MCPAgentViewModel {
  static let enabledKey = "mrw.mcp.enabled"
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

  private let service: MCPAgentService
  private let defaults: UserDefaults
  private let homeDirectory: String
  private let helperPath: String
  let socketPath: String
  @ObservationIgnored private var subscription: Task<Void, Never>?
  private var isShuttingDown = false
  private(set) var isChangingService = false
  private(set) var isEnabled = false
  private(set) var snapshot: MCPAgentSnapshot?
  private(set) var detectedClients: [ClientStatus] = []
  private(set) var isCheckingClients = false
  private(set) var isEditingConfig = false
  private(set) var configReview: ConfigReview?
  private(set) var configError: String?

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

  func setSSHProposalsEnabled(_ enabled: Bool) async {
    await service.setSSHProposalsEnabled(enabled)
  }

  func setRDPSnapshotsEnabled(_ enabled: Bool) async {
    await service.setRDPSnapshotsEnabled(enabled)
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
    helperPath: String = Bundle.main.executableURL?.deletingLastPathComponent().appendingPathComponent("mrw-mcp").path ?? ""
  ) {
    self.service = service
    self.defaults = defaults
    self.socketPath = socketPath
    self.homeDirectory = homeDirectory
    self.helperPath = helperPath
    isEnabled = defaults.bool(forKey: Self.enabledKey)
    subscription = Task { [weak self, service] in
      for await snapshot in await service.onSnapshotChange {
        guard let self, !Task.isCancelled else { return }
        self.snapshot = snapshot
      }
    }
  }

  deinit { subscription?.cancel() }

  func launch() async {
    guard isEnabled else { return }
    await setEnabled(true)
  }

  func shutdown() async {
    isShuttingDown = true
    subscription?.cancel()
    subscription = nil
    configReview = nil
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
    await service.setEnabled(enabled)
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
    guard !isShuttingDown, !isEditingConfig, configReview == nil,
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
}

/// Serializes registry updates so an older connection state cannot restore sharing after disconnect.
@MainActor
@Observable
final class MCPLiveSessionRegistration {
  private let registry: MCPLiveSessionRegistry
  private let protocolKind: MCPLiveSessionProtocol
  private let environment: HostEnvironment
  private var state: MCPLiveSessionState?
  private var generation = UUID()
  private(set) var id: UUID?
  private(set) var currentEpoch: UUID?
  @ObservationIgnored private(set) var epochIsLive: OSAllocatedUnfairLock<Bool>?
  @ObservationIgnored private var update: Task<UUID, Never>?

  init(registry: MCPLiveSessionRegistry, protocolKind: MCPLiveSessionProtocol, environment: HostEnvironment) {
    self.registry = registry
    self.protocolKind = protocolKind
    self.environment = environment
  }

  func updateState(_ state: MCPLiveSessionState, isViewOnly: Bool = false, rdpSession: NativeRdpSession? = nil) {
    guard self.state != state else { return }
    guard update != nil || state != .disconnected else { return }
    invalidateEpoch()
    self.state = state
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
    self.update = nil
    Task { [registry] in await registry.unregister(sessionID: update.value) }
  }

  isolated deinit { close() }
}
