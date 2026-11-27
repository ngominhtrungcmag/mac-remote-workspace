import AppCore
import SwiftUI

struct MCPSessionStatusBadge: View {
  let model: MCPAgentViewModel
  let sessionID: UUID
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
        if isShared {
          Label(AppLocalization.string("AI Agent Active"), systemImage: "person.2.fill")
            .foregroundStyle(.purple)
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
    content.alert(AppLocalization.string("Share session metadata?"), isPresented: Binding(
      get: { review != nil }, set: { if !$0 { review = nil } }
    ), presenting: review) { selection in
      Button(AppLocalization.string("Cancel"), role: .cancel) {}
      Button(AppLocalization.string("Share")) {
        Task {
          do {
            try await model.grantSessionAccess(
              peerID: selection.peer.id, sessionID: selection.session.id, expectedEpoch: selection.session.epoch,
              capabilities: [.sessionMetadata], allowProductionOverride: selection.isProduction
            )
          } catch {
            shareFailed = true
          }
        }
      }
    } message: { selection in
      let details = AppLocalization.format(
        "Share %1$@ with %2$@ for up to 15 minutes.",
        MCPSessionShareReview.label(for: selection.session), MCPAgentViewModel.displayProgramPath(selection.peer.executablePath)
      )
      Text(selection.isProduction
        ? details + "\n\n" + AppLocalization.string("This is a production session. Share its metadata only with an agent you trust.")
        : details)
    }
    .alert(AppLocalization.string("Could not share the session"), isPresented: $shareFailed) {
      Button(AppLocalization.string("OK"), role: .cancel) {}
    } message: {
      Text(AppLocalization.string("Check that the session and agent are still connected, then review sharing again."))
    }
  }
}
