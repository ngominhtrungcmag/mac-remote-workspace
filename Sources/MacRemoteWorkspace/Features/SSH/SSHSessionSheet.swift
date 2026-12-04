import AppCore
import SwiftUI

/// Sheet providing interactive terminal view, honest connection state, host trust verification dialogs, and lifecycle controls.
struct SSHSessionSheet: View {
  @State private var viewModel: SSHSessionViewModel?
  private let credentialRepositoryProvider: (() throws -> SQLiteHostRepository)?
  private let snippetRepositoryProvider: (() throws -> any CommandSnippetRepository)?
  private let host: HostRecord
  private let group: HostGroupRecord?
  private let embedded: Bool
  private let isFocused: Bool
  private let connectOnOpenToken: Int
  private let pinnedSettings: SSHConnectionSettings?
  private let onRunningChange: ((Bool) -> Void)?
  private let onLiveChange: ((Bool) -> Void)?
  private let onActiveChange: ((Bool) -> Void)?
  private let onEndpointChange: ((String) -> Void)?
  private let onRequestPaneFocus: (() -> Void)?
  private let onFilesChange: ((SFTPBrowserViewModel?) -> Void)?
  private let transferQueue: SFTPTransferQueue?

  init(
    host: HostRecord,
    group: HostGroupRecord? = nil,
    embedded: Bool = false,
    isFocused: Bool = true,
    connectOnOpen: Bool = false,
    connectOnOpenToken: Int? = nil,
    pinnedSettings: SSHConnectionSettings? = nil,
    onEndpointChange: ((String) -> Void)? = nil,
    onRequestPaneFocus: (() -> Void)? = nil,
    onFilesChange: ((SFTPBrowserViewModel?) -> Void)? = nil,
    transferQueue: SFTPTransferQueue? = nil,
    onLiveChange: ((Bool) -> Void)? = nil,
    onActiveChange: ((Bool) -> Void)? = nil,
    onRunningChange: ((Bool) -> Void)? = nil,
    credentialRepositoryProvider: (() throws -> SQLiteHostRepository)? = SQLiteHostRepository.openApplicationRepository,
    snippetRepositoryProvider: (() throws -> any CommandSnippetRepository)? = { try SQLiteHostRepository.openApplicationRepository() }
  ) {
    self.credentialRepositoryProvider = credentialRepositoryProvider
    self.snippetRepositoryProvider = snippetRepositoryProvider
    self.embedded = embedded
    self.isFocused = isFocused
    self.pinnedSettings = pinnedSettings
    self.connectOnOpenToken = connectOnOpenToken ?? (connectOnOpen ? 1 : 0)
    self.onRunningChange = onRunningChange
    self.onEndpointChange = onEndpointChange
    self.onRequestPaneFocus = onRequestPaneFocus
    self.onFilesChange = onFilesChange
    self.transferQueue = transferQueue
    self.onLiveChange = onLiveChange
    self.onActiveChange = onActiveChange
    self.group = group?.id == host.groupID ? group : nil
    self.host = host
  }

  var body: some View {
    Group {
      if let viewModel {
        SSHSessionContent(
          viewModel: viewModel,
          group: group,
          embedded: embedded,
          isFocused: isFocused,
          connectOnOpenToken: connectOnOpenToken,
          pinnedSettings: pinnedSettings,
          onRunningChange: onRunningChange,
          onLiveChange: onLiveChange,
          onActiveChange: onActiveChange,
          onEndpointChange: onEndpointChange,
          onRequestPaneFocus: onRequestPaneFocus,
          onFilesChange: onFilesChange,
          transferQueue: transferQueue,
          credentialRepositoryProvider: credentialRepositoryProvider,
          snippetRepositoryProvider: snippetRepositoryProvider
        )
      } else {
        ProgressView()
      }
    }
    .frame(minWidth: embedded ? 260 : 700, minHeight: embedded ? 200 : 540)
    .task {
      if viewModel == nil {
        viewModel = SSHSessionViewModel(host: host)
      }
    }
  }
}

