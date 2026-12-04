import AppCore
import SwiftUI

struct HostTrustReviewView: View {
  var viewModel: SSHSessionViewModel
  let challenge: SSHHostTrustChallenge
  var body: some View {
    ScrollView {
      VStack(alignment: .leading, spacing: 16) {
        HStack(spacing: 12) {
          Image(systemName: "questionmark.key.filled")
            .font(.largeTitle)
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
        .clipShape(.rect(cornerRadius: 8))

        if let art = challenge.presentedKey.visualArt {
          DisclosureGroup(AppLocalization.string("View Key Randomart")) {
            Text(art)
              .font(.system(.caption, design: .monospaced))
              .textSelection(.enabled)
              .padding(8)
              .frame(maxWidth: .infinity, alignment: .leading)
              .background(Color(nsColor: .textBackgroundColor))
              .clipShape(.rect(cornerRadius: 6))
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

  private var trustReviewInstructions: String {
    let verification = AppLocalization.string("Check this fingerprint with your system administrator or trusted records before trusting this host.")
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

}

struct KeyMismatchView: View {
  var viewModel: SSHSessionViewModel
  let recordedKeys: [SSHHostKeyRecord]
  let presentedKey: SSHHostKeyRecord
  @Binding var confirmingRotation: Bool
  var body: some View {
    ScrollView {
      VStack(alignment: .leading, spacing: 16) {
        HStack(spacing: 12) {
          Image(systemName: "exclamationmark.shield.fill")
            .font(.largeTitle)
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
          .clipShape(.rect(cornerRadius: 6))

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
            .clipShape(.rect(cornerRadius: 6))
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
}

struct TunnelPanelView: View {
  var viewModel: SSHSessionViewModel
  let isRunning: Bool
  @Binding var localPortString: String
  @Binding var tunnelRemoteHost: String
  @Binding var tunnelRemotePortString: String
  @Binding var tunnelValidationError: String?
  @State private var isSOCKS = false
  @State private var socksPortString = "1080"

  private var socksValidationError: String? {
    do {
      _ = try SSHSessionViewModel.dynamicTunnelConfiguration(localPort: socksPortString)
      return nil
    } catch { return socksPortString.isEmpty ? nil : error.localizedDescription }
  }

  var body: some View {
    VStack(alignment: .leading, spacing: 10) {
      HStack {
        Label(AppLocalization.string("SSH Tunnels"), systemImage: "point.3.connected.trianglepath.dotted")
          .font(.headline)
        Spacer()
        Text(AppLocalization.format("Loopback only · %1$@/%2$@", String(describing: viewModel.localTunnels.count), String(describing: NativeSSHSession.maximumLocalTunnels)))
          .font(.caption)
          .foregroundStyle(.secondary)
      }

      Picker(AppLocalization.string("Forwarding mode"), selection: $isSOCKS) {
        Text(AppLocalization.string("Local forward")).tag(false)
        Text(AppLocalization.string("SOCKS proxy")).tag(true)
      }
      .pickerStyle(.segmented)
      .onChange(of: isSOCKS) { _, _ in
        tunnelValidationError = nil
        viewModel.clearTunnelError()
      }

      ViewThatFits(in: .horizontal) {
        HStack(spacing: 8) { tunnelForm }
        VStack(alignment: .leading, spacing: 8) { tunnelForm }
      }

      if isSOCKS {
        if let error = socksValidationError {
          Text(error).font(.caption).foregroundStyle(.red)
        }
        Label(AppLocalization.string("Traffic exits from the SSH server and can reach any host the server can reach. Only apps on this Mac can use the proxy (127.0.0.1)."), systemImage: "info.circle")
          .font(.caption)
          .foregroundStyle(.secondary)
          .fixedSize(horizontal: false, vertical: true)
      }

      if let error = tunnelValidationError ?? viewModel.tunnelError {
        Text(error)
          .font(.caption)
          .foregroundStyle(.red)
      }

      if viewModel.localTunnels.isEmpty {
        Text(AppLocalization.string("No active tunnels. Choose a forwarding mode and local port."))
          .font(.caption)
          .foregroundStyle(.secondary)
      } else {
        ForEach(viewModel.localTunnels) { tunnel in
          HStack(spacing: 10) {
            Image(systemName: tunnel.configuration.kind == .dynamic ? "network" : "arrow.left.arrow.right")
              .accessibilityHidden(true)
            Text(SSHSessionViewModel.tunnelSummary(tunnel.configuration))
              .font(.system(.caption, design: .monospaced))
              .textSelection(.enabled)
              .frame(maxWidth: .infinity, alignment: .leading)
            if tunnel.configuration.kind == .dynamic {
              Button {
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString("127.0.0.1:\(tunnel.configuration.localPort)", forType: .string)
              } label: {
                Image(systemName: "doc.on.doc")
              }
              .help(AppLocalization.string("Copy proxy address"))
              .accessibilityLabel(AppLocalization.format("Copy SOCKS proxy address on port %1$@", String(tunnel.configuration.localPort)))
            }
            tunnelStateLabel(tunnel.state)
              .help(tunnel.failureDetails ?? "")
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
  private var tunnelForm: some View {
    if isSOCKS {
      Text(AppLocalization.string("SOCKS local port"))
      TextField("1080", text: $socksPortString)
        .frame(width: 100)
        .accessibilityLabel(AppLocalization.string("SOCKS local port"))
    } else {
      TextField(AppLocalization.string("Local port"), text: $localPortString)
        .frame(width: 100)
        .accessibilityLabel(AppLocalization.string("Local tunnel port"))
      TextField(AppLocalization.string("Remote host"), text: $tunnelRemoteHost)
        .accessibilityLabel(AppLocalization.string("Remote tunnel target host"))
      TextField(AppLocalization.string("Remote port"), text: $tunnelRemotePortString)
        .frame(width: 110)
        .accessibilityLabel(AppLocalization.string("Remote tunnel target port"))
    }
    Button(AppLocalization.string("Start Tunnel"), systemImage: "plus") {
      startTunnelFromForm()
    }
    .disabled(!isRunning || viewModel.localTunnels.count >= NativeSSHSession.maximumLocalTunnels || (isSOCKS && socksValidationError != nil))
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
    if isSOCKS {
      tunnelValidationError = nil
      viewModel.startDynamicTunnel(localPort: socksPortString)
      return
    }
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

}

struct SessionStatusBar<Actions: View>: View {
  var viewModel: SSHSessionViewModel
  let endpoint: String
  let isAuthRejectionOutput: Bool
  @ViewBuilder let actions: () -> Actions

  var body: some View {
    VStack(alignment: .leading, spacing: 6) {
      HStack(spacing: 8) {
        Text(endpoint)
          .font(.system(.subheadline, design: .monospaced).weight(.semibold))
          .lineLimit(1)
          .truncationMode(.middle)
          .help(endpoint)
          .accessibilityAddTraits(.isHeader)
        Spacer(minLength: 0)
        EnvironmentBadge(environment: viewModel.host.environment)
          .fixedSize()
      }
      ViewThatFits(in: .horizontal) {
        HStack(spacing: 8) {
          statusLabel.fixedSize(horizontal: true, vertical: false)
          Spacer(minLength: 0)
          HStack(spacing: 6, content: actions).fixedSize()
        }
        VStack(alignment: .leading, spacing: 6) {
          statusLabel
          ViewThatFits(in: .horizontal) {
            HStack(spacing: 6, content: actions).fixedSize()
            ScrollView(.horizontal) { HStack(spacing: 6, content: actions) }
          }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
      }
    }
    .padding(.horizontal, 12)
    .padding(.vertical, 8)
    .background(.background)
  }

  private var statusLabel: some View {
    Label {
      statusDescription
        .fixedSize(horizontal: false, vertical: true)
    } icon: {
      Image(systemName: statusIcon)
        .accessibilityHidden(true)
    }
    .font(.caption)
    .foregroundStyle(.secondary)
  }

  private var statusIcon: String {
    switch viewModel.status {
    case .idle: "circle"
    case .verifyingHost: "hourglass"
    case .hostTrustRequired: "key"
    case .hostKeyMismatch: "xmark.shield"
    case .connecting: "hourglass"
    case .running: viewModel.isAuthenticated ? "checkmark.circle.fill" : "hourglass"
    case .disconnected(let exitCode):
      exitCode == 255 && isAuthRejectionOutput ? "exclamationmark.circle" : "minus.circle"
    case .failed: "exclamationmark.circle"
    }
  }

  private var statusDescription: Text {
    switch viewModel.status {
    case .idle:
      return Text(AppLocalization.string("Not connected"))
    case .verifyingHost(let host, let port):
      let endpointRole = AppLocalization.string(viewModel.trustEndpointRole == .jumpHost ? "jump host" : "target host")
      return Text(AppLocalization.format("Checking the %1$@ key for %2$@:%3$@…", endpointRole, host, String(port)))
    case .hostTrustRequired:
      return Text(trustChallengeStatus)
    case .hostKeyMismatch:
      return Text(viewModel.trustEndpointRole == .jumpHost
        ? AppLocalization.string("Jump host key mismatch — blocked before jump authentication")
        : AppLocalization.string("Host key mismatch — target authentication is blocked"))
    case .connecting:
      return Text(AppLocalization.string("Connecting…"))
    case .running:
      return Text(AppLocalization.string(viewModel.isAuthenticated ? "Connected" : "Connecting…"))
    case .disconnected(let exitCode):
      if exitCode == 255 && isAuthRejectionOutput {
        return Text(AppLocalization.string("Authentication failed. Check your username and password, then try again."))
      }
      return Text(AppLocalization.string("Disconnected"))
    case .failed(let message):
      return Text(AppLocalization.format("Connection failed: %1$@", message))
    }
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

}

extension SessionStatusBar where Actions == EmptyView {
  init(viewModel: SSHSessionViewModel, username: String, portString: String, isAuthRejectionOutput: Bool) {
    self.init(viewModel: viewModel, endpoint: "\(username)@\(viewModel.host.address):\(portString)",
      isAuthRejectionOutput: isAuthRejectionOutput) { EmptyView() }
  }
}

#if DEBUG
#Preview("TunnelPanelView") {
  TunnelPanelView(viewModel: SSHSessionViewModel(host: PreviewFixtures.host), isRunning: false, localPortString: .constant("5432"), tunnelRemoteHost: .constant("127.0.0.1"), tunnelRemotePortString: .constant("5432"), tunnelValidationError: .constant(nil)).frame(width: 600, height: 400)
}

#Preview("SessionStatusBar") {
  SessionStatusBar(viewModel: SSHSessionViewModel(host: PreviewFixtures.host), endpoint: "user@example.test:22", isAuthRejectionOutput: false) {
    Button(AppLocalization.string("Connect")) {}
      .buttonStyle(WorkspacePrimaryButtonStyle())
  }
  .frame(width: 700, height: 80)
}

#endif
#if DEBUG
#Preview("HostTrustReviewView") {
  HostTrustReviewView(viewModel: SSHSessionViewModel(host: PreviewFixtures.host),
    challenge: SSHHostTrustChallenge(host: "example.test", port: 22, presentedKey: PreviewFixtures.hostKey))
    .frame(width: 700, height: 500)
}

#Preview("KeyMismatchView") {
  KeyMismatchView(viewModel: SSHSessionViewModel(host: PreviewFixtures.host), recordedKeys: [PreviewFixtures.hostKey],
    presentedKey: PreviewFixtures.hostKey, confirmingRotation: .constant(false)).frame(width: 700, height: 500)
}
#endif
