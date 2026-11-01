import AppCore
import SwiftUI

/// Embedded native RDP session viewer with Metal rendering, host certificate verification,
/// floating session toolbar, and crash recovery (US-021, FR-021).
public struct RdpEmbeddedSessionView: View {
  @Environment(\.dismiss) private var dismiss

  let host: HostRecord
  let session: NativeRdpSession
  let renderer: RdpMetalRenderer
  /// Creates a fresh session for the host; a finished session cannot be reused. When nil, no Reconnect action is offered.
  let onReconnect: (() -> Void)?

  @State private var currentState: NativeRdpSessionState = .idle

  private var isConnected: Bool { currentState == .connected }
  private var canReconnect: Bool {
    guard onReconnect != nil else { return false }
    switch currentState {
    case .failed, .disconnected: return true
    default: return false
    }
  }

  public init(
    host: HostRecord,
    session: NativeRdpSession,
    renderer: RdpMetalRenderer = RdpMetalRenderer(),
    onReconnect: (() -> Void)? = nil
  ) {
    self.host = host
    self.session = session
    self.renderer = renderer
    self.onReconnect = onReconnect
  }

  public var body: some View {
    ZStack {
      Color.black.ignoresSafeArea()

      // Metal Rendering View
      RdpMetalView(
        renderer: renderer,
        onResize: { resolution in
          session.updateResolution(resolution)
        },
        // The AppKit view stays first responder, so input must be gated here, not only by hit testing.
        onKeyEvent: { event in
          guard session.state == .connected else { return }
          session.sendKeyEvent(event)
        },
        onPointerEvent: { x, y, flags in
          guard session.state == .connected else { return }
          session.sendPointerEvent(x: x, y: y, buttonFlags: flags)
        }
      )
      .ignoresSafeArea()
      .allowsHitTesting(isConnected)

      if !isConnected {
        Color.black.opacity(0.55).ignoresSafeArea()
      }

      // Floating Session Toolbar
      VStack {
        floatingToolbar
          .padding(.top, 12)
        Spacer()
      }

      // State Overlays
      switch currentState {
      case .idle, .resolving, .connecting, .authenticating:
        connectingOverlay

      case .verifyingCertificate(let challenge):
        certificateTrustSheet(challenge: challenge)

      case .disconnected(let reason):
        if reason == .helperCrashed {
          helperCrashedBanner
        } else if reason == .certificateRejected {
          certificateRejectedBanner
        } else {
          disconnectedBanner(reason: reason)
        }

      case .failed(let error):
        errorOverlay(error: error)

      case .interrupted:
        statusOverlay("Connection interrupted. Trying to recover…")

      case .disconnecting:
        statusOverlay("Disconnecting…")

      case .connected:
        EmptyView()
      }
    }
    .frame(minWidth: 800, minHeight: 600)
    .onAppear {
      session.onStateChange = { newState in
        Task { @MainActor in
          self.currentState = newState
        }
      }
      Task {
        do {
          try await session.connect()
        } catch let error as RdpSessionError {
          currentState = .failed(error: error)
        } catch {
          currentState = .failed(error: .protocolViolation(error.localizedDescription))
        }
      }
    }
    .onDisappear {
      session.onStateChange = nil
      Task { await session.disconnect() }
    }
  }

  // MARK: - Floating Toolbar

  private var floatingToolbar: some View {
    HStack(spacing: 12) {
      Label(host.displayName, systemImage: "display")
        .font(.callout.bold())
        .foregroundStyle(.primary)

      EnvironmentBadge(environment: host.environment)

      Divider()
        .frame(height: 16)

      Button {
        for event in RdpScancodeMapper.ctrlAltDelSequence() {
          session.sendKeyEvent(event)
        }
      } label: {
        Label("Send Ctrl+Alt+Del", systemImage: "keyboard")
      }
      .buttonStyle(.bordered)
      .disabled(!isConnected)
      .accessibilityLabel("Send Ctrl+Alt+Del")

      if onReconnect != nil {
        Button {
          onReconnect?()
        } label: {
          Label("Reconnect", systemImage: "arrow.clockwise")
        }
        .buttonStyle(.bordered)
        .disabled(!canReconnect)
        .accessibilityLabel("Reconnect with a new session")
      }

      Button(role: .destructive) {
        Task {
          await session.disconnect()
          dismiss()
        }
      } label: {
        Label("Disconnect", systemImage: "xmark.circle")
      }
      .buttonStyle(.borderedProminent)
      .tint(.red)
      .accessibilityLabel("Disconnect and close")
    }
    .padding(.horizontal, 16)
    .padding(.vertical, 8)
    .background(.ultraThinMaterial)
    .clipShape(Capsule())
    .shadow(radius: 8)
  }

  // MARK: - State Overlays

  private var connectingOverlay: some View {
    VStack(spacing: 16) {
      ProgressView()
        .controlSize(.large)
      Text(connectingStatusText)
        .font(.headline)
    }
    .padding(32)
    .background(.regularMaterial)
    .clipShape(RoundedRectangle(cornerRadius: 16))
  }

  private func statusOverlay(_ text: String) -> some View {
    VStack(spacing: 16) {
      ProgressView().controlSize(.large)
      Text(text).font(.headline)
    }
    .padding(32)
    .background(.regularMaterial)
    .clipShape(RoundedRectangle(cornerRadius: 16))
    .accessibilityElement(children: .combine)
  }

  private var connectingStatusText: String {
    switch currentState {
    case .resolving: return "Resolving host…"
    case .connecting: return "Connecting to Windows desktop…"
    case .authenticating: return "Signing in…"
    default: return "Connecting…"
    }
  }

