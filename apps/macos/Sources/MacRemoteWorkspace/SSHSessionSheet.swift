import AppCore
import SwiftUI

/// Sheet providing interactive terminal view, honest connection state, host trust verification dialogs, and lifecycle controls.
struct SSHSessionSheet: View {
  @Environment(\.dismiss) private var dismiss
  @StateObject private var viewModel: SSHSessionViewModel
  private let group: HostGroupRecord?
  private let embedded: Bool
  private let connectOnOpen: Bool
  @State private var didPrepareConnection = false
  private let onRunningChange: ((Bool) -> Void)?

  @State private var username: String = NSUserName()
  @State private var portString: String = "22"
  @State private var proxyJumpExpanded = false
  @State private var confirmingRotation = false
  @State private var proxyJumpEnabled = false
  @State private var jumpHost = ""
  @State private var jumpUsername: String = NSUserName()
  @State private var jumpPortString: String = "22"
  @State private var validationError: String?
  @State private var isDiagnosingConnection = false
  @State private var diagnosticsReport: SSHConnectionDiagnosticReport?
  @State private var localPortString: String = "5432"
  @State private var tunnelRemoteHost: String = "127.0.0.1"
  @State private var tunnelRemotePortString: String = "5432"
  @State private var tunnelValidationError: String?

  private enum SheetAuthenticationMode: Hashable {
    case password
    case keychainCredential
    case sshAgent
  }

  @State private var authenticationMode: SheetAuthenticationMode = .password
  @State private var password: String = ""
  @State private var savePasswordToKeychain: Bool = false
  @State private var passwordCredentialLabel: String = ""
  @State private var credentialRefs: [CredentialRefRecord] = []
  @State private var selectedCredentialID: String?
  @State private var credentialKeyFilePath: String = ""
  @State private var credentialRepository: SQLiteHostRepository?
  @State private var snippetRepository: SQLiteHostRepository?
  @State private var isShowingCommandSnippets = false
  @State private var snippetStorageError: String?
  @FocusState private var inputFocused: Bool
  @State private var showConnectionSettings = false
  @State private var confirmClose = false

  init(host: HostRecord, group: HostGroupRecord? = nil, embedded: Bool = false, connectOnOpen: Bool = false, onRunningChange: ((Bool) -> Void)? = nil) {
    self.embedded = embedded
    self.connectOnOpen = connectOnOpen
    self.onRunningChange = onRunningChange
    self.group = group?.id == host.groupID ? group : nil
    _viewModel = StateObject(wrappedValue: SSHSessionViewModel(host: host))
  }

  private var parsedPort: Int? {
    guard let port = Int(portString), (1...65535).contains(port) else {
      return nil
    }
    return port
  }

  private var isPortValid: Bool {
    parsedPort != nil
  }

  private var parsedJumpPort: Int? {
    guard let port = Int(jumpPortString), (1...65535).contains(port) else { return nil }
    return port
  }

