import AppCore
import SwiftUI

extension QuickConnectSheet {
  // MARK: - Sections

  var targetSection: some View {
    Section {
      TextField(
        AppLocalization.string("Address"),
        text: $model.rawInput,
        prompt: Text(AppLocalization.string("ssh://user@host:22, rdp://host:3389, or host"))
      )
      .focused($targetFieldFocused)
      .font(.system(.body, design: .monospaced))
      .onSubmit {
        if canConnect {
          connect()
        } else {
          _ = model.validateForConnect()
        }
      }
      .accessibilityLabel(AppLocalization.string("Host address"))

      Picker(AppLocalization.string("Protocol"), selection: $model.selectedProtocol) {
        Text("SSH").tag(QuickConnectProtocol.ssh)
        Text("RDP").tag(QuickConnectProtocol.rdp)
      }
      .pickerStyle(.segmented)
      .accessibilityLabel(AppLocalization.string("Protocol"))

      Picker(AppLocalization.string("Environment"), selection: $model.environment) {
        ForEach(HostEnvironment.allCases) { env in
          Text(env.localizedTitle).tag(env)
        }
      }

      if let error = model.validationErrorMessage {
        HStack(spacing: 6) {
          Image(systemName: "exclamationmark.triangle.fill")
            .foregroundStyle(.red)
          Text(error)
            .font(.caption)
            .foregroundStyle(.red)
        }
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.updatesFrequently)
      }
    } header: {
      Text(AppLocalization.string("Host & Endpoint"))
    } footer: {
      Text(quickConnectText("Connects without saving this host to your workspace inventory. Host trust verification is still enforced before authentication."))
        .font(.caption)
        .foregroundStyle(.secondary)
    }
  }

  var previewSection: some View {
    Section(AppLocalization.string("Preview")) {
      if let target = model.parsedTarget {
        LabeledContent(AppLocalization.string("Protocol")) {
          Text(target.connectionProtocol == .ssh ? "SSH" : "RDP")
            .font(.callout.bold())
        }
        LabeledContent(AppLocalization.string("Host")) {
          Text(target.host)
            .font(.system(.body, design: .monospaced))
            .textSelection(.enabled)
        }
        LabeledContent(AppLocalization.string("Port")) {
          Text(String(target.port))
            .font(.system(.body, design: .monospaced))
        }
        if target.connectionProtocol == .ssh {
          LabeledContent(AppLocalization.string("Username")) {
            Text(model.effectiveSSHUsername.isEmpty ? "—" : model.effectiveSSHUsername)
              .font(.system(.body, design: .monospaced))
          }
        }
        LabeledContent(AppLocalization.string("Full Endpoint")) {
          Text(
            target.connectionProtocol == .ssh && !model.effectiveSSHUsername.isEmpty
              ? "ssh://\(model.effectiveSSHUsername)@\(target.endpointString)"
              : target.canonicalURIString
          )
          .font(.system(.callout, design: .monospaced))
          .foregroundStyle(.secondary)
          .textSelection(.enabled)
        }
      } else {
        Text(quickConnectText("Enter a valid target such as ssh://user@host:22 or rdp://host:3389."))
          .font(.caption)
          .foregroundStyle(.secondary)
      }
    }
  }

  var sshAuthenticationSection: some View {
    Section(AppLocalization.string("SSH Connection")) {
      if model.parsedTarget?.username == nil {
        TextField(AppLocalization.string("Username"), text: $model.sshUsernameOverride)
          .accessibilityLabel(AppLocalization.string("SSH username"))
      }

      Picker(AppLocalization.string("Authentication"), selection: $model.sshAuthMethod) {
        Text(AppLocalization.string("Password")).tag(QuickConnectFormModel.SSHAuthMethod.password)
        Text(AppLocalization.string("Keychain credential")).tag(QuickConnectFormModel.SSHAuthMethod.keychainCredential)
        Text(AppLocalization.string("SSH agent")).tag(QuickConnectFormModel.SSHAuthMethod.sshAgent)
      }
      .accessibilityLabel(AppLocalization.string("Authentication method"))

      switch model.sshAuthMethod {
      case .password:
        SecureField(AppLocalization.string("Password"), text: $model.sshPassword)
          .privacySensitive()
          .accessibilityLabel(AppLocalization.string("SSH Password"))
      case .keychainCredential:
        if model.isPreparing {
          ProgressView()
            .accessibilityLabel(AppLocalization.string("Quick Connect"))
        } else if let error = model.preparationError {
          Text(error).font(.caption).foregroundStyle(.red)
        } else if model.credentialRefs.isEmpty {
          Text(AppLocalization.string("No saved Keychain credentials. Add one in Security → Credentials."))
            .font(.caption)
            .foregroundStyle(.secondary)
          Button(AppLocalization.string("Open Security → Credentials")) {
            dismiss()
            NotificationCenter.default.post(name: .openCredentialsVault, object: nil)
          }
        } else {
          Picker(AppLocalization.string("Credential"), selection: $model.selectedCredentialID) {
            ForEach(model.credentialRefs) { record in
              Text("\(record.label) — \(record.kind.localizedTitle)").tag(Optional(record.id))
            }
          }
          TextField(
            AppLocalization.string("Key file (optional)"),
            text: $model.sshKeyFilePath,
            prompt: Text("~/.ssh/id_ed25519")
          )
          .accessibilityLabel(AppLocalization.string("Optional private key file path for passphrase authentication"))
        }
      case .sshAgent:
        Label(AppLocalization.string("Using active agent from SSH_AUTH_SOCK"), systemImage: "key.fill")
          .font(.caption)
          .foregroundStyle(.secondary)
      }
    }
  }

  var rdpConfigurationSection: some View {
    Section(AppLocalization.string("Remote Desktop (RDP)")) {
      Picker(AppLocalization.string("Mode"), selection: $model.rdpLaunchMode) {
        ForEach(RdpLaunchMode.allCases) { mode in
          Text(mode.localizedTitle).tag(mode)
        }
      }
      .pickerStyle(.segmented)

      if model.rdpLaunchMode == .embedded {
        TextField(AppLocalization.string("Username"), text: $model.rdpUsername)
          .accessibilityLabel(AppLocalization.string("RDP Username"))

        if model.isPreparing {
          ProgressView()
            .accessibilityLabel(AppLocalization.string("Quick Connect"))
        } else if let error = model.preparationError {
          Text(error).font(.caption).foregroundStyle(.red)
        } else if model.credentialRefs.isEmpty {
          Text(AppLocalization.string("No saved Keychain credentials. Add one in Security → Credentials."))
            .font(.caption)
            .foregroundStyle(.secondary)
          Button(AppLocalization.string("Open Security → Credentials")) {
            dismiss()
            NotificationCenter.default.post(name: .openCredentialsVault, object: nil)
          }
        } else {
          Picker(AppLocalization.string("Keychain Credential"), selection: $model.selectedCredentialID) {
            ForEach(model.credentialRefs) { record in
              Text("\(record.label) — \(record.kind.localizedTitle)").tag(Optional(record.id))
            }
          }
        }
      } else {
        if model.isPreparing {
          ProgressView()
            .accessibilityLabel(AppLocalization.string("Quick Connect"))
        } else if model.isRdpClientAvailable {
          HStack(spacing: 8) {
            Image(systemName: "checkmark.circle.fill")
              .foregroundStyle(.green)
            Text(AppLocalization.string("Microsoft Windows App is available"))
              .font(.callout)
          }
        } else {
          VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 8) {
              Image(systemName: "exclamationmark.triangle.fill")
                .foregroundStyle(.yellow)
              Text(AppLocalization.string("Microsoft Windows App not found"))
                .font(.callout.bold())
            }
            Text(AppLocalization.string("Windows App (or Microsoft Remote Desktop) was not found in Applications. Please install it, or copy the endpoint above to connect manually."))
              .font(.caption)
              .foregroundStyle(.secondary)
          }
        }

        if case .launching = model.launchState {
          HStack(spacing: 8) {
            ProgressView().controlSize(.small)
            Text(AppLocalization.string("Launching Windows App…"))
              .font(.callout)
          }
        } else if case .failed(let message) = model.launchState {
          HStack(spacing: 8) {
            Image(systemName: "xmark.circle.fill").foregroundStyle(.red)
            Text(message).font(.caption).foregroundStyle(.red)
          }
        }
      }
    }
  }

}