private struct SSHSessionContent: View {
  @Environment(\.dismiss) private var dismiss
  @Environment(\.appServices) private var services
  @Bindable var viewModel: SSHSessionViewModel
  let group: HostGroupRecord?
  let embedded: Bool
  let isFocused: Bool
  let connectOnOpenToken: Int
  let pinnedSettings: SSHConnectionSettings?
  @State private var didPrepareConnection = false
  @State private var openLifecycle = SSHSessionOpenLifecycle()
  @State private var savedSettingsAllowAutoConnect: Bool?
  @State private var presetLoadFailed = false
  private var canAutoConnect: Bool {
    !presetLoadFailed && (savedSettingsAllowAutoConnect ?? false)
  }
  let onRunningChange: ((Bool) -> Void)?
  let onLiveChange: ((Bool) -> Void)?
  let onActiveChange: ((Bool) -> Void)?
  let onEndpointChange: ((String) -> Void)?
  let onRequestPaneFocus: (() -> Void)?
  let onFilesChange: ((SFTPBrowserViewModel?) -> Void)?
  let transferQueue: SFTPTransferQueue?

  @State private var form = SSHConnectionFormState()
  @FocusState private var searchFocused: Bool
  @State private var confirmingRotation = false
  @State private var localPortString = "5432"
  @State private var showsTunnels = false
  @State private var tunnelRemoteHost = "127.0.0.1"
  @State private var tunnelRemotePortString = "5432"
  @State private var tunnelValidationError: String?
  @State private var isDiagnosingConnection = false
  @State private var diagnosticsReport: SSHConnectionDiagnosticReport?
  let credentialRepositoryProvider: (() throws -> SQLiteHostRepository)?
  let snippetRepositoryProvider: (() throws -> any CommandSnippetRepository)?
  @State private var snippetRepository: (any CommandSnippetRepository)?
  @State private var isShowingCommandSnippets = false
  @State private var isShowingAI = false
  @State private var aiDiagnosticContext: String?
  @State private var aiSidebarWidth: CGFloat = 380
  @State private var aiSessionID = UUID().uuidString
  @State private var snippetStorageError: String?
  @State private var showConnectionSettings = false
  @State private var confirmClose = false
  @State private var terminalFocusRequest = 0
  @State private var isShowingFiles = false
  @State private var filesModel: SFTPBrowserViewModel?
  @State private var connectedSettings: SSHConnectionSettings?

  private var endpoint: String {
    let user = form.username.trimmingCharacters(in: .whitespacesAndNewlines)
    let address = viewModel.host.address
    let host = address.contains(":") ? "[\(address)]" : address
    return "\(user.isEmpty ? "" : "\(user)@")\(host):\(form.portString)"
  }

  private var parsedPort: Int? {
    guard let port = Int(form.portString), (1...65535).contains(port) else {
      return nil
    }
    return port
  }

  private var isPortValid: Bool {
    parsedPort != nil
  }

  private var parsedJumpPort: Int? {
    guard let port = Int(form.jumpPortString), (1...65535).contains(port) else { return nil }
    return port
  }

  private var isUsernameValid: Bool {
    let trimmed = form.username.trimmingCharacters(in: .whitespacesAndNewlines)
    return !trimmed.isEmpty && !trimmed.hasPrefix("-")
  }

  var body: some View {
    if embedded {
      sessionContent
    } else {
      NavigationStack {
        sessionContent
          .navigationTitle(AppLocalization.format("SSH: %1$@", String(describing: viewModel.host.displayName)))
          .interactiveDismissDisabled(isRunning)
          .confirmationDialog(AppLocalization.string("Disconnect and close?"), isPresented: $confirmClose) {
            Button(AppLocalization.string("Disconnect and Close"), role: .destructive) {
              viewModel.disconnect()
              dismiss()
            }
            Button(AppLocalization.string("Keep Session"), role: .cancel) {}
          } message: {
            Text(AppLocalization.format("The running SSH session to %1$@ will end.", String(describing: viewModel.host.displayName)))
          }
          .toolbar {
            ToolbarItem(placement: .cancellationAction) {
              Button(AppLocalization.string("Close")) {
                if isRunning { confirmClose = true } else { dismiss() }
              }
            }
            ToolbarItem(placement: .primaryAction) { HStack { aiButton; snippetsButton } }
          }
      }
    }
  }

