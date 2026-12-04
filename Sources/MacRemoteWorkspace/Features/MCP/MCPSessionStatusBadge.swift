import AppCore
import SwiftUI

struct MCPSessionStatusBadge: View {
  let model: MCPAgentViewModel
  let sessionID: UUID
  var onTakeControl: (() -> Void)? = nil
  @State private var review: MCPSessionShareReview?
  @State private var choosingPeer = false

  var body: some View {
    if model.isEnabled, let session = model.sessions.first(where: { $0.id == sessionID }) {
      let isShared = model.activeGrants.contains { $0.sessionID == sessionID && $0.epoch == session.epoch }
      let approved = model.connectedClients.filter(\.isApproved)
      HStack(spacing: 8) {
        Toggle(AppLocalization.string("Share session with AI agent"), isOn: Binding(
          get: { isShared },
          set: { enabled in
            if enabled {
              choosingPeer = true
            } else {
              Task { await model.stopSharing(sessionID: sessionID) }
            }
          }
        ))
        .toggleStyle(.switch)
        .controlSize(.mini)
        .disabled(!isShared && (session.state != .connected || model.isStopped || approved.isEmpty))
        .help(AppLocalization.format("Session ID: %1$@", String(sessionID.uuidString.prefix(8))))
        .popover(isPresented: $choosingPeer) {
          VStack(alignment: .leading, spacing: 8) {
            Text(AppLocalization.string("Choose an approved AI agent")).font(.headline)
            ForEach(approved) { peer in
              Button(MCPAgentViewModel.displayProgramPath(peer.executablePath)) {
                choosingPeer = false
                review = MCPSessionShareReview(peer: peer, session: session)
              }
            }
          }
          .padding()
        }

        if session.state == .connecting, session.protocolKind == .ssh {
          Text(AppLocalization.string("AI agent sharing is unavailable for this SSH connection."))
            .foregroundStyle(.secondary)
        }
        let isControlling = model.activeRDPLease(for: sessionID) != nil
        if isShared || isControlling {
          let isActing = model.isActing(sessionID: sessionID)
          if isControlling {
            Label(AppLocalization.string("AI is controlling RDP"), systemImage: "sparkles")
            if let onTakeControl {
              Button(AppLocalization.string("Take Control"), action: onTakeControl)
                .accessibilityLabel(AppLocalization.string("Take control from AI agent"))
            }
          } else {
            Label(
              AppLocalization.string(isActing ? "AI is acting" : "AI Agent Active"),
              systemImage: isActing ? "sparkles" : "person.2.fill"
            )
            .foregroundStyle(.purple)
          }
          Button(AppLocalization.string("Stop")) {
            Task { await model.stopSharing(sessionID: sessionID) }
          }
          .accessibilityLabel(AppLocalization.string("Stop sharing this session"))
        }
      }
      .font(.caption)
      .padding(6)
      .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 8))
      .modifier(MCPShareConfirmation(model: model, review: $review))
    }
  }
}

struct MCPSessionShareReview: Identifiable {
  let peer: MCPConnectedPeerSummary
  let session: MCPLiveSessionRecord
  var id: UUID { session.epoch }

  var isProduction: Bool {
    AIEnvironmentPolicy(environmentBadge: session.environmentTag).isProduction
      || session.environmentTag?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == "prod"
  }

  static func label(for session: MCPLiveSessionRecord) -> String {
    AppLocalization.format("%1$@ session (%2$@)", session.protocolKind.rawValue.uppercased(), String(session.id.uuidString.prefix(8)))
  }
}

struct MCPShareConfirmation: ViewModifier {
  let model: MCPAgentViewModel
  @Binding var review: MCPSessionShareReview?
  @State private var shareFailed = false

  func body(content: Content) -> some View {
    content
      .alert(AppLocalization.string("Share session with AI agent"), isPresented: Binding(
        get: { review != nil }, set: { if !$0 { review = nil } }
      ), presenting: review) { review in
        Button(AppLocalization.string("Cancel"), role: .cancel) {}
        Button(AppLocalization.string("Share metadata only")) { share(review, capabilities: [.sessionMetadata]) }
        if review.session.protocolKind == .ssh && !review.session.isViewOnly && model.allowsSSHProposals {
          Button(AppLocalization.string("Share and allow SSH proposals")) {
            share(review, capabilities: [.sessionMetadata, .sshPropose])
          }
        }
        if review.session.protocolKind == .rdp && model.allowsRDPSnapshots {
          Button(AppLocalization.string("Share and allow RDP screenshots")) {
            share(review, capabilities: [.sessionMetadata, .rdpSnapshot])
          }
        }
        if canShareRDPControl(review) {
          Button(AppLocalization.string("Share and allow RDP control")) {
            share(review, capabilities: [.sessionMetadata, .rdpSnapshot, .rdpInput])
          }
        }
      } message: { review in
        let details = AppLocalization.format(
          "Share %1$@ with %2$@ for up to 15 minutes.",
          MCPSessionShareReview.label(for: review.session), MCPAgentViewModel.displayProgramPath(review.peer.executablePath)
        )
        let sshConfirmation = review.session.protocolKind == .ssh && !review.session.isViewOnly && model.allowsSSHProposals
          ? AppLocalization.string("You must confirm each SSH command and its target before it is sent.") : nil
        let rdpConfirmation = canShareRDPControl(review)
          ? AppLocalization.string("This approval allows one RDP control lease of up to 30 seconds. Clicking or typing can cause irreversible changes on the remote computer. Move the mouse or press any key to take control immediately.") : nil
        let productionWarning = review.session.protocolKind == .rdp
          ? AppLocalization.string("This is a production session. Screenshots may reveal sensitive information.")
          : AppLocalization.string("This is a production session. Review every proposed command carefully before sending.")
        Text([details, sshConfirmation, rdpConfirmation, review.isProduction ? productionWarning : nil]
          .compactMap { $0 }.joined(separator: "\n\n"))
      }
      .alert(AppLocalization.string("Could not share the session"), isPresented: $shareFailed) {
        Button(AppLocalization.string("OK"), role: .cancel) {}
      } message: {
        Text(AppLocalization.string("Check that the session and agent are still connected, then review sharing again."))
      }
  }

  private func canShareRDPControl(_ review: MCPSessionShareReview) -> Bool {
    review.session.protocolKind == .rdp && !review.session.isViewOnly &&
      model.sessions.contains {
        $0.id == review.session.id && $0.epoch == review.session.epoch && $0.state == .connected && !$0.isViewOnly
      } && model.allowsRDPSnapshots && model.allowsRDPInput
  }

  private func share(_ review: MCPSessionShareReview, capabilities: Set<MCPCapability>) {
    Task {
      do {
        try await model.grantSessionAccess(
          peerID: review.peer.id, sessionID: review.session.id, expectedEpoch: review.session.epoch,
          capabilities: capabilities,
          allowProductionOverride: review.isProduction
        )
      } catch {
        shareFailed = true
      }
    }
  }
}
