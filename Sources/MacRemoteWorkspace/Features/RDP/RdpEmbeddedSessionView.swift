import AppCore
import SwiftUI

/// Resolves RDP session presentation copy via `AppLocalization` so fallback English is used until S1-05 catalog sync.
func rdpSessionText(_ key: String) -> String {
  AppLocalization.string(key)
}

/// Embedded native RDP session viewer with Metal rendering, host certificate verification,
/// floating session toolbar, and crash recovery (US-021, FR-021).
public struct RdpEmbeddedSessionView: View {
  @Environment(\.dismiss) var dismiss

  let host: HostRecord
  let options: RdpConnectionOptions
  let renderer: RdpMetalRenderer
  /// Creates a fresh session for the host; a finished session cannot be reused. When nil, no Reconnect action is offered.
  let onReconnect: (() -> Void)?
  let onRevokeTrustedCertificate: (@MainActor () async throws -> Void)?

  let tunnelName: String?
  let mcpRegistration: MCPLiveSessionRegistration?
  let autoReconnect: RdpSessionWindowRegistry.Retry?
  let onCancelReconnect: (() -> Void)?

  @StateObject var model: RdpEmbeddedSessionModel
  @State var isToolbarHidden = false
  @State var isShowingAI = false
  @State private var isSelectingAIRegion = false
  @State private var selectedAIRegion: CGRect?
  @State var aiSidebarWidth: CGFloat = 380
  @State var showingRevokeCertConfirmation = false
  @State var isRevokingCert = false
  @State var revokeCertError: String? = nil

  var isConnected: Bool { model.state == .connected }
  var isViewOnly: Bool { model.isViewOnly }
  var canReconnect: Bool {
    guard onReconnect != nil else { return false }
    switch model.state {
    case .failed, .disconnected, .interrupted: return true
    default: return false
    }
  }

  public init(
    host: HostRecord,
    session: NativeRdpSession,
    renderer: RdpMetalRenderer = RdpMetalRenderer(),
    onReconnect: (() -> Void)? = nil,
    onRevokeTrustedCertificate: (@MainActor () async throws -> Void)? = nil
  ) {
    self.init(host: host, session: session, renderer: renderer, onReconnect: onReconnect, onRevokeTrustedCertificate: onRevokeTrustedCertificate, autoReconnect: nil)
  }

  init(
    host: HostRecord,
    session: NativeRdpSession?,
    renderer: RdpMetalRenderer = RdpMetalRenderer(),
    onReconnect: (() -> Void)? = nil,
    onRevokeTrustedCertificate: (@MainActor () async throws -> Void)? = nil,
    autoReconnect: RdpSessionWindowRegistry.Retry?,
    onCancelReconnect: (() -> Void)? = nil,
    onSessionState: @escaping (NativeRdpSessionState) -> Void = { _ in },
    model: RdpEmbeddedSessionModel? = nil,
    tunnel: RdpSessionTunnel? = nil,
    mcpRegistration: MCPLiveSessionRegistration? = nil
  ) {
    self.tunnelName = tunnel?.name
    self.mcpRegistration = mcpRegistration
    self.host = host
    self.options = tunnel?.options ?? session?.configuration.options ?? RdpConnectionOptions()
    self.renderer = renderer
    self.onReconnect = onReconnect
    self.onRevokeTrustedCertificate = onRevokeTrustedCertificate
    self.autoReconnect = autoReconnect
    self.onCancelReconnect = onCancelReconnect
    _model = StateObject(wrappedValue: model ?? RdpEmbeddedSessionModel(session: session, renderer: renderer, onSessionState: onSessionState, tunnel: tunnel))
  }

  @MainActor
  static func preemptMCPOnLocalInput(
    session: NativeRdpSession?, sessionID: UUID?, agentModel: MCPAgentViewModel, service: MCPAgentService,
    schedule: (@escaping @Sendable () async -> Void) -> Void = { work in Task { await work() } }
  ) {
    let result = session?.preemptMCPInputAndReleaseHeldWithStatus()
    guard let id = sessionID else { return }
    if let session, let fence = result?.preemptedFence {
      let transportID = session.transportID
      schedule { await service.preemptRDPLease(sessionID: id, transportID: transportID, matchingFence: fence) }
    } else if session == nil, let lease = agentModel.activeRDPLease(for: id) {
      schedule { await service.preemptRDPLease(sessionID: id, matchingLeaseID: lease.id) }
    }
  }

