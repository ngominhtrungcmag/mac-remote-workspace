import AppCore
import SwiftUI

extension RdpEmbeddedSessionView {
  // MARK: - Floating Toolbar

  @MainActor
  static func sendCtrlAltDel(
    session: NativeRdpSession?, sessionID: UUID?, agentModel: MCPAgentViewModel, service: MCPAgentService,
    schedule: (@escaping @Sendable () async -> Void) -> Void = { work in Task { await work() } },
    sendKey: ((RdpKeyboardEvent) -> Void)? = nil
  ) {
    Self.preemptMCPOnLocalInput(
      session: session, sessionID: sessionID, agentModel: agentModel, service: service, schedule: schedule
    )
    let deliver = sendKey ?? { session?.sendKeyEvent($0) }
    for event in RdpScancodeMapper.ctrlAltDelSequence() {
      deliver(event)
    }
  }

  var floatingToolbar: some View {
    HStack(spacing: 12) {
      Label(host.displayName, systemImage: "display")
        .font(.callout.bold())
        .foregroundStyle(.primary)

      EnvironmentBadge(environment: host.environment)

      Divider()
        .frame(height: 16)

      Button {
        model.toggleViewOnly()
      } label: {
        Label(
          rdpSessionText("View Only"),
          systemImage: isViewOnly ? "eye.slash.fill" : "eye"
        )
      }
      .buttonStyle(.borderless)
      .help(rdpSessionText(isViewOnly ? "View-only mode is on. Keyboard, mouse, and clipboard input are blocked." : "Toggle view-only mode to block keyboard, mouse, and clipboard input."))
      .accessibilityLabel(rdpSessionText("View Only"))
      .accessibilityValue(rdpSessionText(isViewOnly ? "On" : "Off"))

      Button {
        Self.sendCtrlAltDel(
          session: model.session, sessionID: mcpRegistration?.id, agentModel: AppLifecycle.shared.mcpAgentViewModel,
          service: AppLifecycle.shared.mcpAgentService
        )
      } label: {
        Label(AppLocalization.string("Send Ctrl+Alt+Del"), systemImage: "keyboard")
      }
      .buttonStyle(.borderless)
      .disabled(!isConnected || isViewOnly)
      .accessibilityLabel(AppLocalization.string("Send Ctrl+Alt+Del"))

      Button {
        isShowingAI.toggle()
        if isShowingAI { NSApp.keyWindow?.makeFirstResponder(nil) }
      } label: {
        Label(AppLocalization.string("AI"), systemImage: "sparkles")
      }
      .buttonStyle(.borderless)
      .foregroundStyle(isShowingAI ? Color.accentColor : Color.primary)
      .help(AppLocalization.string("Toggle AI Assistant"))
      .accessibilityLabel(AppLocalization.string("AI Assistant"))

      Button {
        NSApp.keyWindow?.toggleFullScreen(nil)
      } label: {
        Label(AppLocalization.string("Full Screen"), systemImage: "arrow.up.left.and.arrow.down.right")
      }
      .buttonStyle(.borderless)
      .accessibilityLabel(AppLocalization.string("Toggle Full Screen"))

      if onReconnect != nil {
        Button {
          onReconnect?()
        } label: {
          Label(AppLocalization.string("Reconnect"), systemImage: "arrow.clockwise")
        }
        .buttonStyle(.borderless)
        .disabled(!canReconnect)
        .accessibilityLabel(AppLocalization.string("Reconnect with a new session"))
      }

      Button(role: .destructive) {
        dismiss()
      } label: {
        Label(AppLocalization.string("Disconnect"), systemImage: "xmark.circle")
      }
      .buttonStyle(.borderless)
      .tint(.red)
      .accessibilityLabel(AppLocalization.string("Disconnect and close"))

      Button {
        isToolbarHidden = true
      } label: {
        Image(systemName: "chevron.up")
      }
      .buttonStyle(.borderless)
      .help(AppLocalization.string("Hide Toolbar"))
      .accessibilityLabel(AppLocalization.string("Hide Toolbar"))
    }
    .padding(.horizontal, 16)
    .padding(.vertical, 8)
    .buttonStyle(.borderless)
    .modifier(WorkspaceChrome())
    .padding(.horizontal, 16)
  }