  private var aiButton: some View {
    Button(AppLocalization.string("AI assistant"), systemImage: "sparkles") { isShowingAI.toggle() }
  }

  private var snippetsButton: some View {
    Button(AppLocalization.string("Snippets"), systemImage: "text.alignleft", action: openCommandSnippets)
      .help(AppLocalization.string("Manage host and group command snippets"))
      .accessibilityLabel(AppLocalization.format("Command snippets for %1$@", String(describing: viewModel.host.displayName)))
      .disabled(isShowingCommandSnippets)
  }

  @State private var proposalSendFailed = false
  @State private var proposalSendFailureMessage = ""

  private var sessionContent: some View {
      VStack(spacing: 0) {
        SessionStatusBar(viewModel: viewModel, endpoint: endpoint, isAuthRejectionOutput: isAuthRejectionOutput) {
          if !showConnectionSettings && !shouldShowConnectionForm {
            Button(AppLocalization.string("Edit")) { showConnectionSettings = true }
          }
          connectActionButton
          if transferQueue != nil {
            Toggle(isOn: $isShowingFiles) {
              Label(AppLocalization.string("Files"), systemImage: "folder")
            }
            .toggleStyle(.button)
            .keyboardShortcut(isFocused ? KeyboardShortcut("f", modifiers: [.command, .option]) : nil)
            .disabled(filesModel == nil && !viewModel.isAuthenticated)
          }
        }
        Divider()

        // Environment warning banner
        if viewModel.host.environment == .production {
          productionWarningBanner
        }

        if showConnectionSettings || shouldShowConnectionForm {
          ViewThatFits(in: .vertical) {
            connectionForm
            ScrollView {
              connectionForm
            }
            .frame(maxHeight: 280)
          }
          Divider()
        }
        if isDiagnosingConnection || diagnosticsReport != nil {
          SSHConnectionDiagnosticsPanel(isRunning: isDiagnosingConnection, report: diagnosticsReport, onExplainWithAI: { report in
            aiDiagnosticContext = report.aiSummaryText(fallbackHost: viewModel.host.address, fallbackPort: parsedPort)
            isShowingAI = true
          })
        }

        if let id = viewModel.mcpRegistration.id, isRunning {
          let model = AppLifecycle.shared.mcpAgentViewModel
          MCPSessionStatusBadge(model: model, sessionID: id)
            .padding(.horizontal, 12)
          if let epoch = viewModel.mcpRegistration.currentEpoch,
             let proposal = model.pendingProposal(sessionID: id, epoch: epoch) {
            MCPSSHProposalBannerView(proposal: proposal, host: viewModel.host) {
              let result = await model.approveProposal(proposal, session: viewModel)
              switch result {
              case .unfinishedLine:
                proposalSendFailureMessage = AppLocalization.string(
                  "Press Enter or Ctrl-C before sending a proposed SSH command."
                )
              case .partialWriteDisconnected:
                proposalSendFailureMessage = AppLocalization.string(
                  "SSH disconnected because the approved command could only be sent partially."
                )
              case .cancelled, .failed:
                proposalSendFailureMessage = AppLocalization.string("SSH proposal send could not be completed")
              case .sent:
                break
              }
              proposalSendFailed = result != .sent
            } reject: {
              await model.rejectProposal(proposal)
            }
            .id(proposal.id)
          }
        }

        if isRunning || !viewModel.localTunnels.isEmpty {
          DisclosureGroup(isExpanded: $showsTunnels) {
            TunnelPanelView(viewModel: viewModel, isRunning: isRunning, localPortString: $localPortString, tunnelRemoteHost: $tunnelRemoteHost, tunnelRemotePortString: $tunnelRemotePortString, tunnelValidationError: $tunnelValidationError)
          } label: {
            Text(AppLocalization.string("SSH Tunnels"))
          }
          .padding(.horizontal, 12)
          .padding(.vertical, 6)
          Divider()
        }

        // Main content area: host trust challenge, host key mismatch, or terminal
        HStack(spacing: 0) {
          workspaceContent
          if isShowingAI {
            AISidebarResizeDivider(width: $aiSidebarWidth)
            AIAssistantPanelView(targetName: viewModel.host.displayName, sessionID: isRunning ? aiSessionID : nil, host: viewModel.host, terminalContextProvider: { viewModel.terminalOutput }, diagnosticContext: aiDiagnosticContext, onClose: { isShowingAI = false; aiDiagnosticContext = nil }, send: { text in
              guard isRunning else { return }
              viewModel.send(text)
            }).frame(width: aiSidebarWidth)
          }
        }
        Divider()

        if embedded { HStack { aiButton; snippetsButton }.padding(10) }
      }
      .alert(proposalSendFailureMessage, isPresented: $proposalSendFailed) {
        Button(AppLocalization.string("OK"), role: .cancel) {}
      }
      .onChange(of: viewModel.isSearchPresented) { _, presented in
        searchFocused = presented
      }
      .onChange(of: isShowingFiles) { _, showFiles in
        if showFiles { prepareFiles() }
        else {
          onRequestPaneFocus?()
          viewModel.closeSearch()
          terminalFocusRequest += 1
        }
      }
      .onReceive(NotificationCenter.default.publisher(for: NSApplication.willTerminateNotification)) { _ in
        viewModel.terminateSync()
      }
      .onChange(of: endpoint, initial: true) { _, value in onEndpointChange?(value) }
      .onChange(of: viewModel.isAuthenticated, initial: true) { _, authenticated in
        onRunningChange?(authenticated)
      }
      .onChange(of: viewModel.status) { _, _ in
        let running = isRunning
        aiSessionID = UUID().uuidString
        if running { showConnectionSettings = false }
        onLiveChange?(viewModel.hasLiveSession)
        onActiveChange?(isActiveAttempt)
      }
      .onChange(of: viewModel.newlySavedCredential) { _, newRecord in
        if let newRecord {
          loadCredentialRefs()
          form.selectedCredentialID = newRecord.id
        }
      }
      .onDisappear {
        form.password = ""
        viewModel.disconnect()
        filesModel?.disconnect()
        viewModel.mcpRegistration.close()
        closeSnippetRepository()
      }
      .sheet(isPresented: $isShowingCommandSnippets, onDismiss: closeSnippetRepository) {
        if let repository = snippetRepository {
          CommandSnippetsSheet(
            host: viewModel.host,
            group: group,
            repository: repository,
            isSessionActive: { isSessionRunning },
            sendToSession: { viewModel.send($0) }
          )
        } else {
          ContentUnavailableView(
            AppLocalization.string("Snippets unavailable"),
            systemImage: "exclamationmark.triangle",
            description: Text(AppLocalization.string("The local snippet database could not be opened."))
          )
          .frame(minWidth: 480, minHeight: 240)
        }
      }
      .alert(AppLocalization.string("Command snippets unavailable"), isPresented: snippetStorageErrorPresented) {
        Button(AppLocalization.string("OK"), role: .cancel) { snippetStorageError = nil }
      } message: {
        Text(snippetStorageError ?? AppLocalization.string("The snippet store could not be opened."))
      }
      .onChange(of: form.portString) { _, _ in
        diagnosticsReport = nil
      }
      .onChange(of: form.proxyJumpEnabled) { _, _ in
        diagnosticsReport = nil
      }
      .onChange(of: form.jumpHost) { _, _ in
        diagnosticsReport = nil
      }
      .onChange(of: form.jumpPortString) { _, _ in
        diagnosticsReport = nil
      }
      .onChange(of: form.authenticationMode) { _, newMode in
        form.validationError = nil
        if newMode == .keychainCredential && form.credentialRefs.isEmpty {
          loadCredentialRefs()
        }
      }
      .task(id: connectOnOpenToken) {
        if !didPrepareConnection {
          didPrepareConnection = true
          applyPreset()
          loadCredentialRefs()
        }
        if openLifecycle.consume(requestToken: connectOnOpenToken, status: viewModel.status), canAutoConnect,
           (form.authenticationMode != .keychainCredential || form.credentialRefs.contains(where: { $0.id == form.selectedCredentialID })) {
          performConnect()
        }
      }
  }

