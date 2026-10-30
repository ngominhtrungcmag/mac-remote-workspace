import AppCore
import SwiftUI

/// Sheet providing interactive terminal view, honest connection state, host trust verification dialogs, and lifecycle controls.
struct SSHSessionSheet: View {
  @Environment(\.dismiss) private var dismiss
  @StateObject private var viewModel: SSHSessionViewModel

  @State private var username: String = NSUserName()
  @State private var portString: String = "22"
  @State private var validationError: String?
  @State private var localPortString: String = "5432"
  @State private var tunnelRemoteHost: String = "127.0.0.1"
  @State private var tunnelRemotePortString: String = "5432"
  @State private var tunnelValidationError: String?
  @FocusState private var inputFocused: Bool

  init(host: HostRecord) {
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

  private var isUsernameValid: Bool {
    let trimmed = username.trimmingCharacters(in: .whitespacesAndNewlines)
    return !trimmed.isEmpty && !trimmed.hasPrefix("-")
  }

  var body: some View {
    NavigationStack {
      VStack(spacing: 0) {
        // Environment warning banner
        if viewModel.host.environment == .production {
          productionWarningBanner
        }

        // Configuration bar
        configurationBar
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
      .navigationTitle("SSH: \(viewModel.host.displayName)")
      .toolbar {
        ToolbarItem(placement: .cancellationAction) {
          Button("Close") {
            viewModel.disconnect()
            dismiss()
          }
        }
      }
      .onReceive(NotificationCenter.default.publisher(for: NSApplication.willTerminateNotification)) { _ in
        viewModel.terminateSync()
      }
      .onDisappear {
        viewModel.disconnect()
      }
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
    HStack(spacing: 12) {
      HStack(spacing: 4) {
        Text("User:")
          .font(.caption)
          .foregroundStyle(.secondary)
        TextField("username", text: $username)
          .textFieldStyle(.roundedBorder)
          .frame(width: 140)
          .disabled(isRunning || isConnecting || isVerifying)
          .accessibilityLabel("User")
      }

      HStack(spacing: 4) {
        Text("Port:")
          .font(.caption)
          .foregroundStyle(.secondary)
        TextField("22", text: $portString)
          .textFieldStyle(.roundedBorder)
          .frame(width: 70)
          .disabled(isRunning || isConnecting || isVerifying)
          .accessibilityLabel("Port")
      }

      if let error = validationError {
        Text(error)
          .font(.caption2)
          .foregroundStyle(.red)
      }

      Spacer()

      if viewModel.status == .idle {
        Button("Connect") {
          performConnect()
        }
        .buttonStyle(.borderedProminent)
      } else if case .disconnected = viewModel.status {
        Button("Reconnect") {
          performConnect()
        }
        .buttonStyle(.borderedProminent)
      } else if case .failed = viewModel.status {
        Button("Retry") {
          performConnect()
        }
        .buttonStyle(.borderedProminent)
      } else if case .verifyingHost = viewModel.status {
        Button("Cancel") {
          viewModel.disconnect()
        }
        .buttonStyle(.bordered)
      } else if case .connecting = viewModel.status {
        Button("Cancel") {
          viewModel.disconnect()
        }
        .buttonStyle(.bordered)
      } else if case .running = viewModel.status {
        Button("Disconnect") {
          viewModel.disconnect()
        }
        .buttonStyle(.bordered)
      }
    }
    .padding(12)
    .background(.bar)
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
    }
    .padding(12)
    .background(.ultraThinMaterial)
  }

  private func performConnect() {
    guard isUsernameValid else {
      validationError = "Username is required and cannot start with '-'"
      return
    }
    guard let port = parsedPort else {
      validationError = "Port must be a valid integer between 1 and 65535"
      return
    }
    validationError = nil
    viewModel.connect(username: username.trimmingCharacters(in: .whitespacesAndNewlines), port: port)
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
    case .disconnected:
      Circle().fill(Color.secondary).frame(width: 10, height: 10)
    case .failed:
      Circle().fill(Color.red).frame(width: 10, height: 10)
    }
  }

  @ViewBuilder
  private var statusDescription: some View {
    switch viewModel.status {
    case .idle:
      Text("Session idle — configure credentials and click Connect")
        .font(.caption)
        .foregroundStyle(.secondary)
    case .verifyingHost(let host, let port):
      Text("Verifying host key out-of-band for \(host):\(port)…")
        .font(.caption)
        .foregroundStyle(.secondary)
    case .hostTrustRequired:
      Text("Unknown host key — verification required before authentication")
        .font(.caption)
        .foregroundStyle(.orange)
    case .hostKeyMismatch:
      Text("Host key mismatch — strictly blocked to prevent man-in-the-middle attacks")
        .font(.caption)
        .foregroundStyle(.red)
    case .connecting:
      Text("Launching strict OpenSSH process…")
        .font(.caption)
        .foregroundStyle(.secondary)
    case .running:
      Text("SSH process running (interactive PTY active)")
        .font(.caption)
        .foregroundStyle(.secondary)
    case .disconnected(let exitCode):
      Text("Disconnected (exit code: \(exitCode.map(String.init) ?? "unknown"))")
        .font(.caption)
        .foregroundStyle(.secondary)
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
            Text("Unknown Host Key")
              .font(.headline)
            Text("The authenticity of endpoint '\(challenge.host):\(challenge.port)' cannot be established.")
              .font(.subheadline)
              .foregroundStyle(.secondary)
          }
        }

        Divider()

        Text("To prevent man-in-the-middle attacks, verify this SHA256 fingerprint out-of-band with your system administrator or infrastructure records before trusting this host.")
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
          Button("Trust & Connect") {
            viewModel.approveTrustChallenge()
          }
          .buttonStyle(.borderedProminent)
          .accessibilityLabel("Trust host key and connect")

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
            Text("Connection strictly blocked. No credentials were sent.")
              .font(.subheadline)
              .bold()
          }
        }

        Divider()

        Text("Someone could be eavesdropping on you right now (man-in-the-middle attack), or the server host key has been rotated. In accordance with strict security requirements, Mac Remote Workspace cannot automatically trust or override mismatched host keys.")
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

        Text("Resolution: If this key rotation is authorized, manually remove the obsolete key from your known_hosts file using 'ssh-keygen -R \(viewModel.host.address)' in Terminal, then retry.")
          .font(.caption)
          .foregroundStyle(.secondary)

        HStack {
          Button("Acknowledge & Close") {
            viewModel.disconnect()
          }
          .buttonStyle(.borderedProminent)
          .accessibilityLabel("Acknowledge host key mismatch and close")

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
    ScrollViewReader { proxy in
      ScrollView {
        VStack(alignment: .leading, spacing: 0) {
          // Bounded honest basic terminal notice
          HStack {
            Image(systemName: "info.circle")
            Text("Plain-text PTY stream. ANSI/full-screen applications (vim, top), hyperlinks, OSC escape actions, and automatic clipboard commands are unsupported.")
          }
          .font(.caption2)
          .foregroundStyle(.secondary)
          .padding(.bottom, 8)

          Text(viewModel.terminalOutput.isEmpty ? placeholderText : viewModel.terminalOutput)
            .font(.system(.body, design: .monospaced))
            .textSelection(.enabled)
            .frame(maxWidth: .infinity, alignment: .topLeading)
            .id("bottom")
        }
        .padding(12)
      }
      .background(Color(nsColor: .textBackgroundColor))
      .onChange(of: viewModel.terminalOutput) { _, _ in
        proxy.scrollTo("bottom", anchor: .bottom)
      }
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

  private var placeholderText: String {
    if isVerifying {
      return "Verifying host key out-of-band before authentication..."
    } else if isConnecting {
      return "Connecting to host..."
    } else if viewModel.status == .idle {
      return "Ready to connect."
    } else {
      return "No output received."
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

  private var inputBar: some View {
    HStack(spacing: 8) {
      TextField("Send command or input…", text: $viewModel.inputBuffer)
        .textFieldStyle(.roundedBorder)
        .font(.system(.body, design: .monospaced))
        .focused($inputFocused)
        .disabled(!isRunning)
        .onSubmit {
          viewModel.inputBuffer.append("\n")
          viewModel.sendInput()
        }
        .accessibilityLabel("Terminal command input")

      Button("Send") {
        viewModel.inputBuffer.append("\n")
        viewModel.sendInput()
      }
      .disabled(!isRunning || viewModel.inputBuffer.isEmpty)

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