  // MARK: - State Overlays

  var connectingOverlay: some View {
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

  var firstFrameOverlay: some View {
    VStack(spacing: 14) {
      if !model.firstFrameTimedOut { ProgressView().controlSize(.large) }
      Text(model.firstFrameTimedOut ? AppLocalization.string("Connected, but no desktop frame has arrived.") : AppLocalization.string("Connected. Waiting for the desktop frame…"))
        .font(.headline)
      if model.firstFrameTimedOut, onReconnect != nil {
        Button(AppLocalization.string("Reconnect")) { onReconnect?() }.buttonStyle(WorkspacePrimaryButtonStyle())
      }
      Text(AppLocalization.string("The session remains open while the server starts its desktop."))
        .font(.caption)
        .foregroundStyle(.secondary)
    }
    .padding(28)
    .background(.regularMaterial)
    .clipShape(RoundedRectangle(cornerRadius: 16))
    .accessibilityElement(children: .contain)
  }

  func rendererFailureOverlay(_ message: String) -> some View {
    VStack(spacing: 16) {
      Image(systemName: "display.trianglebadge.exclamationmark")
        .font(.largeTitle)
        .foregroundStyle(.red)
      Text(AppLocalization.string("Remote Desktop Display Failed")).font(.title2.bold())
      Text(message).multilineTextAlignment(.center).font(.subheadline)
      HStack {
        Button(AppLocalization.string("Close")) { dismiss() }
        if onReconnect != nil {
          Button(AppLocalization.string("Reconnect")) { onReconnect?() }.buttonStyle(WorkspacePrimaryButtonStyle())
        }
      }
    }
    .padding(28)
    .frame(maxWidth: 480)
    .background(.regularMaterial)
    .clipShape(RoundedRectangle(cornerRadius: 16))
  }

  func statusOverlay(_ text: String) -> some View {
    VStack(spacing: 16) {
      ProgressView().controlSize(.large)
      Text(text).font(.headline)
    }
    .padding(32)
    .background(.regularMaterial)
    .clipShape(RoundedRectangle(cornerRadius: 16))
    .accessibilityElement(children: .combine)
  }

  var connectingStatusText: String {
    switch model.state {
    case .resolving: return AppLocalization.string("Resolving host…")
    case .connecting: return AppLocalization.string("Connecting to Windows desktop…")
    case .authenticating: return AppLocalization.string("Signing in…")
    default: return AppLocalization.string("Connecting…")
    }
  }

  func certificateTrustSheet(challenge: RdpCertificateTrustChallenge) -> some View {
    VStack(spacing: 20) {
      HStack(spacing: 12) {
        Image(systemName: "lock.shield.fill")
          .font(.largeTitle)
          .foregroundStyle(.yellow)
        VStack(alignment: .leading, spacing: 4) {
          Text(AppLocalization.string("Verify Windows Server Identity"))
            .font(.title2.bold())
          Text(AppLocalization.string("First connection to this server. Compare the fingerprint with your administrator before trusting."))
            .font(.subheadline)
            .foregroundStyle(.secondary)
        }
      }

      VStack(alignment: .leading, spacing: 12) {
        LabeledContent(AppLocalization.string("Target Host"), value: "\(challenge.host):\(challenge.port)")
        LabeledContent(AppLocalization.string("Common Name (CN)"), value: challenge.presentedCertificate.subjectCN)
        LabeledContent(AppLocalization.string("Issuer"), value: challenge.presentedCertificate.issuerCN)

        VStack(alignment: .leading, spacing: 6) {
          Text(AppLocalization.string("SHA-256 fingerprint"))
            .font(.caption.bold())
            .foregroundStyle(.secondary)
          Text(groupedFingerprint(challenge.presentedCertificate.formattedFingerprint))
            .font(.system(.body, design: .monospaced))
            .accessibilityLabel(AppLocalization.format("SHA-256 fingerprint %1$@", String(describing: challenge.presentedCertificate.formattedFingerprint.replacingOccurrences(of: ":", with: " "))))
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
        Button(AppLocalization.string("Reject & Disconnect"), role: .cancel) {
          model.session?.rejectCertificate()
        }
        .buttonStyle(WorkspacePrimaryButtonStyle())
        .keyboardShortcut(.cancelAction)

        Button(AppLocalization.string("Trust & Connect")) {
          Task {
            do {
              try await model.session?.confirmTrustAndAuthenticate()
            } catch let error as RdpSessionError {
              model.fail(error)
            } catch {
              model.fail(.protocolViolation(error.localizedDescription))
            }
          }
        }
        .buttonStyle(WorkspaceSecondaryButtonStyle())
      }
    }
    .padding(24)
    .frame(maxWidth: 520)
    .background(.regularMaterial)
    .clipShape(RoundedRectangle(cornerRadius: 16))
    .shadow(radius: 20)
  }

  /// Groups "AA:BB:..." into lines of 8 pairs.
  func groupedFingerprint(_ formatted: String) -> String {
    let pairs = formatted.split(separator: ":").map(String.init)
    return stride(from: 0, to: pairs.count, by: 8)
      .map { pairs[$0..<min($0 + 8, pairs.count)].joined(separator: ":") }
      .joined(separator: "\n")
  }

  var helperCrashedBanner: some View {
    VStack(spacing: 16) {
      Image(systemName: "exclamationmark.triangle.fill")
        .font(.largeTitle)
        .foregroundStyle(.orange)
      Text(AppLocalization.string("Remote Desktop Stopped"))
        .font(.title2.bold())
      Text(AppLocalization.string("The remote desktop engine stopped unexpectedly. Your app is fine — reconnect to continue."))
        .multilineTextAlignment(.center)
        .font(.subheadline)
        .foregroundStyle(.secondary)

      HStack(spacing: 12) {
        Button(AppLocalization.string("Close")) {
          dismiss()
        }
        if onReconnect != nil {
          Button(AppLocalization.string("Reconnect")) { onReconnect?() }
            .buttonStyle(WorkspacePrimaryButtonStyle())
        }
      }
    }
    .padding(28)
    .frame(maxWidth: 480)
    .background(.regularMaterial)
    .clipShape(RoundedRectangle(cornerRadius: 16))
    .shadow(radius: 16)
  }

  var certificateRejectedBanner: some View {
    VStack(spacing: 16) {
      Image(systemName: "xmark.shield.fill")
        .font(.largeTitle)
        .foregroundStyle(.red)
      Text(AppLocalization.string("Connection Cancelled"))
        .font(.title2.bold())
      Text(AppLocalization.string("You rejected the server's certificate, so no credentials were sent."))
        .multilineTextAlignment(.center)
        .font(.subheadline)
        .foregroundStyle(.secondary)

      Button(AppLocalization.string("Close")) {
        dismiss()
      }
      .buttonStyle(WorkspacePrimaryButtonStyle())
    }
    .padding(28)
    .frame(maxWidth: 440)
    .background(.regularMaterial)
    .clipShape(RoundedRectangle(cornerRadius: 16))
  }

  func disconnectedBanner(reason: RdpDisconnectReason) -> some View {
    VStack(spacing: 16) {
      Image(systemName: "power")
        .font(.largeTitle)
        .foregroundStyle(.secondary)
      Text(AppLocalization.string(reason == .serverEnded ? "The Windows host ended the session." : "Session Disconnected"))
        .font(.title2.bold())
      Button(AppLocalization.string("Close")) {
        dismiss()
      }
      .buttonStyle(WorkspacePrimaryButtonStyle())
    }
    .padding(24)
    .background(.regularMaterial)
    .clipShape(RoundedRectangle(cornerRadius: 14))
  }

  @ViewBuilder
  func errorOverlay(error: RdpSessionError) -> some View {
    if case .certificateMismatch(let details) = error {
      certificateMismatchOverlay(details: details)
    } else {
    VStack(spacing: 16) {
      Image(systemName: "xmark.circle.fill")
        .font(.largeTitle)
        .foregroundStyle(.red)
      Text(AppLocalization.string("Connection Failed"))
        .font(.title2.bold())
      Text(error.localizedDescription)
        .multilineTextAlignment(.center)
        .font(.subheadline)
        .foregroundStyle(.secondary)

      HStack(spacing: 12) {
        Button(AppLocalization.string("Close")) {
          dismiss()
        }
        if onReconnect != nil {
          Button(AppLocalization.string("Retry")) { onReconnect?() }
            .buttonStyle(WorkspacePrimaryButtonStyle())
        }
      }
    }
    .padding(28)
    .frame(maxWidth: 460)
    .background(.regularMaterial)
    .clipShape(RoundedRectangle(cornerRadius: 16))
    }
  }

  func certificateMismatchOverlay(details: String) -> some View {
    VStack(spacing: 16) {
      Image(systemName: "exclamationmark.shield.fill").font(.largeTitle).foregroundStyle(.red)
      Text(AppLocalization.string("Server Certificate Changed")).font(.title2.bold())
      Text(AppLocalization.string("The connection was blocked before sending credentials because the server certificate does not match the previously trusted fingerprint."))
        .multilineTextAlignment(.center).foregroundStyle(.secondary)
      ScrollView {
        Text(details).font(.caption.monospaced()).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
      }.frame(maxHeight: 150).padding(8).background(Color.secondary.opacity(0.1)).clipShape(RoundedRectangle(cornerRadius: 6))
      if let revokeCertError { Text(revokeCertError).font(.caption).foregroundStyle(.red) }
      HStack {
        Button(AppLocalization.string("Close")) { dismiss() }.keyboardShortcut(.cancelAction)
        if onRevokeTrustedCertificate != nil {
          Button(AppLocalization.string("Revoke Old Certificate…"), role: .destructive) { showingRevokeCertConfirmation = true }
            .disabled(isRevokingCert)
        }
        if onReconnect != nil {
          Button(AppLocalization.string("Retry")) { onReconnect?() }.buttonStyle(WorkspacePrimaryButtonStyle())
        }
      }
    }
    .padding(28).frame(maxWidth: 520).background(.regularMaterial).clipShape(RoundedRectangle(cornerRadius: 16))
    .confirmationDialog(AppLocalization.string("Revoke RDP certificate?"), isPresented: $showingRevokeCertConfirmation, titleVisibility: .visible) {
      Button(AppLocalization.string("Revoke & Reconnect"), role: .destructive) {
        guard let onRevokeTrustedCertificate else { return }
        isRevokingCert = true
        revokeCertError = nil
        Task { @MainActor in
          do {
            try await onRevokeTrustedCertificate()
            isRevokingCert = false
            onReconnect?()
          } catch {
            isRevokingCert = false
            revokeCertError = error.localizedDescription
          }
        }
      }
      Button(AppLocalization.string("Cancel"), role: .cancel) { }
    } message: {
      Text(AppLocalization.string("Only revoke if your server administrator has verified that the certificate legitimately changed. Revoking deletes the old pin so you can inspect and approve the new certificate on reconnect."))
    }
  }

  func reconnectingOverlay(_ retry: RdpSessionWindowRegistry.Retry) -> some View {
        VStack(spacing: 16) {
          ProgressView()
          Text(AppLocalization.format("Connection lost. Reconnecting… (attempt %1$@ of %2$@)", String(retry.attempt), String(RdpAutoReconnectPolicy.maximumAttempts)))
          if retry.secondsRemaining > 0 {
            Text(AppLocalization.format("Next attempt in %1$@ seconds", String(retry.secondsRemaining)))
              .font(.caption).foregroundStyle(.secondary)
          }
          HStack {
            Button(AppLocalization.string("Cancel")) { onCancelReconnect?() }
            Button(AppLocalization.string("Reconnect")) { onReconnect?() }
          }
        }
        .padding(32).background(.regularMaterial)
        .clipShape(RoundedRectangle(cornerRadius: 16))
  }


  @MainActor
  static func takeMCPControl(
    session: NativeRdpSession?, sessionID: UUID, agentModel: MCPAgentViewModel,
    schedule: (@escaping @Sendable () async -> Void) -> Void = { work in Task { await work() } }
  ) {
    let result = session?.preemptMCPInputAndReleaseHeldWithStatus()
    if let session, let fence = result?.preemptedFence {
      let transportID = session.transportID
      schedule { await agentModel.takeControl(sessionID: sessionID, transportID: transportID, matchingFence: fence) }
    } else if session == nil, let lease = agentModel.activeRDPLease(for: sessionID) {
      schedule { await agentModel.takeControl(sessionID: sessionID, matchingLeaseID: lease.id) }
    }
  }

  func takeMCPControl(sessionID: UUID) {
    Self.takeMCPControl(session: model.session, sessionID: sessionID, agentModel: AppLifecycle.shared.mcpAgentViewModel)
  }

  @ViewBuilder
  var mcpRDPControlBanner: some View {
    if let id = mcpRegistration?.id, isConnected,
      AppLifecycle.shared.mcpAgentViewModel.activeRDPLease(for: id) != nil {
      HStack(spacing: 12) {
        Label(AppLocalization.string("AI is controlling RDP"), systemImage: "sparkles")
          .font(.headline)
        Button(AppLocalization.string("Take Control")) { takeMCPControl(sessionID: id) }
          .buttonStyle(.borderedProminent)
          .accessibilityLabel(AppLocalization.string("Take control from AI agent"))
      }
      .padding(10)
      .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 8))
      .padding()
    }
  }

