import AppCore
import SwiftUI

/// Sheet providing interactive terminal view, honest connection state, and lifecycle controls.
struct SSHSessionSheet: View {
  @Environment(\.dismiss) private var dismiss
  @StateObject private var viewModel: SSHSessionViewModel

  @State private var username: String = NSUserName()
  @State private var portString: String = "22"
  @State private var validationError: String?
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

        // Terminal text area or status view
        terminalArea
        Divider()

        // Terminal input line (when active)
        inputBar
      }
      .frame(minWidth: 680, minHeight: 520)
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
          .disabled(isRunning || isConnecting)
          .accessibilityLabel("User")
      }

      HStack(spacing: 4) {
        Text("Port:")
          .font(.caption)
          .foregroundStyle(.secondary)
        TextField("22", text: $portString)
          .textFieldStyle(.roundedBorder)
          .frame(width: 70)
          .disabled(isRunning || isConnecting)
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
    case .connecting:
      Text("Verifying host key and launching SSH process…")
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

  private var placeholderText: String {
    if isConnecting {
      return "Connecting to host..."
    } else if viewModel.status == .idle {
      return "Ready to connect."
    } else {
      return "No output received."
    }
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
