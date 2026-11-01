import AppCore
import SwiftUI

/// Sheet providing interactive terminal view, honest connection state, host trust verification dialogs, and lifecycle controls.
struct SSHSessionSheet: View {
  @Environment(\.dismiss) private var dismiss
  @StateObject private var viewModel: SSHSessionViewModel
  private let group: HostGroupRecord?
  private let embedded: Bool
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

  init(host: HostRecord, group: HostGroupRecord? = nil, embedded: Bool = false, onRunningChange: ((Bool) -> Void)? = nil) {
    self.embedded = embedded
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
          .navigationTitle("SSH: \(viewModel.host.displayName)")
          .interactiveDismissDisabled(isRunning)
          .confirmationDialog("Disconnect and close?", isPresented: $confirmClose) {
            Button("Disconnect and Close", role: .destructive) {
              viewModel.disconnect()
              dismiss()
            }
            Button("Keep Session", role: .cancel) {}
          } message: {
            Text("The running SSH session to \(viewModel.host.displayName) will end.")
          }
          .toolbar {
            ToolbarItem(placement: .cancellationAction) {
              Button("Close") {
                if isRunning { confirmClose = true } else { dismiss() }
              }
            }
            ToolbarItem(placement: .primaryAction) { snippetsButton }
          }
      }
    }
  }

  private var snippetsButton: some View {
    Button("Snippets", systemImage: "text.alignleft", action: openCommandSnippets)
      .help("Manage host and group command snippets")
      .accessibilityLabel("Command snippets for \(viewModel.host.displayName)")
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
          Button("Show connection settings", systemImage: "chevron.down") { showConnectionSettings = true }
            .buttonStyle(.plain)
            .font(.caption)
            .padding(.horizontal, 12)
            .padding(.vertical, 6)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(.bar)
        } else {
          configurationBar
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
            "Snippets unavailable",
            systemImage: "exclamationmark.triangle",
            description: Text("The local snippet database could not be opened.")
          )
          .frame(minWidth: 480, minHeight: 240)
        }
      }
      .alert("Command snippets unavailable", isPresented: snippetStorageErrorPresented) {
        Button("OK", role: .cancel) { snippetStorageError = nil }
      } message: {
        Text(snippetStorageError ?? "The snippet store could not be opened.")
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
        applyPreset()
        loadCredentialRefs()
      }
  }

  // MARK: - Subviews

  @ViewBuilder
  private var productionWarningBanner: some View {
    HStack(spacing: 8) {
      Image(systemName: "exclamationmark.triangle.fill")
        .foregroundStyle(.yellow)
      Text("Caution: You are connecting to a PRODUCTION environment host. All remote terminal actions directly affect production systems.")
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
        .foregroundColor(.yellow.opacity(0.3)),
      alignment: .bottom
    )
  }

  private var configurationBar: some View {
    VStack(alignment: .leading, spacing: 10) {
      // Row 1: Connection targets, auth method selection, and actions
      HStack(spacing: 10) {
        HStack(spacing: 4) {
          Text("User:")
            .font(.caption)
            .foregroundStyle(.secondary)
            .fixedSize()
          TextField("username", text: $username)
            .textFieldStyle(.roundedBorder)
            .frame(width: 100)
            .disabled(isConnectionConfigurationLocked)
            .accessibilityLabel("User")
        }

        HStack(spacing: 4) {
          Text("Port:")
            .font(.caption)
            .foregroundStyle(.secondary)
            .fixedSize()
          TextField("22", text: $portString)
            .textFieldStyle(.roundedBorder)
            .frame(width: 50)
            .disabled(isConnectionConfigurationLocked)
            .accessibilityLabel("Port")
        }

        HStack(spacing: 4) {
          Text("Auth:")
            .font(.caption)
            .foregroundStyle(.secondary)
            .fixedSize()
          Picker("Authentication", selection: $authenticationMode) {
            Text("Password").tag(SheetAuthenticationMode.password)
            Text("Keychain credential").tag(SheetAuthenticationMode.keychainCredential)
            Text("SSH agent").tag(SheetAuthenticationMode.sshAgent)
          }
          .labelsHidden()
          .pickerStyle(.menu)
          .frame(minWidth: 140, maxWidth: 165)
          .disabled(isConnectionConfigurationLocked)
          .accessibilityLabel("Authentication method")
        }

        Spacer()

        Button(proxyJumpEnabled ? "Diagnose Jump" : "Diagnose") {
          performDiagnostics()
        }
        .buttonStyle(.bordered)
        .disabled(isDiagnosingConnection || isConnectionConfigurationLocked)
        .accessibilityLabel(proxyJumpEnabled ? "Diagnose Jump Host" : "Diagnose Connection")
        .accessibilityHint("Checks DNS, TCP, and SSH negotiation without signing in or verifying host trust.")

        connectActionButton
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

      DisclosureGroup("ProxyJump (optional)", isExpanded: $proxyJumpExpanded) {
        VStack(alignment: .leading, spacing: 8) {
          Toggle("Connect through an SSH jump host", isOn: $proxyJumpEnabled)
            .disabled(isConnectionConfigurationLocked)
          if proxyJumpEnabled {
            HStack(spacing: 10) {
              TextField("Jump host", text: $jumpHost)
                .textFieldStyle(.roundedBorder)
                .accessibilityLabel("Jump host")
              TextField("Jump user", text: $jumpUsername)
                .textFieldStyle(.roundedBorder)
                .frame(width: 130)
                .accessibilityLabel("Jump user")
              TextField("Port", text: $jumpPortString)
                .textFieldStyle(.roundedBorder)
                .frame(width: 70)
                .accessibilityLabel("Jump host port")
            }
            .disabled(isConnectionConfigurationLocked)
            Text("The jump host key is verified first. The target key is checked through that hop before target credentials are sent.")
              .font(.caption2)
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
          Text("Password:")
            .font(.caption)
            .foregroundStyle(.secondary)
            .fixedSize()
          SecureField("Password", text: $password)
            .textFieldStyle(.roundedBorder)
            .frame(minWidth: 150, maxWidth: 200)
            .disabled(isConnectionConfigurationLocked)
            .privacySensitive()
            .accessibilityLabel("SSH Password")
            .accessibilityHint("Account password for remote SSH authentication")
        }

        Toggle("Save to Keychain", isOn: $savePasswordToKeychain)
          .toggleStyle(.checkbox)
          .font(.caption)
          .fixedSize()
          .disabled(isConnectionConfigurationLocked)
          .accessibilityLabel("Save password to macOS Keychain")
          .accessibilityHint("Securely saves password in Apple Keychain for future connections")

        if savePasswordToKeychain {
          HStack(spacing: 4) {
            Text("Label:")
              .font(.caption)
              .foregroundStyle(.secondary)
              .fixedSize()
            TextField("Optional label", text: $passwordCredentialLabel)
              .textFieldStyle(.roundedBorder)
              .frame(minWidth: 120, maxWidth: 180)
              .disabled(isConnectionConfigurationLocked)
              .accessibilityLabel("Keychain credential label")
          }
        }

        Text("Stored via Keychain askpass; never in plaintext or logs.")
          .font(.caption2)
          .foregroundStyle(.secondary)

      case .keychainCredential:
        HStack(spacing: 6) {
          Text("Credential:")
            .font(.caption)
            .foregroundStyle(.secondary)
            .fixedSize()
          Picker("Keychain credential", selection: $selectedCredentialID) {
            Text("Choose…").tag(String?.none)
            ForEach(credentialRefs) { record in
              Text("\(record.label) — \(record.kind.title)").tag(String?.some(record.id))
            }
          }
          .pickerStyle(.menu)
          .frame(minWidth: 160, maxWidth: 240)
          .disabled(isConnectionConfigurationLocked)
          .accessibilityLabel("Saved Keychain credential")
        }

        HStack(spacing: 6) {
          Text("Key file (optional):")
            .font(.caption)
            .foregroundStyle(.secondary)
            .fixedSize()
          TextField("~/.ssh/id_ed25519", text: $credentialKeyFilePath)
            .textFieldStyle(.roundedBorder)
            .frame(minWidth: 140, maxWidth: 200)
            .disabled(isConnectionConfigurationLocked)
            .accessibilityLabel("Optional private key file path for passphrase authentication")
        }

      case .sshAgent:
        Label("Using active agent from SSH_AUTH_SOCK", systemImage: "key.fill")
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
      Button("Connect") { performConnect() }
        .buttonStyle(.borderedProminent)
        .disabled(isDiagnosingConnection)
    } else if case .disconnected(let exitCode) = viewModel.status {
      let isAuthFailure = exitCode == 255 && isAuthRejectionOutput
      Button(isAuthFailure ? "Retry" : "Reconnect") { performConnect() }
        .buttonStyle(.borderedProminent)
        .disabled(isDiagnosingConnection)
    } else if case .failed = viewModel.status {
      Button("Retry") { performConnect() }
        .buttonStyle(.borderedProminent)
        .disabled(isDiagnosingConnection)
    } else if isVerifying || isConnecting {
      Button("Cancel") { viewModel.disconnect() }
        .buttonStyle(.bordered)
    } else if isRunning {
      Button("Disconnect") { viewModel.disconnect() }
        .buttonStyle(.bordered)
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
    .background(.ultraThinMaterial)
  }

  private func performConnect() {
    diagnosticsReport = nil
    guard isUsernameValid else {
      validationError = "Username is required and cannot start with '-'"
      return
    }
    guard let port = parsedPort else {
      validationError = "Port must be a valid integer between 1 and 65535"
      return
    }
    let jump: NativeSSHProxyJumpEndpoint?
    if proxyJumpEnabled {
      let trimmedJumpHost = jumpHost.trimmingCharacters(in: .whitespacesAndNewlines)
      let trimmedJumpUsername = jumpUsername.trimmingCharacters(in: .whitespacesAndNewlines)
      guard !trimmedJumpHost.isEmpty else {
        validationError = "Jump host is required when ProxyJump is enabled."
        return
      }
      guard !trimmedJumpUsername.isEmpty, !trimmedJumpUsername.hasPrefix("-") else {
        validationError = "Jump user is required and cannot start with '-'."
        return
      }
      guard let jumpPort = parsedJumpPort else {
        validationError = "Jump port must be between 1 and 65535."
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
        validationError = "Password cannot be empty"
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
        validationError = "Choose a saved Keychain credential, or manage credentials in Security → Credentials."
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
        validationError = "Jump host is required when ProxyJump is enabled."
        return
      }
      guard let jumpPort = parsedJumpPort else {
        validationError = "Jump port must be between 1 and 65535."
        return
      }
      host = trimmedJumpHost
      port = jumpPort
    } else {
      guard let targetPort = parsedPort else {
        validationError = "Port must be a valid integer between 1 and 65535"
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
        validationError = "Credential metadata unavailable: \(error.localizedDescription)"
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
      Text("Session idle — verify host trust, choose authentication, then click Connect")
        .font(.caption)
        .foregroundStyle(.secondary)
    case .verifyingHost(let host, let port):
      let endpointRole = viewModel.trustEndpointRole == .jumpHost ? "jump host" : "target host"
      Text("Verifying \(endpointRole) key out-of-band for \(host):\(port)…")
        .font(.caption)
        .foregroundStyle(.secondary)
    case .hostTrustRequired:
      Text(trustChallengeStatus)
        .font(.caption)
        .foregroundStyle(.orange)
    case .hostKeyMismatch:
      Text(viewModel.trustEndpointRole == .jumpHost
        ? "Jump host key mismatch — blocked before jump authentication"
        : "Host key mismatch — target authentication is blocked")
        .font(.caption)
        .foregroundStyle(.red)
    case .connecting:
      Text("Launching strict OpenSSH session through verified hops…")
        .font(.caption)
        .foregroundStyle(.secondary)
    case .running:
      Text("SSH process running (interactive PTY active)")
        .font(.caption)
        .foregroundStyle(.secondary)
    case .disconnected(let exitCode):
      if exitCode == 255 && isAuthRejectionOutput {
        Text("Authentication failed: remote host rejected credentials (exit code: 255). Check username and password, then retry.")
          .font(.caption)
          .foregroundStyle(.red)
      } else {
        Text("Disconnected (exit code: \(exitCode.map(String.init) ?? "unknown"))")
          .font(.caption)
          .foregroundStyle(.secondary)
      }
    case .failed(let message):
      Text("Connection failed: \(message)")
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
            Text(viewModel.trustEndpointRole == .jumpHost ? "Unknown Jump Host Key" : "Unknown Host Key")
              .font(.headline)
            Text("The authenticity of endpoint '\(challenge.host):\(challenge.port)' cannot be established.")
              .font(.subheadline)
              .foregroundStyle(.secondary)
          }
        }

        Divider()

        Text(trustReviewInstructions)
          .font(.callout)

        VStack(alignment: .leading, spacing: 10) {
          LabeledContent("Endpoint") {
            Text("\(challenge.host):\(challenge.port)")
              .font(.system(.body, design: .monospaced))
          }
          LabeledContent("Algorithm") {
            Text("\(challenge.presentedKey.algorithm) (\(challenge.presentedKey.keyType))\(challenge.presentedKey.bitLength.map { " \($0) bits" } ?? "")")
              .font(.system(.body, design: .monospaced))
          }
          LabeledContent("SHA256 Fingerprint") {
            Text(challenge.presentedKey.fingerprintSHA256)
              .font(.system(.body, design: .monospaced).bold())
              .textSelection(.enabled)
              .accessibilityLabel("SHA256 Fingerprint \(challenge.presentedKey.fingerprintSHA256)")
          }
        }
        .padding(12)
        .background(Color(nsColor: .controlBackgroundColor))
        .cornerRadius(8)

        if let art = challenge.presentedKey.visualArt {
          DisclosureGroup("View Key Randomart") {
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
          Button(viewModel.trustEndpointRole == .jumpHost ? "Trust & Continue" : "Trust & Connect") {
            viewModel.approveTrustChallenge()
          }
          .buttonStyle(.borderedProminent)
          .accessibilityLabel(viewModel.trustEndpointRole == .jumpHost
            ? "Trust jump host key and continue"
            : "Trust host key and connect")

          Button("Reject & Cancel") {
            viewModel.rejectTrustChallenge()
          }
          .buttonStyle(.bordered)
          .accessibilityLabel("Reject host key and cancel connection")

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
            Text("WARNING: Remote Host Identification Has Changed!")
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
          Text("Presented by remote server:")
            .font(.caption).bold().foregroundStyle(.secondary)
          VStack(alignment: .leading, spacing: 4) {
            Text("Algorithm: \(presentedKey.algorithm) (\(presentedKey.keyType))")
              .font(.system(.caption, design: .monospaced))
            Text("Fingerprint: \(presentedKey.fingerprintSHA256)")
              .font(.system(.caption, design: .monospaced).bold())
              .textSelection(.enabled)
          }
          .padding(8)
          .frame(maxWidth: .infinity, alignment: .leading)
          .background(Color.red.opacity(0.1))
          .cornerRadius(6)

          if let existing = recordedKeys.first {
            Text("Previously recorded in known_hosts:")
              .font(.caption).bold().foregroundStyle(.secondary)
              .padding(.top, 4)
            VStack(alignment: .leading, spacing: 4) {
              Text("Algorithm: \(existing.algorithm) (\(existing.keyType))")
                .font(.system(.caption, design: .monospaced))
              Text("Fingerprint: \(existing.fingerprintSHA256)")
                .font(.system(.caption, design: .monospaced))
                .textSelection(.enabled)
            }
            .padding(8)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Color(nsColor: .controlBackgroundColor))
            .cornerRadius(6)
          }
        }

        Text("Resolution: If this key rotation is authorized, verify the new fingerprint with the server administrator, then replace the trusted key. The rotation is recorded in the audit log.")
          .font(.caption)
          .foregroundStyle(.secondary)

        HStack {
          Button("Acknowledge & Close") {
            viewModel.disconnect()
          }
          .buttonStyle(.borderedProminent)
          .accessibilityLabel("Acknowledge host key mismatch and close")

          Button("Replace Trusted Key…", role: .destructive) { confirmingRotation = true }
            .accessibilityLabel("Replace trusted host key")
            .confirmationDialog(
              "Replace the trusted key for this host?", isPresented: $confirmingRotation, titleVisibility: .visible
            ) {
              Button("Replace Key (verified with administrator)", role: .destructive) {
                viewModel.rotateMismatchedHostKey()
              }
            } message: {
              Text("New fingerprint: \(presentedKey.fingerprintSHA256). Only continue if it matches what the server administrator gave you.")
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
        Text("VT100/xterm emulation (vim, top supported). Remote clipboard writes (OSC 52) and link opens are blocked.")
      }
      .font(.caption2)
      .foregroundStyle(.secondary)
      .padding(.horizontal, 12)
      .padding(.vertical, 4)
      SSHTerminalView(viewModel: viewModel, isActive: isRunning)
    }
  }

  private var localTunnelPanel: some View {
    VStack(alignment: .leading, spacing: 10) {
      HStack {
        Label("Local SSH Tunnels", systemImage: "point.3.connected.trianglepath.dotted")
          .font(.headline)
        Spacer()
        Text("Loopback only · \(viewModel.localTunnels.count)/\(NativeSSHSession.maximumLocalTunnels)")
          .font(.caption)
          .foregroundStyle(.secondary)
      }

      HStack(spacing: 8) {
        TextField("Local port", text: $localPortString)
          .frame(width: 100)
          .accessibilityLabel("Local tunnel port")
        TextField("Remote host", text: $tunnelRemoteHost)
          .accessibilityLabel("Remote tunnel target host")
        TextField("Remote port", text: $tunnelRemotePortString)
          .frame(width: 110)
          .accessibilityLabel("Remote tunnel target port")
        Button("Start Tunnel", systemImage: "plus") {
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
        Text("No active tunnels. Choose a local port and remote service endpoint.")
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
            Button("Stop") {
              viewModel.stopLocalTunnel(id: tunnel.id)
            }
            .buttonStyle(.bordered)
            .accessibilityLabel("Stop tunnel on local port \(tunnel.configuration.localPort)")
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
      Label("Starting", systemImage: "hourglass")
        .font(.caption)
        .foregroundStyle(.secondary)
    case .running:
      Label("Running", systemImage: "checkmark.circle.fill")
        .font(.caption)
        .foregroundStyle(.green)
    case .failed(let exitCode):
      Label("Failed (\(exitCode))", systemImage: "exclamationmark.circle.fill")
        .font(.caption)
        .foregroundStyle(.red)
    case .stopped:
      Label("Stopped", systemImage: "stop.circle")
        .font(.caption)
        .foregroundStyle(.secondary)
    }
  }

  private func startTunnelFromForm() {
    guard let localPort = Int(localPortString), (1...65535).contains(localPort) else {
      tunnelValidationError = "Local port must be between 1 and 65535."
      return
    }
    guard let remotePort = Int(tunnelRemotePortString), (1...65535).contains(remotePort) else {
      tunnelValidationError = "Remote port must be between 1 and 65535."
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
    let verification = "Verify this SHA256 fingerprint out-of-band with your system administrator or infrastructure records before trusting this endpoint."
    if viewModel.trustEndpointRole == .jumpHost {
      return "This is the jump host. \(verification) The app authenticates to it only after approval, then checks the target key before sending target credentials."
    }
    if viewModel.hasProxyJump {
      return "The target key was retrieved through the already verified jump host. \(verification) Target credentials have not been sent."
    }
    return "To prevent man-in-the-middle attacks, \(verification)"
  }

  private var trustChallengeStatus: String {
    if viewModel.trustEndpointRole == .jumpHost {
      return "Unknown jump key — approval required before jump authentication"
    }
    if viewModel.hasProxyJump {
      return "Unknown target key — target authentication is withheld"
    }
    return "Unknown host key — verification required before authentication"
  }

  private var mismatchSummary: String {
    if viewModel.trustEndpointRole == .targetHost && viewModel.hasProxyJump {
      return "Blocked. Target credentials were not sent."
    }
    return "Connection strictly blocked. No credentials were sent."
  }

  private var mismatchExplanation: String {
    if viewModel.trustEndpointRole == .targetHost && viewModel.hasProxyJump {
      return "The target key does not match the recorded key. Target authentication is blocked; authentication to the verified jump host may have occurred to reach this endpoint."
    }
    return "Someone could be eavesdropping on you, or the server host key has been rotated. Mac Remote Workspace cannot automatically trust or override mismatched host keys."
  }

  private var inputBar: some View {
    HStack(spacing: 8) {
      TextField("Quick command", text: $viewModel.inputBuffer, prompt: Text("Quick command — sent with Return"))
        .textFieldStyle(.roundedBorder)
        .font(.system(.body, design: .monospaced))
        .focused($inputFocused)
        .disabled(!isRunning)
        .onSubmit {
          viewModel.inputBuffer.append("\n")
          viewModel.sendInput()
        }
        .accessibilityLabel("Quick command")

      Button("Send") {
        viewModel.inputBuffer.append("\n")
        viewModel.sendInput()
      }
      .disabled(!isRunning || viewModel.inputBuffer.isEmpty)

      if embedded { snippetsButton.labelStyle(.iconOnly) }

      Menu {
        Button("Ctrl+C (SIGINT)") { viewModel.sendControlCharacter("C") }
        Button("Ctrl+D (EOF)") { viewModel.sendControlCharacter("D") }
        Button("Ctrl+Z (SIGTSTP)") { viewModel.sendControlCharacter("Z") }
        Button("Ctrl+\\ (SIGQUIT)") { viewModel.sendControlCharacter("\\") }
      } label: {
        Label("Signals", systemImage: "bolt.fill")
      }
      .disabled(!isRunning)
    }
    .padding(10)
    .background(.bar)
  }
}