  // MARK: - Subviews

  private var connectionForm: some View {
    ConnectionFormView(form: form, isConnectionConfigurationLocked: isConnectionConfigurationLocked,
      isDiagnosingConnection: isDiagnosingConnection, performDiagnostics: performDiagnostics)
  }

  private var workspaceContent: some View {
    GeometryReader { geometry in
      let sideBySide = geometry.size.width >= 760
      let layout = sideBySide ? AnyLayout(HStackLayout(spacing: 0)) : AnyLayout(VStackLayout(spacing: 0))
      layout {
        mainContentView.frame(maxWidth: .infinity, maxHeight: .infinity)
        if isShowingFiles, let filesModel, let transferQueue {
          SFTPBrowserContent(host: filesModel.host, transferQueue: transferQueue, viewModel: filesModel, embedded: true)
            .overlay(alignment: sideBySide ? .leading : .top) { Divider() }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .frame(
              width: sideBySide ? min(520, geometry.size.width * 0.54) : geometry.size.width,
              height: sideBySide ? geometry.size.height : geometry.size.height * 0.62
            )
            .clipped()
        }
      }
    }
  }

  private func connectionSettings(port: Int, jump: NativeSSHProxyJumpEndpoint?) -> SSHConnectionSettings {
    let auth: SSHConnectionSettings.Auth = switch form.authenticationMode {
    case .password: .password
    case .keychainCredential: .keychainCredential
    case .sshAgent: .sshAgent
    }
    let jumpRoute = jump.map {
      let host = $0.host.contains(":") ? "[\($0.host)]" : $0.host
      return "\($0.username)@\(host):\($0.port)"
    }
    return SSHConnectionSettings(
      username: form.username.trimmingCharacters(in: .whitespacesAndNewlines),
      port: port, auth: auth, credentialID: auth == .keychainCredential ? form.selectedCredentialID : nil,
      keyFilePath: auth == .keychainCredential ? form.credentialKeyFilePath.trimmingCharacters(in: .whitespacesAndNewlines) : "",
      proxyJump: jumpRoute
    )
  }