  private var isUsernameValid: Bool {
    let trimmed = username.trimmingCharacters(in: .whitespacesAndNewlines)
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
            ToolbarItem(placement: .primaryAction) { snippetsButton }
          }
      }
    }
  }

  private var snippetsButton: some View {
    Button(AppLocalization.string("Snippets"), systemImage: "text.alignleft", action: openCommandSnippets)
      .help(AppLocalization.string("Manage host and group command snippets"))
      .accessibilityLabel(AppLocalization.format("Command snippets for %1$@", String(describing: viewModel.host.displayName)))
      .disabled(isShowingCommandSnippets)
  }

  private var sessionContent: some View {
      VStack(spacing: 0) {
        // Environment warning banner
        if viewModel.host.environment == .production {
          productionWarningBanner
        }

        // Configuration bar (collapsed once connected)
        if isRunning && !showConnectionSettings {
          Button(AppLocalization.string("Show connection settings"), systemImage: "chevron.down") { showConnectionSettings = true }
            .buttonStyle(.plain)
            .font(.caption)
            .padding(.horizontal, 12)
            .padding(.vertical, 6)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(.bar)
        } else {
          ViewThatFits(in: .vertical) {
            configurationBar
            ScrollView {
              configurationBar
            }
            .frame(maxHeight: 280)
          }
        }
        if isDiagnosingConnection || diagnosticsReport != nil {
          SSHConnectionDiagnosticsPanel(isRunning: isDiagnosingConnection, report: diagnosticsReport)
        }
        Divider()

        // Status header
        headerView
        Divider()

        if isRunning || !viewModel.localTunnels.isEmpty {
          localTunnelPanel
          Divider()
        }

        // Main content area: host trust challenge, host key mismatch, or terminal
        mainContentView
        Divider()

        // Terminal input line (when active)
        inputBar
      }
      .frame(minWidth: 700, minHeight: 540)
      .onReceive(NotificationCenter.default.publisher(for: NSApplication.willTerminateNotification)) { _ in
        viewModel.terminateSync()
      }
      .onChange(of: viewModel.status) { _, _ in
        let running = isRunning
        if !running { showConnectionSettings = false }
        onRunningChange?(running)
      }
      .onChange(of: viewModel.newlySavedCredential) { _, newRecord in
        if let newRecord {
          loadCredentialRefs()
          selectedCredentialID = newRecord.id
        }
      }
      .onDisappear {
        password = ""
        viewModel.disconnect()
        closeSnippetRepository()
        closeCredentialRepository()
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
      .onChange(of: portString) { _, _ in
        diagnosticsReport = nil
      }
      .onChange(of: proxyJumpEnabled) { _, _ in
        diagnosticsReport = nil
      }
      .onChange(of: jumpHost) { _, _ in
        diagnosticsReport = nil
      }
      .onChange(of: jumpPortString) { _, _ in
        diagnosticsReport = nil
      }
      .onChange(of: authenticationMode) { _, newMode in
        validationError = nil
        if newMode == .keychainCredential && credentialRefs.isEmpty {
          loadCredentialRefs()
        }
      }
      .task {
        guard !didPrepareConnection else { return }
        didPrepareConnection = true
        applyPreset()
        loadCredentialRefs()
        if connectOnOpen,
           SSHConnectionPreset.load(hostID: viewModel.host.id)?.canConnectWithoutPrompt == true {
          performConnect()
        }
      }
  }

  // MARK: - Subviews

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

  private var configurationBar: some View {
    VStack(alignment: .leading, spacing: 10) {
      // Preserve access to configuration actions in narrow windows.
      ScrollView(.horizontal) {
      HStack(spacing: 10) {
        HStack(spacing: 4) {
          Text(AppLocalization.string("User:"))
            .font(.caption)
            .foregroundStyle(.secondary)
            .fixedSize()
          TextField(AppLocalization.string("username"), text: $username)
            .textFieldStyle(.roundedBorder)
            .frame(width: 100)
            .disabled(isConnectionConfigurationLocked)
            .accessibilityLabel(AppLocalization.string("User"))
        }

        HStack(spacing: 4) {
          Text(AppLocalization.string("Port:"))
            .font(.caption)
            .foregroundStyle(.secondary)
            .fixedSize()
          TextField("22", text: $portString)
            .textFieldStyle(.roundedBorder)
            .frame(width: 50)
            .disabled(isConnectionConfigurationLocked)
            .accessibilityLabel(AppLocalization.string("Port"))
        }

        HStack(spacing: 4) {
          Text(AppLocalization.string("Auth:"))
            .font(.caption)
            .foregroundStyle(.secondary)
            .fixedSize()
          Picker(AppLocalization.string("Authentication"), selection: $authenticationMode) {
            Text(AppLocalization.string("Password")).tag(SheetAuthenticationMode.password)
            Text(AppLocalization.string("Keychain credential")).tag(SheetAuthenticationMode.keychainCredential)
            Text(AppLocalization.string("SSH agent")).tag(SheetAuthenticationMode.sshAgent)
          }
          .labelsHidden()
          .pickerStyle(.menu)
          .frame(minWidth: 140, maxWidth: 165)
          .disabled(isConnectionConfigurationLocked)
          .accessibilityLabel(AppLocalization.string("Authentication method"))
        }

        Spacer()

        Button(proxyJumpEnabled ? AppLocalization.string("Diagnose Jump") : AppLocalization.string("Diagnose")) {
          performDiagnostics()
        }
        .buttonStyle(WorkspaceSecondaryButtonStyle())
        .disabled(isDiagnosingConnection || isConnectionConfigurationLocked)
        .accessibilityLabel(proxyJumpEnabled ? AppLocalization.string("Diagnose Jump Host") : AppLocalization.string("Diagnose Connection"))
        .accessibilityHint(AppLocalization.string("Checks DNS, TCP, and SSH negotiation without signing in or verifying host trust."))

        connectActionButton
      }
      }

      // Row 2: Authentication parameter row with ample horizontal space
      authenticationParametersRow

      // Row 3: Actionable validation or credential error banner
      if let error = validationError {
        HStack(spacing: 6) {
          Image(systemName: "exclamationmark.triangle.fill")
            .font(.caption)
            .foregroundStyle(.red)
          Text(error)
            .font(.caption)
            .foregroundStyle(.red)
        }
        .accessibilityElement(children: .combine)
      }

      DisclosureGroup(AppLocalization.string("ProxyJump (optional)"), isExpanded: $proxyJumpExpanded) {
        VStack(alignment: .leading, spacing: 8) {
          Toggle(AppLocalization.string("Connect through an SSH jump host"), isOn: $proxyJumpEnabled)
            .disabled(isConnectionConfigurationLocked)
          if proxyJumpEnabled {
            HStack(spacing: 10) {
              TextField(AppLocalization.string("Jump host"), text: $jumpHost)
                .textFieldStyle(.roundedBorder)
                .accessibilityLabel(AppLocalization.string("Jump host"))
              TextField(AppLocalization.string("Jump user"), text: $jumpUsername)
                .textFieldStyle(.roundedBorder)
                .frame(width: 130)
                .accessibilityLabel(AppLocalization.string("Jump user"))
              TextField(AppLocalization.string("Port"), text: $jumpPortString)
                .textFieldStyle(.roundedBorder)
                .frame(width: 70)
                .accessibilityLabel(AppLocalization.string("Jump host port"))
            }
            .disabled(isConnectionConfigurationLocked)
            Text(AppLocalization.string("The jump host key is verified first. The target key is checked through that hop before target credentials are sent."))
              .font(.caption)
              .foregroundStyle(.secondary)
          }
        }
        .padding(.top, 6)
      }
      .font(.caption)
      .disabled(isConnectionConfigurationLocked)
    }
    .padding(12)
    .background(.bar)
  }

  @ViewBuilder
  private var authenticationParametersRow: some View {
    HStack(spacing: 12) {
      switch authenticationMode {
      case .password:
        HStack(spacing: 6) {
          Text(AppLocalization.string("Password:"))
            .font(.caption)
            .foregroundStyle(.secondary)
            .fixedSize()
          SecureField(AppLocalization.string("Password"), text: $password)
            .textFieldStyle(.roundedBorder)
            .frame(minWidth: 150, maxWidth: 200)
            .disabled(isConnectionConfigurationLocked)
            .privacySensitive()
            .accessibilityLabel(AppLocalization.string("SSH Password"))
            .accessibilityHint(AppLocalization.string("Account password for remote SSH authentication"))
        }

        Toggle(AppLocalization.string("Save to Keychain"), isOn: $savePasswordToKeychain)
          .toggleStyle(.checkbox)
          .font(.caption)
          .fixedSize()
          .disabled(isConnectionConfigurationLocked)
          .accessibilityLabel(AppLocalization.string("Save password to macOS Keychain"))
          .accessibilityHint(AppLocalization.string("Securely saves password in Apple Keychain for future connections"))

        if savePasswordToKeychain {
          HStack(spacing: 4) {
            Text(AppLocalization.string("Label:"))
              .font(.caption)
              .foregroundStyle(.secondary)
              .fixedSize()
            TextField(AppLocalization.string("Optional label"), text: $passwordCredentialLabel)
              .textFieldStyle(.roundedBorder)
              .frame(minWidth: 120, maxWidth: 180)
              .disabled(isConnectionConfigurationLocked)
              .accessibilityLabel(AppLocalization.string("Keychain credential label"))
          }
        }

        Text(AppLocalization.string("Stored via Keychain askpass; never in plaintext or logs."))
          .font(.caption)
          .foregroundStyle(.secondary)

      case .keychainCredential:
        HStack(spacing: 6) {
          Text(AppLocalization.string("Credential:"))
            .font(.caption)
            .foregroundStyle(.secondary)
            .fixedSize()
          Picker(AppLocalization.string("Keychain credential"), selection: $selectedCredentialID) {
            Text(AppLocalization.string("Choose…")).tag(String?.none)
            ForEach(credentialRefs) { record in
              Text("\(record.label) — \(record.kind.localizedTitle)").tag(String?.some(record.id))
            }
          }
          .pickerStyle(.menu)
          .frame(minWidth: 160, maxWidth: 240)
          .disabled(isConnectionConfigurationLocked)
          .accessibilityLabel(AppLocalization.string("Saved Keychain credential"))
        }

        HStack(spacing: 6) {
          Text(AppLocalization.string("Key file (optional):"))
            .font(.caption)
            .foregroundStyle(.secondary)
            .fixedSize()
          TextField("~/.ssh/id_ed25519", text: $credentialKeyFilePath)
            .textFieldStyle(.roundedBorder)
            .frame(minWidth: 140, maxWidth: 200)
            .disabled(isConnectionConfigurationLocked)
            .accessibilityLabel(AppLocalization.string("Optional private key file path for passphrase authentication"))
        }

      case .sshAgent:
        Label(AppLocalization.string("Using active agent from SSH_AUTH_SOCK"), systemImage: "key.fill")
          .font(.caption)
          .foregroundStyle(.secondary)
          .fixedSize()
      }

      Spacer()
    }
  }

  @ViewBuilder
  private var connectActionButton: some View {
    if viewModel.status == .idle {
      Button(AppLocalization.string("Connect")) { performConnect() }
        .buttonStyle(WorkspacePrimaryButtonStyle())
        .disabled(isDiagnosingConnection)
    } else if case .disconnected(let exitCode) = viewModel.status {
      let isAuthFailure = exitCode == 255 && isAuthRejectionOutput
      Button(isAuthFailure ? AppLocalization.string("Retry") : AppLocalization.string("Reconnect")) { performConnect() }
        .buttonStyle(WorkspacePrimaryButtonStyle())
        .disabled(isDiagnosingConnection)
    } else if case .failed = viewModel.status {
      Button(AppLocalization.string("Retry")) { performConnect() }
        .buttonStyle(WorkspacePrimaryButtonStyle())
        .disabled(isDiagnosingConnection)
    } else if isVerifying || isConnecting {
      Button(AppLocalization.string("Cancel")) { viewModel.disconnect() }
        .buttonStyle(WorkspaceSecondaryButtonStyle())
    } else if isRunning {
      Button(AppLocalization.string("Disconnect")) { viewModel.disconnect() }
        .buttonStyle(WorkspaceSecondaryButtonStyle())
    }
  }

  private var isAuthRejectionOutput: Bool {
    viewModel.terminalOutput.localizedCaseInsensitiveContains("Permission denied") ||
    viewModel.terminalOutput.localizedCaseInsensitiveContains("Authentication failed")
  }

  private var headerView: some View {
    HStack(spacing: 12) {
      statusIndicator
      VStack(alignment: .leading, spacing: 2) {
        Text("\(username)@\(viewModel.host.address):\(portString)")
          .font(.system(.subheadline, design: .monospaced).bold())
        statusDescription
      }
      Spacer()
      EnvironmentBadge(environment: viewModel.host.environment)
    }
    .padding(12)
    .background(.background)
  }

  private func performConnect() {
    diagnosticsReport = nil
    guard isUsernameValid else {
      validationError = AppLocalization.string("Username is required and cannot start with '-'")
      return
    }
    guard let port = parsedPort else {
      validationError = AppLocalization.string("Port must be a valid integer between 1 and 65535")
      return
    }
    let jump: NativeSSHProxyJumpEndpoint?
    if proxyJumpEnabled {
      let trimmedJumpHost = jumpHost.trimmingCharacters(in: .whitespacesAndNewlines)
      let trimmedJumpUsername = jumpUsername.trimmingCharacters(in: .whitespacesAndNewlines)
      guard !trimmedJumpHost.isEmpty else {
        validationError = AppLocalization.string("Jump host is required when ProxyJump is enabled.")
        return
      }
      guard !trimmedJumpUsername.isEmpty, !trimmedJumpUsername.hasPrefix("-") else {
        validationError = AppLocalization.string("Jump user is required and cannot start with '-'.")
        return
      }
      guard let jumpPort = parsedJumpPort else {
        validationError = AppLocalization.string("Jump port must be between 1 and 65535.")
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
    validationError = nil
    let authenticationChoice: SSHSessionViewModel.AuthenticationChoice
    switch authenticationMode {
    case .password:
      guard !password.isEmpty else {
        validationError = AppLocalization.string("Password cannot be empty")
        return
      }
      let secret = ProtectedSecret(data: Data(password.utf8))
      let trimmedLabel = passwordCredentialLabel.trimmingCharacters(in: .whitespacesAndNewlines)
      authenticationChoice = .password(
        secret: secret,
        saveToKeychain: savePasswordToKeychain,
        label: trimmedLabel.isEmpty ? nil : trimmedLabel
      )
    case .keychainCredential:
      guard let selectedCredentialID,
        let record = credentialRefs.first(where: { $0.id == selectedCredentialID }) else {
        validationError = AppLocalization.string("Choose a saved Keychain credential, or manage credentials in Security → Credentials.")
        return
      }
      let trimmedKeyPath = credentialKeyFilePath.trimmingCharacters(in: .whitespacesAndNewlines)
      let identityFileURL: URL? =
        trimmedKeyPath.isEmpty
        ? nil
        : URL(fileURLWithPath: (trimmedKeyPath as NSString).expandingTildeInPath)
      authenticationChoice = .keychainCredential(reference: record, identityFileURL: identityFileURL)
    case .sshAgent:
      authenticationChoice = .sshAgent
    }
    viewModel.connect(
      username: username.trimmingCharacters(in: .whitespacesAndNewlines),
      port: port,
      authentication: authenticationChoice,
      proxyJump: jump
    )
  }

  private func performDiagnostics() {
    let host: String
    let port: Int
    if proxyJumpEnabled {
      let trimmedJumpHost = jumpHost.trimmingCharacters(in: .whitespacesAndNewlines)
      guard !trimmedJumpHost.isEmpty else {
        validationError = AppLocalization.string("Jump host is required when ProxyJump is enabled.")
        return
      }
      guard let jumpPort = parsedJumpPort else {
        validationError = AppLocalization.string("Jump port must be between 1 and 65535.")
        return
      }
      host = trimmedJumpHost
      port = jumpPort
    } else {
      guard let targetPort = parsedPort else {
        validationError = AppLocalization.string("Port must be a valid integer between 1 and 65535")
        return
      }
      host = viewModel.host.address
      port = targetPort
    }
    validationError = nil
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
      snippetRepository = try SQLiteHostRepository.openApplicationRepository()
      isShowingCommandSnippets = true
    } catch {
      snippetRepository = nil
      snippetStorageError = error.localizedDescription
    }
  }

  private func closeSnippetRepository() {
    guard let repository = snippetRepository else { return }
    snippetRepository = nil
    do {
      try repository.close()
    } catch {
      snippetStorageError = error.localizedDescription
    }
  }

  // MARK: - Credential Metadata (US-005)

  private func applyPreset() {
    guard let preset = SSHConnectionPreset.load(hostID: viewModel.host.id) else { return }
    username = preset.username
    portString = String(preset.port)
    credentialKeyFilePath = preset.keyFilePath
    selectedCredentialID = preset.credentialID
    authenticationMode = switch preset.auth {
    case .password: .password
    case .keychainCredential: .keychainCredential
    case .sshAgent: .sshAgent
    }
  }

  private func loadCredentialRefs() {
    do {
      let repository = try openCredentialRepository()
      credentialRefs = try repository.listCredentialRefs()
      if selectedCredentialID == nil {
        selectedCredentialID = credentialRefs.first?.id
      }
    } catch {
      credentialRefs = []
      credentialRepository = nil
      if authenticationMode == .keychainCredential {
        validationError = AppLocalization.format("Credential metadata unavailable: %1$@", error.localizedDescription)
      }
    }
  }

  @discardableResult
  private func openCredentialRepository() throws -> SQLiteHostRepository {
    if let credentialRepository {
      return credentialRepository
    }
    let opened = try SQLiteHostRepository.openApplicationRepository()
    credentialRepository = opened
    return opened
  }

  private func closeCredentialRepository() {
    guard let repository = credentialRepository else { return }
    credentialRepository = nil
    do {
      try repository.close()
    } catch {
      snippetStorageError = error.localizedDescription
    }
  }

  @ViewBuilder
  private var statusIndicator: some View {
    switch viewModel.status {
    case .idle:
      Circle().fill(Color.gray).frame(width: 10, height: 10)
    case .verifyingHost:
      ProgressView().controlSize(.small)
    case .hostTrustRequired:
      Circle().fill(Color.orange).frame(width: 10, height: 10)
    case .hostKeyMismatch:
      Circle().fill(Color.red).frame(width: 10, height: 10)
    case .connecting:
      ProgressView().controlSize(.small)
    case .running:
      Circle().fill(Color.green).frame(width: 10, height: 10)
    case .disconnected(let exitCode):
      if exitCode == 255 && isAuthRejectionOutput {
        Circle().fill(Color.red).frame(width: 10, height: 10)
      } else {
        Circle().fill(Color.secondary).frame(width: 10, height: 10)
      }
    case .failed:
      Circle().fill(Color.red).frame(width: 10, height: 10)
    }
  }

  @ViewBuilder
  private var statusDescription: some View {
    switch viewModel.status {
    case .idle:
      Text(AppLocalization.string("Session idle — verify host trust, choose authentication, then click Connect"))
        .font(.caption)
        .foregroundStyle(.secondary)
    case .verifyingHost(let host, let port):
      let endpointRole = AppLocalization.string(viewModel.trustEndpointRole == .jumpHost ? "jump host" : "target host")
      Text(AppLocalization.format("Verifying %1$@ key out-of-band for %2$@:%3$@…", endpointRole, host, String(port)))
        .font(.caption)
        .foregroundStyle(.secondary)
    case .hostTrustRequired:
      Text(trustChallengeStatus)
        .font(.caption)
        .foregroundStyle(.orange)
    case .hostKeyMismatch:
      Text(viewModel.trustEndpointRole == .jumpHost
        ? AppLocalization.string("Jump host key mismatch — blocked before jump authentication")
        : AppLocalization.string("Host key mismatch — target authentication is blocked"))
        .font(.caption)
        .foregroundStyle(.red)
    case .connecting:
      Text(AppLocalization.string("Launching strict OpenSSH session through verified hops…"))
        .font(.caption)
        .foregroundStyle(.secondary)
    case .running:
      Text(AppLocalization.string("SSH process running (interactive PTY active)"))
        .font(.caption)
        .foregroundStyle(.secondary)
    case .disconnected(let exitCode):
      if exitCode == 255 && isAuthRejectionOutput {
        Text(AppLocalization.string("Authentication failed: remote host rejected credentials (exit code: 255). Check username and password, then retry."))
          .font(.caption)
          .foregroundStyle(.red)
      } else {
                Text(AppLocalization.format(
                  "Disconnected (exit code: %1$@)",
                  exitCode.map(String.init) ?? AppLocalization.string("unknown")
                ))
          .font(.caption)
          .foregroundStyle(.secondary)
      }
    case .failed(let message):
      Text(AppLocalization.format("Connection failed: %1$@", String(describing: message)))
        .font(.caption)
        .foregroundStyle(.red)
    }
  }

  // MARK: - Main Content Area

  @ViewBuilder
  private var mainContentView: some View {
    switch viewModel.status {
    case .hostTrustRequired(let challenge):
      hostTrustReviewView(challenge: challenge)
    case .hostKeyMismatch(let recordedKeys, let presentedKey):
      hostKeyMismatchView(recordedKeys: recordedKeys, presentedKey: presentedKey)
    default:
      terminalArea
    }
  }

  // MARK: - Host Trust Review (US-006 / FR-006 / TC-004)

  @ViewBuilder
  private func hostTrustReviewView(challenge: SSHHostTrustChallenge) -> some View {
    ScrollView {
      VStack(alignment: .leading, spacing: 16) {
        HStack(spacing: 12) {
          Image(systemName: "questionmark.key.filled")
            .font(.system(size: 32))
            .foregroundStyle(.orange)
          VStack(alignment: .leading, spacing: 4) {
            Text(viewModel.trustEndpointRole == .jumpHost ? AppLocalization.string("Unknown Jump Host Key") : AppLocalization.string("Unknown Host Key"))
              .font(.headline)
            Text(AppLocalization.format("The authenticity of endpoint '%1$@:%2$@' cannot be established.", String(describing: challenge.host), String(describing: challenge.port)))
              .font(.subheadline)
              .foregroundStyle(.secondary)
          }
        }

        Divider()

        Text(trustReviewInstructions)
          .font(.callout)

        VStack(alignment: .leading, spacing: 10) {
          LabeledContent(AppLocalization.string("Endpoint")) {
            Text("\(challenge.host):\(challenge.port)")
              .font(.system(.body, design: .monospaced))
          }
          LabeledContent(AppLocalization.string("Algorithm")) {
            Text(AppLocalization.format(
              "%1$@ (%2$@)%3$@",
              challenge.presentedKey.algorithm,
              challenge.presentedKey.keyType,
              challenge.presentedKey.bitLength.map { " " + AppLocalization.format("%1$@ bits", String($0)) } ?? ""
            ))
              .font(.system(.body, design: .monospaced))
          }
          LabeledContent(AppLocalization.string("SHA256 Fingerprint")) {
            Text(challenge.presentedKey.fingerprintSHA256)
              .font(.system(.body, design: .monospaced).bold())
              .textSelection(.enabled)
              .accessibilityLabel(AppLocalization.format("SHA256 Fingerprint %1$@", String(describing: challenge.presentedKey.fingerprintSHA256)))
          }
        }
        .padding(12)
        .background(Color(nsColor: .controlBackgroundColor))
        .cornerRadius(8)

        if let art = challenge.presentedKey.visualArt {
          DisclosureGroup(AppLocalization.string("View Key Randomart")) {
            Text(art)
              .font(.system(.caption, design: .monospaced))
              .textSelection(.enabled)
              .padding(8)
              .frame(maxWidth: .infinity, alignment: .leading)
              .background(Color(nsColor: .textBackgroundColor))
              .cornerRadius(6)
          }
        }

        HStack(spacing: 12) {
          Button(viewModel.trustEndpointRole == .jumpHost ? AppLocalization.string("Trust & Continue") : AppLocalization.string("Trust & Connect")) {
            viewModel.approveTrustChallenge()
          }
          .buttonStyle(WorkspacePrimaryButtonStyle())
          .accessibilityLabel(viewModel.trustEndpointRole == .jumpHost
            ? AppLocalization.string("Trust jump host key and continue")
            : AppLocalization.string("Trust host key and connect"))

          Button(AppLocalization.string("Reject & Cancel")) {
            viewModel.rejectTrustChallenge()
          }
          .buttonStyle(WorkspaceSecondaryButtonStyle())
          .accessibilityLabel(AppLocalization.string("Reject host key and cancel connection"))

          Spacer()
        }
        .padding(.top, 8)
      }
      .padding(20)
    }
    .background(Color(nsColor: .windowBackgroundColor))
  }

  // MARK: - Host Key Mismatch View (US-006 / FR-006 / TC-005)

  @ViewBuilder
  private func hostKeyMismatchView(recordedKeys: [SSHHostKeyRecord], presentedKey: SSHHostKeyRecord) -> some View {
    ScrollView {
      VStack(alignment: .leading, spacing: 16) {
        HStack(spacing: 12) {
          Image(systemName: "exclamationmark.shield.fill")
            .font(.system(size: 32))
            .foregroundStyle(.red)
          VStack(alignment: .leading, spacing: 4) {
            Text(AppLocalization.string("WARNING: Remote Host Identification Has Changed!"))
              .font(.headline)
              .foregroundStyle(.red)
            Text(mismatchSummary)
              .font(.subheadline)
              .bold()
          }
        }

        Divider()

        Text(mismatchExplanation)
          .font(.callout)

        VStack(alignment: .leading, spacing: 10) {
          Text(AppLocalization.string("Presented by remote server:"))
            .font(.caption).bold().foregroundStyle(.secondary)
          VStack(alignment: .leading, spacing: 4) {
            Text(AppLocalization.format("Algorithm: %1$@ (%2$@)", String(describing: presentedKey.algorithm), String(describing: presentedKey.keyType)))
              .font(.system(.caption, design: .monospaced))
            Text(AppLocalization.format("Fingerprint: %1$@", String(describing: presentedKey.fingerprintSHA256)))
              .font(.system(.caption, design: .monospaced).bold())
              .textSelection(.enabled)
          }
          .padding(8)
          .frame(maxWidth: .infinity, alignment: .leading)
          .background(Color.red.opacity(0.1))
          .cornerRadius(6)

          if let existing = recordedKeys.first {
            Text(AppLocalization.string("Previously recorded in known_hosts:"))
              .font(.caption).bold().foregroundStyle(.secondary)
              .padding(.top, 4)
            VStack(alignment: .leading, spacing: 4) {
              Text(AppLocalization.format("Algorithm: %1$@ (%2$@)", String(describing: existing.algorithm), String(describing: existing.keyType)))
                .font(.system(.caption, design: .monospaced))
              Text(AppLocalization.format("Fingerprint: %1$@", String(describing: existing.fingerprintSHA256)))
                .font(.system(.caption, design: .monospaced))
                .textSelection(.enabled)
            }
            .padding(8)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Color(nsColor: .controlBackgroundColor))
            .cornerRadius(6)
          }
        }

        Text(AppLocalization.string("Resolution: If this key rotation is authorized, verify the new fingerprint with the server administrator, then replace the trusted key. The rotation is recorded in the audit log."))
          .font(.caption)
          .foregroundStyle(.secondary)

        HStack {
          Button(AppLocalization.string("Acknowledge & Close")) {
            viewModel.disconnect()
          }
          .buttonStyle(WorkspacePrimaryButtonStyle())
          .accessibilityLabel(AppLocalization.string("Acknowledge host key mismatch and close"))

          Button(AppLocalization.string("Replace Trusted Key…"), role: .destructive) { confirmingRotation = true }
            .accessibilityLabel(AppLocalization.string("Replace trusted host key"))
            .confirmationDialog(
              AppLocalization.string("Replace the trusted key for this host?"), isPresented: $confirmingRotation, titleVisibility: .visible
            ) {
              Button(AppLocalization.string("Replace Key (verified with administrator)"), role: .destructive) {
                viewModel.rotateMismatchedHostKey()
              }
            } message: {
              Text(AppLocalization.format("New fingerprint: %1$@. Only continue if it matches what the server administrator gave you.", String(describing: presentedKey.fingerprintSHA256)))
            }

          Spacer()
        }
        .padding(.top, 8)
      }
      .padding(20)
    }
    .background(Color(nsColor: .windowBackgroundColor))
  }

  // MARK: - Terminal Area

  private var terminalArea: some View {
    VStack(spacing: 0) {
      HStack {
        Image(systemName: "info.circle")
        Text(AppLocalization.string("VT100/xterm emulation (vim, top supported). Remote clipboard writes (OSC 52) and link opens are blocked."))
      }
      .font(.caption)
      .foregroundStyle(.secondary)
      .padding(.horizontal, 12)
      .padding(.vertical, 4)
      SSHTerminalView(viewModel: viewModel, isActive: isRunning)
    }
  }

  private var localTunnelPanel: some View {
    VStack(alignment: .leading, spacing: 10) {
      HStack {
        Label(AppLocalization.string("Local SSH Tunnels"), systemImage: "point.3.connected.trianglepath.dotted")
          .font(.headline)
        Spacer()
        Text(AppLocalization.format("Loopback only · %1$@/%2$@", String(describing: viewModel.localTunnels.count), String(describing: NativeSSHSession.maximumLocalTunnels)))
          .font(.caption)
          .foregroundStyle(.secondary)
      }

      HStack(spacing: 8) {
        TextField(AppLocalization.string("Local port"), text: $localPortString)
          .frame(width: 100)
          .accessibilityLabel(AppLocalization.string("Local tunnel port"))
        TextField(AppLocalization.string("Remote host"), text: $tunnelRemoteHost)
          .accessibilityLabel(AppLocalization.string("Remote tunnel target host"))
        TextField(AppLocalization.string("Remote port"), text: $tunnelRemotePortString)
          .frame(width: 110)
          .accessibilityLabel(AppLocalization.string("Remote tunnel target port"))
        Button(AppLocalization.string("Start Tunnel"), systemImage: "plus") {
          startTunnelFromForm()
        }
        .disabled(!isRunning || viewModel.localTunnels.count >= NativeSSHSession.maximumLocalTunnels)
      }

      if let error = tunnelValidationError ?? viewModel.tunnelError {
        Text(error)
          .font(.caption)
          .foregroundStyle(.red)
      }

      if viewModel.localTunnels.isEmpty {
        Text(AppLocalization.string("No active tunnels. Choose a local port and remote service endpoint."))
          .font(.caption)
          .foregroundStyle(.secondary)
      } else {
        ForEach(viewModel.localTunnels) { tunnel in
          HStack(spacing: 10) {
            Text("127.0.0.1:\(tunnel.configuration.localPort) → \(tunnel.configuration.remoteHost):\(tunnel.configuration.remotePort)")
              .font(.system(.caption, design: .monospaced))
              .textSelection(.enabled)
              .frame(maxWidth: .infinity, alignment: .leading)
            tunnelStateLabel(tunnel.state)
            Button(AppLocalization.string("Stop")) {
              viewModel.stopLocalTunnel(id: tunnel.id)
            }
            .buttonStyle(WorkspaceSecondaryButtonStyle())
            .accessibilityLabel(AppLocalization.format("Stop tunnel on local port %1$@", String(describing: tunnel.configuration.localPort)))
          }
          .padding(.vertical, 3)
        }
      }
    }
    .padding(12)
    .background(Color(nsColor: .controlBackgroundColor))
  }

  @ViewBuilder
  private func tunnelStateLabel(_ state: NativeSSHTunnelState) -> some View {
    switch state {
    case .starting:
      Label(AppLocalization.string("Starting"), systemImage: "hourglass")
        .font(.caption)
        .foregroundStyle(.secondary)
    case .running:
      Label(AppLocalization.string("Running"), systemImage: "checkmark.circle.fill")
        .font(.caption)
        .foregroundStyle(.green)
    case .failed(let exitCode):
      Label(AppLocalization.format("Failed (%1$@)", String(describing: exitCode)), systemImage: "exclamationmark.circle.fill")
        .font(.caption)
        .foregroundStyle(.red)
    case .stopped:
      Label(AppLocalization.string("Stopped"), systemImage: "stop.circle")
        .font(.caption)
        .foregroundStyle(.secondary)
    }
  }

  private func startTunnelFromForm() {
    guard let localPort = Int(localPortString), (1...65535).contains(localPort) else {
      tunnelValidationError = AppLocalization.string("Local port must be between 1 and 65535.")
      return
    }
    guard let remotePort = Int(tunnelRemotePortString), (1...65535).contains(remotePort) else {
      tunnelValidationError = AppLocalization.string("Remote port must be between 1 and 65535.")
      return
    }
    tunnelValidationError = nil
    viewModel.startLocalTunnel(
      localPort: localPort,
      remoteHost: tunnelRemoteHost.trimmingCharacters(in: .whitespacesAndNewlines),
      remotePort: remotePort
    )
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

  private var isConnectionConfigurationLocked: Bool {
    if isDiagnosingConnection { return true }
    switch viewModel.status {
    case .verifyingHost, .hostTrustRequired, .hostKeyMismatch, .connecting, .running:
      return true
    case .idle, .disconnected, .failed:
      return false
    }
  }

  private var trustReviewInstructions: String {
    let verification = AppLocalization.string("Verify this SHA256 fingerprint out-of-band with your system administrator or infrastructure records before trusting this endpoint.")
    if viewModel.trustEndpointRole == .jumpHost {
      return AppLocalization.format(
        "This is the jump host. %1$@ The app authenticates to it only after approval, then checks the target key before sending target credentials.",
        verification
      )
    }
    if viewModel.hasProxyJump {
      return AppLocalization.format(
        "The target key was retrieved through the already verified jump host. %1$@ Target credentials have not been sent.",
        verification
      )
    }
    return AppLocalization.format("To prevent man-in-the-middle attacks, %1$@", verification)
  }

  private var trustChallengeStatus: String {
    if viewModel.trustEndpointRole == .jumpHost {
      return AppLocalization.string("Unknown jump key — approval required before jump authentication")
    }
    if viewModel.hasProxyJump {
      return AppLocalization.string("Unknown target key — target authentication is withheld")
    }
    return AppLocalization.string("Unknown host key — verification required before authentication")
  }

  private var mismatchSummary: String {
    if viewModel.trustEndpointRole == .targetHost && viewModel.hasProxyJump {
      return AppLocalization.string("Blocked. Target credentials were not sent.")
    }
    return AppLocalization.string("Connection strictly blocked. No credentials were sent.")
  }

  private var mismatchExplanation: String {
    if viewModel.trustEndpointRole == .targetHost && viewModel.hasProxyJump {
      return AppLocalization.string("The target key does not match the recorded key. Target authentication is blocked; authentication to the verified jump host may have occurred to reach this endpoint.")
    }
    return AppLocalization.string("Someone could be eavesdropping on you, or the server host key has been rotated. Mac Remote Workspace cannot automatically trust or override mismatched host keys.")
  }

  private var inputBar: some View {
    HStack(spacing: 8) {
      TextField(AppLocalization.string("Quick command"), text: $viewModel.inputBuffer, prompt: Text(AppLocalization.string("Quick command — sent with Return")))
        .textFieldStyle(.roundedBorder)
        .font(.system(.body, design: .monospaced))
        .focused($inputFocused)
        .disabled(!isRunning)
        .onSubmit {
          viewModel.inputBuffer.append("\n")
          viewModel.sendInput()
        }
        .accessibilityLabel(AppLocalization.string("Quick command"))

      Button(AppLocalization.string("Send")) {
        viewModel.inputBuffer.append("\n")
        viewModel.sendInput()
      }
      .disabled(!isRunning || viewModel.inputBuffer.isEmpty)

      if embedded { snippetsButton.labelStyle(.iconOnly) }

      Menu {
        Button(AppLocalization.string("Ctrl+C (SIGINT)")) { viewModel.sendControlCharacter("C") }
        Button(AppLocalization.string("Ctrl+D (EOF)")) { viewModel.sendControlCharacter("D") }
        Button(AppLocalization.string("Ctrl+Z (SIGTSTP)")) { viewModel.sendControlCharacter("Z") }
        Button(AppLocalization.string("Ctrl+\\ (SIGQUIT)")) { viewModel.sendControlCharacter("\\") }
      } label: {
        Label(AppLocalization.string("Signals"), systemImage: "bolt.fill")
      }
      .disabled(!isRunning)
    }
    .padding(10)
    .background(.bar)
  }
}