/// Window content for an ephemeral Quick Connect SSH session.
/// Uses the standard `SSHSessionViewModel`, `HostTrustReviewView`, `KeyMismatchView`, and `SSHTerminalView`
/// without persisting any host record, SSH settings, or session-restore layout.
struct QuickConnectSSHSessionWindowView: View {
  @ObservedObject private var registry = QuickConnectSessionRegistry.shared
  let windowID: String

  var body: some View {
    if let entry = registry.entry(for: windowID) {
      QuickConnectSSHSessionContentView(entry: entry)
        .onDisappear {
          registry.close(windowID: windowID)
        }
    } else {
      UnavailableSessionView(title: AppLocalization.string("SSH session unavailable"), symbol: "terminal")
    }
  }
}

private struct QuickConnectSSHSessionContentView: View {
  let entry: QuickConnectSessionRegistry.Entry
  @State private var viewModel: SSHSessionViewModel?

  var body: some View {
    Group {
      if let viewModel {
        QuickConnectSSHSessionContent(entry: entry, viewModel: viewModel)
      } else {
        ProgressView()
      }
    }
    .frame(minWidth: 700, minHeight: 540)
    .task {
      if viewModel == nil {
        viewModel = SSHSessionViewModel(host: entry.host)
      }
    }
  }
}