  private func prepareFiles() {
    guard filesModel == nil, let connectedSettings else { return }
    let services = services
    let model = SFTPBrowserViewModel(host: viewModel.host, trustService: services.hostTrustService,
      repositoryOpener: { try services.makeHostRepositoryConnection() }, initialSettings: connectedSettings)
    filesModel = model
    onFilesChange?(model)
  }

  @ViewBuilder
  private var productionWarningBanner: some View {
    HStack(spacing: 8) {
      Image(systemName: "exclamationmark.triangle.fill")
        .foregroundStyle(.yellow)
      Text(AppLocalization.string("Caution: You are connecting to a PRODUCTION environment host. All remote terminal actions directly affect production systems."))
        .font(.caption)
        .bold()
      Spacer()
    }
    .padding(.horizontal, 12)
    .padding(.vertical, 8)
    .background(Color.yellow.opacity(0.15))
    .overlay(
      Rectangle()
        .frame(height: 1)
        .foregroundStyle(.yellow.opacity(0.3)),
      alignment: .bottom
    )
  }

  @ViewBuilder
  private var connectActionButton: some View {
    if viewModel.status == .idle {
      startButton("Connect")
    } else if case .disconnected(let exitCode) = viewModel.status {
      startButton(exitCode == 255 && isAuthRejectionOutput ? "Retry" : "Reconnect")
    } else if case .failed = viewModel.status {
      startButton("Retry")
    } else if isVerifying || isConnecting || (isRunning && !viewModel.isAuthenticated) {
      Button(AppLocalization.string("Cancel")) { viewModel.disconnect() }
        .buttonStyle(WorkspaceSecondaryButtonStyle())
    } else if isRunning {
      Button(AppLocalization.string("Disconnect")) { viewModel.disconnect() }
        .buttonStyle(WorkspaceSecondaryButtonStyle())
    }
  }