  public var body: some View {
    HStack(spacing: 0) {
    ZStack {
      Color.black.ignoresSafeArea()

      // Metal Rendering View
      RdpMetalView(
        renderer: renderer,
        frameRevision: model.frameRevision,
        options: options,
        isViewOnly: isViewOnly || isSelectingAIRegion,
        onResize: { resolution in
          model.updateResolution(resolution)
        },
        // The AppKit view stays first responder, so input must be gated here and in NativeRdpSession, not only by hit testing.
        onKeyEvent: { event in
          model.session?.sendKeyEvent(event)
        },
        onPointerEvent: { x, y, flags in
          model.session?.sendPointerEvent(x: x, y: y, buttonFlags: flags)
        },
        onLocalUserInput: {
          Self.preemptMCPOnLocalInput(
            session: model.session, sessionID: mcpRegistration?.id,
            agentModel: AppLifecycle.shared.mcpAgentViewModel, service: AppLifecycle.shared.mcpAgentService
          )
        },
        onClipboardFocus: { model.session?.setClipboardFocused($0) },
        onHostViewReady: { model.bindHostView($0) }
      )
      .ignoresSafeArea()
      .allowsHitTesting(isConnected && !isViewOnly && !isSelectingAIRegion)

      if !isConnected {
        Color.black.opacity(0.55).ignoresSafeArea()
      }

      if let error = model.renderError {
        rendererFailureOverlay(error)
      }

      // Floating Session Toolbar
      VStack {
        // A full-width ScrollView would swallow remote clicks beside the toolbar; scroll only when it overflows.
        if isToolbarHidden {
          Button {
            isToolbarHidden = false
          } label: {
            Image(systemName: "chevron.compact.down")
              .padding(.horizontal, 12)
              .padding(.vertical, 2)
          }
          .buttonStyle(.borderless)
          .modifier(WorkspaceChrome())
          .help(AppLocalization.string("Show Toolbar"))
          .accessibilityLabel(AppLocalization.string("Show Toolbar"))
        } else {
          ViewThatFits(in: .horizontal) {
            floatingToolbar
            ScrollView(.horizontal) {
              floatingToolbar
            }
          }
          .fixedSize(horizontal: false, vertical: true)
          .padding(.top, 12)
        }
        Spacer()
        if let message = model.clipboardStatus, isConnected {
          RdpClipboardStatusView(message: message, busy: model.clipboardBusy) {
            model.session?.cancelClipboardFiles()
          }
          .padding(16)
        }
      }

      // State Overlays
      if let retry = autoReconnect, !isConnected {
        reconnectingOverlay(retry)
      } else {
        switch model.state {
        case .idle, .resolving, .connecting, .authenticating:
          if model.renderError == nil { connectingOverlay }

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
          disconnectedBanner(reason: .networkDrop)

        case .disconnecting:
          statusOverlay(AppLocalization.string("Disconnecting…"))

        case .connected:
          if !model.hasReceivedFrame { firstFrameOverlay }
        }
      }
      if isSelectingAIRegion && isConnected, let frame = renderer.currentFrameSize {
        RdpAIRegionSelectionOverlay(frame: frame) { region in
          selectedAIRegion = region
          isSelectingAIRegion = false
        } onCancel: {
          isSelectingAIRegion = false
        }
      }
    }
    if isShowingAI {
      AISidebarResizeDivider(width: $aiSidebarWidth)
      AIAssistantPanelView(mode: .rdp, targetName: host.displayName, sessionID: model.rdpSessionToken,
        host: host, rdpSessionModel: model, selectedCropRegion: $selectedAIRegion,
        isSelectingRegion: $isSelectingAIRegion, onCancelRDPScreenOCR: { model.cancelPendingCapture() },
        onClose: {
          isShowingAI = false
          isSelectingAIRegion = false
          model.cancelPendingCapture()
        })
        .frame(width: aiSidebarWidth)
    }
    }
    .background(WindowCloseGuard {
      switch model.state {
      case .idle, .disconnected, .failed: return true
      default:
        let alert = NSAlert()
        alert.messageText = AppLocalization.string("Close and disconnect?")
        alert.addButton(withTitle: AppLocalization.string("Keep Session"))
        alert.addButton(withTitle: AppLocalization.string("Disconnect and Close"))
        return alert.runModal() == .alertSecondButtonReturn
      }
    })
    .frame(minWidth: 800, minHeight: 600)
    .navigationTitle(AppLocalization.format("Remote Desktop — %1$@", String(describing: host.displayName)))
    .overlay(alignment: .bottomLeading) {
      if let tunnelName {
        Label(AppLocalization.format("Tunneled via %@", tunnelName), systemImage: "lock")
          .padding(8)
          .background(.regularMaterial, in: Capsule())
          .padding()
          .allowsHitTesting(false)
      }
    }
    .overlay(alignment: .top) {
      mcpRDPControlBanner
    }
    .overlay(alignment: .bottomTrailing) {
      mcpStatusBadge
    }
    .onReceive(model.$inputPolicy.removeDuplicates()) { policy in
      guard let session = model.connectedSession else { return }
      mcpRegistration?.updateState(.connected, isViewOnly: policy.isViewOnly, rdpSession: session)
    }
    .onChange(of: isShowingAI) { _, showing in
      if !showing { isSelectingAIRegion = false }
    }
    .onChange(of: model.captureSessionResetToken) { _, _ in
      isSelectingAIRegion = false
      selectedAIRegion = nil
    }
    .onAppear { model.start() }
    .onDisappear { model.stop() }
  }

}