private struct QuickConnectSSHSessionContent: View {
  @Environment(\.dismiss) private var dismiss
  let entry: QuickConnectSessionRegistry.Entry
  @Bindable var viewModel: SSHSessionViewModel
  private let openRequests = SSHWindowOpenRequests.shared
  @State private var openLifecycle = SSHSessionOpenLifecycle()
  @State private var connectToken = 0
  @State private var confirmingRotation = false
  @State private var localPortString = "5432"
  @State private var tunnelRemoteHost = "127.0.0.1"
  @State private var tunnelRemotePortString = "5432"
  @State private var tunnelValidationError: String?

  private var username: String {
    entry.target.username ?? NSUserName()
  }

  private var portString: String {
    String(entry.target.port)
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

  private var isAuthRejectionOutput: Bool {
    viewModel.terminalOutput.localizedCaseInsensitiveContains("Permission denied")
      || viewModel.terminalOutput.localizedCaseInsensitiveContains("Authentication failed")
  }

  var body: some View {
    NavigationStack {
      VStack(spacing: 0) {
        if viewModel.host.environment == .production {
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
        }

        HStack {
          Text("\(username)@\(entry.target.endpointString)")
            .font(.system(.subheadline, design: .monospaced))
          Spacer()
          actionButton
        }
        .padding(12)
        .background(.bar)

        Divider()

        SessionStatusBar(
          viewModel: viewModel,
          username: username,
          portString: portString,
          isAuthRejectionOutput: isAuthRejectionOutput
        )
        Divider()

        if isRunning || !viewModel.localTunnels.isEmpty {
          TunnelPanelView(
            viewModel: viewModel,
            isRunning: isRunning,
            localPortString: $localPortString,
            tunnelRemoteHost: $tunnelRemoteHost,
            tunnelRemotePortString: $tunnelRemotePortString,
            tunnelValidationError: $tunnelValidationError
          )
          Divider()
        }

        mainContentView
      }
      .frame(minWidth: 700, minHeight: 540)
      .navigationTitle(AppLocalization.format("SSH: %1$@", entry.target.endpointString))
      .toolbar {
        ToolbarItem(placement: .principal) {
          EnvironmentBadge(environment: viewModel.host.environment)
        }
      }
      .interactiveDismissDisabled(viewModel.hasLiveSession)
      .background(WindowCloseGuard {
        guard viewModel.hasLiveSession else { return true }
        let alert = NSAlert()
        alert.messageText = AppLocalization.string("Close and disconnect?")
        alert.addButton(withTitle: AppLocalization.string("Keep Session"))
        alert.addButton(withTitle: AppLocalization.string("Disconnect and Close"))
        return alert.runModal() == .alertSecondButtonReturn
      })
      .onReceive(NotificationCenter.default.publisher(for: NSApplication.willTerminateNotification)) { _ in
        viewModel.terminateSync()
      }
      .onChange(of: openRequests.revision, initial: true) { _, _ in
        guard openRequests.consume(hostID: entry.windowID, hasActiveSession: isActiveAttempt) else { return }
        connectToken += 1
      }
      .task(id: connectToken) {
        if openLifecycle.consume(requestToken: connectToken, status: viewModel.status) {
          startConnection()
        }
      }
      .onDisappear {
        viewModel.disconnect()
      }
    }
  }

  @ViewBuilder
  private var actionButton: some View {
    if viewModel.status == .idle {
      Button(AppLocalization.string("Connect")) { startConnection() }
        .buttonStyle(WorkspacePrimaryButtonStyle())
    } else if case .disconnected(let exitCode) = viewModel.status {
      let isAuthFailure = exitCode == 255 && isAuthRejectionOutput
      Button(isAuthFailure ? AppLocalization.string("Retry") : AppLocalization.string("Reconnect")) {
        startConnection()
      }
      .buttonStyle(WorkspacePrimaryButtonStyle())
    } else if case .failed = viewModel.status {
      Button(AppLocalization.string("Retry")) { startConnection() }
        .buttonStyle(WorkspacePrimaryButtonStyle())
    } else if isVerifying || isConnecting {
      Button(AppLocalization.string("Cancel")) { viewModel.disconnect() }
        .buttonStyle(WorkspaceSecondaryButtonStyle())
    } else if isRunning {
      Button(AppLocalization.string("Disconnect")) { viewModel.disconnect() }
        .buttonStyle(WorkspaceSecondaryButtonStyle())
    }
  }

  @ViewBuilder
  private var mainContentView: some View {
    switch viewModel.status {
    case .hostTrustRequired(let challenge):
      HostTrustReviewView(viewModel: viewModel, challenge: challenge)
    case .hostKeyMismatch(let recordedKeys, let presentedKey):
      KeyMismatchView(
        viewModel: viewModel,
        recordedKeys: recordedKeys,
        presentedKey: presentedKey,
        confirmingRotation: $confirmingRotation
      )
    default:
      SSHTerminalView(viewModel: viewModel, isActive: isRunning)
    }
  }

  private func startConnection() {
    viewModel.connect(
      username: username,
      port: entry.target.port,
      authentication: entry.authentication,
      proxyJump: nil
    )
  }
}