  private func startButton(_ title: String) -> some View {
    Button(AppLocalization.string(title), action: performConnect)
      .buttonStyle(WorkspacePrimaryButtonStyle())
      .keyboardShortcut(isFocused && !isShowingFiles && !isShowingAI && !viewModel.isSearchPresented ? .defaultAction : nil)
      .disabled(isDiagnosingConnection)
  }

  private var isAuthRejectionOutput: Bool {
    viewModel.terminalOutput.localizedCaseInsensitiveContains("Permission denied") ||
    viewModel.terminalOutput.localizedCaseInsensitiveContains("Authentication failed")
  }

  private func performConnect() {
    diagnosticsReport = nil
    guard isUsernameValid else {
      form.validationError = AppLocalization.string("Username is required and cannot start with '-'")
      return
    }
    guard let port = parsedPort else {
      form.validationError = AppLocalization.string("Port must be a valid integer between 1 and 65535")
      return
    }
    let jump: NativeSSHProxyJumpEndpoint?
    if form.proxyJumpEnabled {
      let trimmedJumpHost = form.jumpHost.trimmingCharacters(in: .whitespacesAndNewlines)
      let trimmedJumpUsername = form.jumpUsername.trimmingCharacters(in: .whitespacesAndNewlines)
      guard !trimmedJumpHost.isEmpty else {
        form.validationError = AppLocalization.string("Jump host is required when ProxyJump is enabled.")
        return
      }
      guard !trimmedJumpUsername.isEmpty, !trimmedJumpUsername.hasPrefix("-") else {
        form.validationError = AppLocalization.string("Jump user is required and cannot start with '-'.")
        return
      }
      guard let jumpPort = parsedJumpPort else {
        form.validationError = AppLocalization.string("Jump port must be between 1 and 65535.")
        return
      }
      jump = NativeSSHProxyJumpEndpoint(
        host: trimmedJumpHost,
        port: jumpPort,
        username: trimmedJumpUsername
      )
    } else {
      jump = nil
    }
    form.validationError = nil
    let authenticationChoice: SSHSessionViewModel.AuthenticationChoice
    switch form.authenticationMode {
    case .password:
      guard !form.password.isEmpty else {
        form.validationError = AppLocalization.string("Password cannot be empty")
        return
      }
      let secret = ProtectedSecret(data: Data(form.password.utf8))
      let trimmedLabel = form.passwordCredentialLabel.trimmingCharacters(in: .whitespacesAndNewlines)
      authenticationChoice = .password(
        secret: secret,
        saveToKeychain: form.savePasswordToKeychain,
        label: trimmedLabel.isEmpty ? nil : trimmedLabel
      )
    case .keychainCredential:
      guard let selectedCredentialID = form.selectedCredentialID,
        let record = form.credentialRefs.first(where: { $0.id == selectedCredentialID }) else {
        form.validationError = AppLocalization.string("Choose a saved Keychain credential, or manage credentials in Security → Credentials.")
        return
      }
      let trimmedKeyPath = form.credentialKeyFilePath.trimmingCharacters(in: .whitespacesAndNewlines)
      let identityFileURL: URL? =
        trimmedKeyPath.isEmpty
        ? nil
        : URL(fileURLWithPath: (trimmedKeyPath as NSString).expandingTildeInPath)
      authenticationChoice = .keychainCredential(reference: record, identityFileURL: identityFileURL)
    case .sshAgent:
      authenticationChoice = .sshAgent
    }
    let settings = connectionSettings(port: port, jump: jump)
    if let filesModel, let transferQueue, settings != connectedSettings {
      guard SFTPBrowserSheet.confirmClosing(models: [filesModel], transferQueue: transferQueue) else { return }
      filesModel.disconnect()
      isShowingFiles = false
      self.filesModel = nil
      onFilesChange?(nil)
    }
    connectedSettings = settings
    viewModel.connect(
      username: settings.username,
      port: port,
      knownHostsURL: services.hostTrustService.knownHostsFileURL,
      authentication: authenticationChoice,
      proxyJump: jump
    )
  }