  private func certificateTrustSheet(challenge: RdpCertificateTrustChallenge) -> some View {
    VStack(spacing: 20) {
      HStack(spacing: 12) {
        Image(systemName: "lock.shield.fill")
          .font(.system(size: 32))
          .foregroundStyle(.yellow)
        VStack(alignment: .leading, spacing: 4) {
          Text("Verify Windows Server Identity")
            .font(.title2.bold())
          Text("First connection to this server. Compare the fingerprint with your administrator before trusting.")
            .font(.subheadline)
            .foregroundStyle(.secondary)
        }
      }

      VStack(alignment: .leading, spacing: 12) {
        LabeledContent("Target Host", value: "\(challenge.host):\(challenge.port)")
        LabeledContent("Common Name (CN)", value: challenge.presentedCertificate.subjectCN)
        LabeledContent("Issuer", value: challenge.presentedCertificate.issuerCN)

        VStack(alignment: .leading, spacing: 6) {
          Text("SHA-256 fingerprint")
            .font(.caption.bold())
            .foregroundStyle(.secondary)
          Text(groupedFingerprint(challenge.presentedCertificate.formattedFingerprint))
            .font(.system(.body, design: .monospaced))
            .accessibilityLabel("SHA-256 fingerprint \(challenge.presentedCertificate.formattedFingerprint.replacingOccurrences(of: ":", with: " "))")
            .textSelection(.enabled)
            .padding(10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Color(.controlBackgroundColor))
            .clipShape(RoundedRectangle(cornerRadius: 8))
        }
      }
      .padding()
      .background(Color(.windowBackgroundColor))
      .clipShape(RoundedRectangle(cornerRadius: 10))

      HStack(spacing: 16) {
        // Reject is the safe default (Esc); trusting needs an explicit click, never Return.
        Button("Reject & Disconnect", role: .cancel) {
          session.rejectCertificate()
        }
        .buttonStyle(.borderedProminent)
        .keyboardShortcut(.cancelAction)

        Button("Trust & Connect") {
          Task {
            do {
              try await session.confirmTrustAndAuthenticate()
            } catch let error as RdpSessionError {
              currentState = .failed(error: error)
            } catch {
              currentState = .failed(error: .protocolViolation(error.localizedDescription))
            }
          }
        }
        .buttonStyle(.bordered)
      }
    }
    .padding(24)
    .frame(maxWidth: 520)
    .background(.regularMaterial)
    .clipShape(RoundedRectangle(cornerRadius: 16))
    .shadow(radius: 20)
  }

  /// Groups "AA:BB:..." into lines of 8 pairs.
  private func groupedFingerprint(_ formatted: String) -> String {
    let pairs = formatted.split(separator: ":").map(String.init)
    return stride(from: 0, to: pairs.count, by: 8)
      .map { pairs[$0..<min($0 + 8, pairs.count)].joined(separator: ":") }
      .joined(separator: "\n")
  }

  private var helperCrashedBanner: some View {
    VStack(spacing: 16) {
      Image(systemName: "exclamationmark.triangle.fill")
        .font(.system(size: 40))
        .foregroundStyle(.orange)
      Text("Remote Desktop Stopped")
        .font(.title2.bold())
      Text("The remote desktop engine stopped unexpectedly. Your app is fine — reconnect to continue.")
        .multilineTextAlignment(.center)
        .font(.subheadline)
        .foregroundStyle(.secondary)

      HStack(spacing: 12) {
        Button("Close") {
          dismiss()
        }
        if onReconnect != nil {
          Button("Reconnect") { onReconnect?() }
            .buttonStyle(.borderedProminent)
        }
      }
    }
    .padding(28)
    .frame(maxWidth: 480)
    .background(.regularMaterial)
    .clipShape(RoundedRectangle(cornerRadius: 16))
    .shadow(radius: 16)
  }

  private var certificateRejectedBanner: some View {
    VStack(spacing: 16) {
      Image(systemName: "xmark.shield.fill")
        .font(.system(size: 40))
        .foregroundStyle(.red)
      Text("Connection Cancelled")
        .font(.title2.bold())
      Text("You rejected the server's certificate, so no credentials were sent.")
        .multilineTextAlignment(.center)
        .font(.subheadline)
        .foregroundStyle(.secondary)

      Button("Close") {
        dismiss()
      }
      .buttonStyle(.borderedProminent)
    }
    .padding(28)
    .frame(maxWidth: 440)
    .background(.regularMaterial)
    .clipShape(RoundedRectangle(cornerRadius: 16))
  }

  private func disconnectedBanner(reason: RdpDisconnectReason) -> some View {
    VStack(spacing: 16) {
      Image(systemName: "power")
        .font(.system(size: 36))
        .foregroundStyle(.secondary)
      Text("Session Disconnected")
        .font(.title2.bold())
      Button("Close") {
        dismiss()
      }
      .buttonStyle(.borderedProminent)
    }
    .padding(24)
    .background(.regularMaterial)
    .clipShape(RoundedRectangle(cornerRadius: 14))
  }

  private func errorOverlay(error: RdpSessionError) -> some View {
    VStack(spacing: 16) {
      Image(systemName: "xmark.circle.fill")
        .font(.system(size: 40))
        .foregroundStyle(.red)
      Text("Connection Failed")
        .font(.title2.bold())
      Text(error.localizedDescription)
        .multilineTextAlignment(.center)
        .font(.subheadline)
        .foregroundStyle(.secondary)

      HStack(spacing: 12) {
        Button("Close") {
          dismiss()
        }
        if onReconnect != nil {
          Button("Retry") { onReconnect?() }
            .buttonStyle(.borderedProminent)
        }
      }
    }
    .padding(28)
    .frame(maxWidth: 460)
    .background(.regularMaterial)
    .clipShape(RoundedRectangle(cornerRadius: 16))
  }
}