  @ViewBuilder
  var mcpStatusBadge: some View {
      if let id = mcpRegistration?.id, isConnected {
        MCPSessionStatusBadge(model: AppLifecycle.shared.mcpAgentViewModel, sessionID: id) {
          takeMCPControl(sessionID: id)
        }
          .padding()
      }
  }

}

struct RdpAIRegionSelectionOverlay: View {
  let frame: RdpFrameSize
  let onSelect: (CGRect) -> Void
  let onCancel: () -> Void

  @GestureState private var drag: DragGesture.Value?
  @FocusState private var focused: Bool
  @State private var keyboardRegion: CGRect?

  var body: some View {
    GeometryReader { geometry in
      if let viewport = RdpDisplayGeometry.aspectFit(remoteWidth: frame.width, remoteHeight: frame.height,
        viewWidth: geometry.size.width, viewHeight: geometry.size.height) {
        let desktop = CGRect(x: viewport.x, y: viewport.y, width: viewport.width, height: viewport.height)
        ZStack(alignment: .top) {
          ZStack(alignment: .topLeading) {
            Color.black.opacity(0.35)
            if let rect = drag.map({ selection($0, in: desktop) })
              ?? keyboardRegion.map({ denormalize($0, in: desktop) }) {
              Rectangle()
                .fill(Color.accentColor.opacity(0.24))
                .overlay(Rectangle().strokeBorder(Color.accentColor, lineWidth: 2))
                .frame(width: rect.width, height: rect.height)
                .offset(x: rect.minX, y: rect.minY)
              let width = Int((rect.width / desktop.width * Double(frame.width)).rounded())
              let height = Int((rect.height / desktop.height * Double(frame.height)).rounded())
              Text(AppLocalization.format("%@×%@ px", String(width), String(height)))
                .font(.caption.monospacedDigit())
                .padding(5).background(.regularMaterial, in: Capsule())
                .offset(x: min(rect.minX, max(0, geometry.size.width - 110)), y: min(rect.maxY + 5, geometry.size.height - 30))
            }
          }
          .accessibilityHidden(true)
          .contentShape(Rectangle())
          .gesture(DragGesture(minimumDistance: 3)
            .updating($drag) { value, state, _ in state = value }
            .onEnded { value in
              let rect = selection(value, in: desktop)
              guard rect.width >= 16, rect.height >= 16, desktop.contains(value.startLocation) else { return }
              let x = max(0, (rect.minX - desktop.minX) / desktop.width)
              let y = max(0, (rect.minY - desktop.minY) / desktop.height)
              onSelect(CGRect(x: x, y: y, width: min(1 - x, rect.width / desktop.width),
                              height: min(1 - y, rect.height / desktop.height)))
            })
          VStack(spacing: 6) {
            Text(AppLocalization.string("Drag to select screen region for AI · Esc to cancel"))
              .font(.caption).fixedSize(horizontal: false, vertical: true)
            Text(AppLocalization.string("Use arrow keys to move the region and Shift with arrow keys to resize."))
              .font(.caption2).foregroundStyle(.secondary).multilineTextAlignment(.center)
            HStack(spacing: 8) {
              Button(AppLocalization.string("Use Region")) {
                if let keyboardRegion { onSelect(keyboardRegion) }
              }
              .disabled(keyboardRegion == nil)
              Button(AppLocalization.string("Cancel"), action: onCancel)
                .keyboardShortcut(.cancelAction)
            }
          }.padding(10).background(.regularMaterial, in: RoundedRectangle(cornerRadius: 12)).padding(12)
        }
      }
    }
    .focusable(interactions: .edit).focused($focused)
    .accessibilityHint(AppLocalization.string("Use arrow keys to move the region and Shift with arrow keys to resize."))
    .onAppear { focused = true }
    .onKeyPress(keys: [.upArrow, .downArrow, .leftArrow, .rightArrow], phases: [.down, .repeat]) { key in
      let delta = 0.025
      let dx = key.key == .leftArrow ? -delta : key.key == .rightArrow ? delta : 0
      let dy = key.key == .upArrow ? -delta : key.key == .downArrow ? delta : 0
      var region = keyboardRegion ?? CGRect(x: 0.25, y: 0.25, width: 0.5, height: 0.5)
      if key.modifiers.contains(.shift) {
        region.size.width = min(1 - region.minX, max(0.05, region.width + dx))
        region.size.height = min(1 - region.minY, max(0.05, region.height + dy))
      } else {
        region.origin.x = min(1 - region.width, max(0, region.minX + dx))
        region.origin.y = min(1 - region.height, max(0, region.minY + dy))
      }
      keyboardRegion = region
      return .handled
    }
    .onKeyPress(.return) {
      guard let keyboardRegion else { return .ignored }
      onSelect(keyboardRegion)
      return .handled
    }
    .onExitCommand(perform: onCancel)
    .onChange(of: frame) { _, _ in onCancel() }
  }

  private func denormalize(_ selection: CGRect, in desktop: CGRect) -> CGRect {
    CGRect(x: desktop.minX + selection.minX * desktop.width, y: desktop.minY + selection.minY * desktop.height,
           width: selection.width * desktop.width, height: selection.height * desktop.height)
  }

  private func selection(_ value: DragGesture.Value, in desktop: CGRect) -> CGRect {
    let start = value.startLocation
    let end = value.location
    let minX = min(max(min(start.x, end.x), desktop.minX), desktop.maxX)
    let minY = min(max(min(start.y, end.y), desktop.minY), desktop.maxY)
    let maxX = min(max(max(start.x, end.x), desktop.minX), desktop.maxX)
    let maxY = min(max(max(start.y, end.y), desktop.minY), desktop.maxY)
    return CGRect(x: minX, y: minY, width: maxX - minX, height: maxY - minY)
  }
}