  private func performDiagnostics() {
    let host: String
    let port: Int
    if form.proxyJumpEnabled {
      let trimmedJumpHost = form.jumpHost.trimmingCharacters(in: .whitespacesAndNewlines)
      guard !trimmedJumpHost.isEmpty else {
        form.validationError = AppLocalization.string("Jump host is required when ProxyJump is enabled.")
        return
      }
      guard let jumpPort = parsedJumpPort else {
        form.validationError = AppLocalization.string("Jump port must be between 1 and 65535.")
        return
      }
      host = trimmedJumpHost
      port = jumpPort
    } else {
      guard let targetPort = parsedPort else {
        form.validationError = AppLocalization.string("Port must be a valid integer between 1 and 65535")
        return
      }
      host = viewModel.host.address
      port = targetPort
    }
    form.validationError = nil
    diagnosticsReport = nil
    isDiagnosingConnection = true
    Task {
      let report = await Task.detached(priority: .userInitiated) {
        SSHConnectionDiagnosticProbe.run(host: host, port: port)
      }.value
      diagnosticsReport = report
      isDiagnosingConnection = false
    }
  }

  private var isSessionRunning: Bool {
    if case .running = viewModel.status { return true }
    return false
  }

  private var snippetStorageErrorPresented: Binding<Bool> {
    Binding(
      get: { snippetStorageError != nil },
      set: { if !$0 { snippetStorageError = nil } }
    )
  }

  private func openCommandSnippets() {
    do {
      snippetRepository = try snippetRepositoryProvider?()
      isShowingCommandSnippets = true
    } catch {
      snippetRepository = nil
      snippetStorageError = error.localizedDescription
    }
  }

  private func closeSnippetRepository() {
    snippetRepository = nil
  }

  // MARK: - Credential Metadata (US-005)

  private var shouldShowConnectionForm: Bool {
    if form.validationError != nil { return true }
    if viewModel.status == .idle && (connectOnOpenToken <= 0 || !canAutoConnect ||
      (form.authenticationMode == .keychainCredential && !form.credentialRefs.contains(where: { $0.id == form.selectedCredentialID }))) { return true }
    switch viewModel.status {
    case .failed, .disconnected: return true
    default: return false
    }
  }

  private func applyPreset() {
    let saved: SSHConnectionSettings?
    do {
      saved = try pinnedSettings ?? credentialRepositoryProvider?().sshConnectionSettings(hostID: viewModel.host.id)
    } catch {
      presetLoadFailed = true
      form.validationError = error.localizedDescription
      return
    }
    savedSettingsAllowAutoConnect = saved?.canConnectWithoutPrompt
    let preset = saved ?? SSHConnectionPreset()
    form.username = preset.username
    form.portString = String(preset.port)
    form.credentialKeyFilePath = preset.keyFilePath
    form.selectedCredentialID = preset.credentialID
    form.authenticationMode = switch preset.auth {
    case .password: .password
    case .keychainCredential: .keychainCredential
    case .sshAgent: .sshAgent
    }
    if let jump = preset.proxyJump {
      form.proxyJumpEnabled = true
      form.proxyJumpExpanded = true
      if let endpoint = SSHConnectionFormState.jumpComponents(jump, defaultUser: NSUserName()) {
        form.jumpHost = endpoint.host
        form.jumpUsername = endpoint.user
        form.jumpPortString = String(endpoint.port)
      } else {
        // Keep ProxyJump enabled so invalid saved data can never fall back to a direct connection.
        form.jumpHost = ""
      }
    }
  }

  private func loadCredentialRefs() {
    do {
      form.credentialRefs = try credentialRepositoryProvider?().listCredentialRefs() ?? []
      if form.selectedCredentialID == nil {
        form.selectedCredentialID = form.credentialRefs.first?.id
      }
    } catch {
      form.credentialRefs = []
      if form.authenticationMode == .keychainCredential {
        form.validationError = AppLocalization.format("Credential metadata unavailable: %1$@", error.localizedDescription)
      }
    }
  }

