import AppCore
import AppKit
import SwiftUI

struct MCPAgentSettingsView: View {
  let model: MCPAgentViewModel
  @State private var shareReview: MCPSessionShareReview?
  @State private var shareFailed = false

  var body: some View {
    Form {
      Section {
        Toggle(AppLocalization.string("Enable AI Agents"), isOn: Binding(
          get: { model.isEnabled },
          set: { enabled in Task { await model.setEnabled(enabled) } }
        ))
        .disabled(model.isChangingService)
        Toggle(AppLocalization.string("Allow SSH command proposals"), isOn: Binding(
          get: { model.allowsSSHProposals },
          set: { allowed in Task { await model.setSSHProposalsEnabled(allowed) } }
        ))
        .disabled(!model.isEnabled || model.isChangingService || model.isStopped)
        Toggle(AppLocalization.string("Allow RDP screenshots"), isOn: Binding(
          get: { model.allowsRDPSnapshots },
          set: { allowed in Task { await model.setRDPSnapshotsEnabled(allowed) } }
        ))
        .disabled(!model.isEnabled || model.isChangingService || model.isStopped)
        LabeledContent(AppLocalization.string("Local socket")) {
          Text(model.socketPath).font(.caption.monospaced()).textSelection(.enabled)
        }
        HStack {
          if !model.isEnabled {
            Text(AppLocalization.string("AI Agents are disabled."))
          } else if model.isStopped {
            Text(AppLocalization.string("AI Agents have been stopped."))
          } else if model.isListening {
            Text(AppLocalization.string("Listening for local connections"))
          } else if let error = model.listenError {
            Text(error).foregroundStyle(.red)
          } else {
            ProgressView().controlSize(.small)
              .accessibilityLabel(AppLocalization.string("Starting AI Agents"))
          }
          Spacer()
          if model.isStopped {
            Button(AppLocalization.string("Resume AI Agents")) { Task { await model.resumeAgents() } }
              .disabled(!model.isEnabled || model.isChangingService)
          } else {
            Button(AppLocalization.string("Stop")) { Task { await model.stopAllAgents() } }
              .disabled(!model.isEnabled || model.isChangingService)
              .accessibilityLabel(AppLocalization.string("Stop all AI agents"))
          }
        }
        LabeledContent(AppLocalization.string("Active connections"), value: String(model.connectedClients.count))
      }

      Section(AppLocalization.string("Connected agents")) {
        if model.connectedClients.isEmpty {
          Text(AppLocalization.string("No connected agents")).foregroundStyle(.secondary)
        }
        ForEach(model.connectedClients) { peer in
          DisclosureGroup {
            if !peer.isApproved {
              Text(AppLocalization.string("Connection not approved")).foregroundStyle(.secondary)
            } else if !model.sessions.contains(where: { $0.state == .connected }) {
              Text(AppLocalization.string("No live sessions")).foregroundStyle(.secondary)
            }
            if peer.isApproved {
              ForEach(model.sessions.filter { $0.state == .connected }) { session in
                LabeledContent(MCPSessionShareReview.label(for: session)) {
                  if let grant = model.activeGrants.first(where: { $0.peerID == peer.id && $0.sessionID == session.id && $0.epoch == session.epoch }) {
                    if grant.capabilities.contains(.sshPropose) {
                      Text(AppLocalization.string("SSH command proposals")).foregroundStyle(.secondary)
                    }
                    if grant.capabilities.contains(.rdpSnapshot) {
                      Text(AppLocalization.string("RDP screenshots")).foregroundStyle(.secondary)
                    }
                    Button(AppLocalization.string("Stop")) { Task { await model.revokeGrant(grantID: grant.id) } }
                      .accessibilityLabel(AppLocalization.string("Stop sharing this session"))
                  } else {
                    Button(AppLocalization.string("Share")) {
                      shareReview = MCPSessionShareReview(peer: peer, session: session)
                    }
                    .disabled(model.isStopped)
                  }
                }
              }
            }
          } label: {
            HStack {
              Text(MCPAgentViewModel.displayProgramPath(peer.executablePath)).lineLimit(2)
              Spacer()
              Button(AppLocalization.string("Disconnect")) { Task { await model.disconnectPeer(peerID: peer.id) } }
            }
          }
        }
      }

      Section(AppLocalization.string("AI client apps")) {
        if model.isCheckingClients {
          ProgressView(AppLocalization.string("Checking AI client apps"))
        }
        if let error = model.configError {
          Text(error).foregroundStyle(.red).textSelection(.enabled)
        }
        ForEach(model.detectedClients) { entry in
          LabeledContent {
            Button(AppLocalization.string("Copy")) {
              NSPasteboard.general.clearContents()
              NSPasteboard.general.setString(model.configSnippet(for: entry.client), forType: .string)
            }
            switch entry.status {
            case .detected: editButton("Add", client: entry.client)
            case .outdated:
              editButton("Repair", client: entry.client)
              editButton("Remove", client: entry.client, remove: true)
            case .installed: editButton("Remove", client: entry.client, remove: true)
            case .manual, .notDetected, .unreadable: EmptyView()
            }
          } label: {
            Text(entry.client.name)
            Text(statusLabel(entry.status)).foregroundStyle(.secondary)
          }
        }
      }

      Section(AppLocalization.string("Recent Activity")) {
        if model.recentActivity.isEmpty {
          Text(AppLocalization.string("No recent activity")).foregroundStyle(.secondary)
        } else {
          Button(AppLocalization.string("Clear")) { Task { await model.clearActivity() } }
          ForEach(model.recentActivity.reversed()) { entry in
            LabeledContent(activityLabel(entry.outcome)) {
              Text(entry.peerIDShort).font(.caption.monospaced())
              Text(entry.timestamp, style: .time).foregroundStyle(.secondary)
            }
          }
        }
      }
    }
    .formStyle(.grouped)
    .task { await model.refreshClients() }
    .alert(AppLocalization.string("Share session with AI agent"), isPresented: Binding(
      get: { shareReview != nil }, set: { if !$0 { shareReview = nil } }
    ), presenting: shareReview) { review in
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
    } message: { review in
      let details = AppLocalization.format(
        "Share %1$@ with %2$@ for up to 15 minutes.",
        MCPSessionShareReview.label(for: review.session), MCPAgentViewModel.displayProgramPath(review.peer.executablePath)
      )
      if review.isProduction {
        let warning = review.session.protocolKind == .rdp
          ? AppLocalization.string("This is a production session. Screenshots may reveal sensitive information.")
          : AppLocalization.string("This is a production session. Review every proposed command carefully before sending.")
        Text(details + "\n\n" + warning)
      } else {
        Text(details)
      }
    }
    .alert(AppLocalization.string("Could not share the session"), isPresented: $shareFailed) {
      Button(AppLocalization.string("OK"), role: .cancel) {}
    } message: {
      Text(AppLocalization.string("Check that the session and agent are still connected, then review sharing again."))
    }
    .sheet(item: Binding(get: { model.configReview }, set: { if $0 == nil { model.cancelConfigEdit() } })) { review in
      VStack(alignment: .leading, spacing: 12) {
        Text(AppLocalization.string(review.remove ? "Remove AI agent configuration?" : "Update AI agent configuration?"))
          .font(.headline)
        Text(review.path).font(.callout.monospaced()).textSelection(.enabled)
        Text(AppLocalization.string("If the file exists, a .mrw-backup copy is made with 0600 permissions. Changes made after this review and symbolic links cause the edit to be refused."))
          .foregroundStyle(.secondary)
        HStack {
          Spacer()
          Button(AppLocalization.string("Cancel")) { model.cancelConfigEdit() }
            .keyboardShortcut(.cancelAction)
          Button(AppLocalization.string(review.remove ? "Remove" : "Confirm"), role: review.remove ? .destructive : nil) {
            Task { await model.confirmConfigEdit(review) }
          }
        }
      }
      .padding(24)
      .frame(width: 460)
    }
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

  private func editButton(_ title: String, client: MCPAgentClient, remove: Bool = false) -> some View {
    Button(AppLocalization.string(title)) { Task { await model.prepareConfigEdit(client, remove: remove) } }
      .disabled(model.isEditingConfig)
      .accessibilityLabel(AppLocalization.format("%1$@ configuration for %2$@", AppLocalization.string(title), client.name))
  }

  private func statusLabel(_ status: MCPClientConfigEditor.Status) -> String {
    switch status {
    case .notDetected: AppLocalization.string("Client not detected")
    case .detected: AppLocalization.string("Ready to configure")
    case .installed: AppLocalization.string("Configured")
    case .outdated: AppLocalization.string("Configuration needs repair")
    case .manual: AppLocalization.string("Manual setup")
    case .unreadable: AppLocalization.string("Configuration unavailable")
    }
  }

  private func activityLabel(_ outcome: MCPActivityOutcome) -> String {
    switch outcome {
    case .allowed: AppLocalization.string("Allowed")
    case .denied: AppLocalization.string("Denied")
    case .error: AppLocalization.string("Error")
    }
  }
}