  // MARK: - Main Content Area

  @ViewBuilder
  private var mainContentView: some View {
    switch viewModel.status {
    case .hostTrustRequired(let challenge):
      HostTrustReviewView(viewModel: viewModel, challenge: challenge)
    case .hostKeyMismatch(let recordedKeys, let presentedKey):
      KeyMismatchView(viewModel: viewModel, recordedKeys: recordedKeys, presentedKey: presentedKey, confirmingRotation: $confirmingRotation)
    default:
      terminalArea
    }
  }

  // MARK: - Host Trust Review (US-006 / FR-006 / TC-004)

  // MARK: - Terminal Area

  private var terminalArea: some View {
    SSHTerminalView(viewModel: viewModel, isActive: isRunning, isPaneFocused: isFocused,
      focusRequest: terminalFocusRequest)
      .overlay(alignment: .topTrailing) {
        if viewModel.isSearchPresented {
          HStack(spacing: 8) {
            TextField(AppLocalization.string("Find in terminal"), text: Binding(
              get: { viewModel.searchQuery },
              set: { viewModel.updateSearchQuery($0) }
            ))
            .textFieldStyle(.roundedBorder)
            .focused($searchFocused)
            .onSubmit { viewModel.findNextMatch() }
            .frame(width: 180)
            Text(viewModel.currentSearchMatchIndex.map { "\($0 + 1) / \(viewModel.searchMatches.count)" } ?? AppLocalization.string("No matches"))
              .font(.caption)
              .foregroundStyle(.secondary)
            Button(action: viewModel.findPreviousMatch) { Image(systemName: "chevron.up") }
              .accessibilityLabel(AppLocalization.string("Previous match"))
              .disabled(viewModel.searchMatches.isEmpty)
            Button(action: viewModel.findNextMatch) { Image(systemName: "chevron.down") }
              .accessibilityLabel(AppLocalization.string("Next match"))
              .disabled(viewModel.searchMatches.isEmpty)
            Button(action: viewModel.closeSearch) { Image(systemName: "xmark") }
              .accessibilityLabel(AppLocalization.string("Close search"))
              .keyboardShortcut(.cancelAction)
          }
          .buttonStyle(.borderless)
          .padding(8)
          .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 8))
          .padding(8)
        } else {
          Button(action: viewModel.openSearch) { Image(systemName: "magnifyingglass") }
            .accessibilityLabel(AppLocalization.string("Find in terminal"))
            .help(AppLocalization.string("Find in terminal"))
            .keyboardShortcut(isFocused ? KeyboardShortcut("f") : nil)
            .padding(8)
        }
      }
  }

  private var isVerifying: Bool {
    if case .verifyingHost = viewModel.status { return true }
    return false
  }

  private var isConnecting: Bool {
    if case .connecting = viewModel.status { return true }
    return false
  }

  private var isRunning: Bool {
    if case .running = viewModel.status { return true }
    return false
  }

  private var isActiveAttempt: Bool {
    switch viewModel.status {
    case .verifyingHost, .hostTrustRequired, .hostKeyMismatch, .connecting, .running:
      return true
    case .idle, .disconnected, .failed:
      return false
    }
  }

  private var isConnectionConfigurationLocked: Bool {
    isDiagnosingConnection || isActiveAttempt
  }



}

#if DEBUG
#Preview("SSHSessionSheet") {
  SSHSessionSheet(host: PreviewFixtures.host)
}
#endif

/// Each explicit Open request token is consumed once and only when no session or trust review is in flight.
struct SSHSessionOpenLifecycle {
  private(set) var lastHandledToken = 0

  mutating func consume(requestToken: Int, status: SSHSessionViewModel.SessionStatus) -> Bool {
    guard requestToken > lastHandledToken else { return false }
    lastHandledToken = requestToken
    switch status {
    case .idle, .disconnected, .failed:
      return true
    case .verifyingHost, .hostTrustRequired, .hostKeyMismatch, .connecting, .running:
      return false
    }
  }
}
