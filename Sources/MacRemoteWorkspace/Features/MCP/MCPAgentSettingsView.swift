import AppCore
import AppKit
import SwiftUI

struct MCPAgentSettingsView: View {
  let model: MCPAgentViewModel
  @State private var shareReview: MCPSessionShareReview?

  var body: some View {
    ScrollViewReader { proxy in
      settingsForm(scrollToClientApps: { proxy.scrollTo("client-apps", anchor: .top) })
    }
  }

  private func settingsForm(scrollToClientApps: @escaping () -> Void) -> some View {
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
        Toggle(AppLocalization.string("Allow supervised RDP input"), isOn: Binding(
          get: { model.allowsRDPInput },
          set: { allowed in Task { await model.setRDPInputEnabled(allowed) } }
        ))
        .disabled(!model.isEnabled || !model.allowsRDPSnapshots || model.isChangingService || model.isStopped)
        Text(AppLocalization.string("Approved agents can click and type for up to 30 seconds after you approve control for a session. Local mouse or keyboard input takes control immediately."))
          .font(.caption)
          .foregroundStyle(.secondary)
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
          VStack(alignment: .leading, spacing: 4) {
            Text(AppLocalization.string("No connected agents"))
            if model.isEnabled && !model.isStopped && model.isListening && model.helperExists {
              Text(AppLocalization.string("Set up your client under AI client apps, then open or restart it. Approve its connection when prompted."))
                .font(.caption)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
              Button(AppLocalization.string("AI client apps"), action: scrollToClientApps)
            }
          }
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
                    if grant.capabilities.contains(.rdpInput) {
                      let needsConfirmation = grant.remainingLeaseAllowance == 0 &&
                        model.activeRDPLease(for: session.id)?.peerID != peer.id
                      Text(AppLocalization.string(needsConfirmation ? "RDP control (re-confirm needed)" : "RDP control"))
                        .foregroundStyle(.secondary)
                      if needsConfirmation && !session.isViewOnly && model.allowsRDPInput {
                        Button(AppLocalization.string("Re-confirm control")) {
                          shareReview = MCPSessionShareReview(peer: peer, session: session)
                        }
                      }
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

      Section {
        if !model.helperExists {
          Label(
            AppLocalization.string("The mrw-mcp helper is missing from this copy of Mac Remote Workspace."),
            systemImage: "exclamationmark.triangle"
          )
          .foregroundStyle(.orange)
        }
        if let notice = model.configNotice {
          Text(notice).foregroundStyle(.secondary)
        }
        if model.isCheckingClients {
          ProgressView(AppLocalization.string("Checking AI client apps"))
        }
        if let error = model.configError {
          Text(error).foregroundStyle(.red).textSelection(.enabled)
        }
        ForEach(model.detectedClients) { entry in
          LabeledContent {
            copyButton("Copy", model.configSnippet(for: entry.client))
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
      } header: {
        Text(AppLocalization.string("AI client apps")).id("client-apps")
      } footer: {
        HStack {
          Button(AppLocalization.string("Add to all detected apps")) {
            Task { await model.prepareBatchConfigEdit() }
          }
          .disabled(!model.helperExists || model.installableDetectedClients.isEmpty || model.isEditingConfig)
          Spacer()
          Menu(AppLocalization.string("Copy config")) {
            copyButton("JSON (mcpServers)", model.jsonConfigSnippet)
            copyButton("TOML (Codex)", model.tomlConfigSnippet)
            copyButton("Claude Code command", model.claudeCodeCommandSnippet)
            copyButton("Helper path", model.helperPathSnippet)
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
    .modifier(MCPShareConfirmation(model: model, review: $shareReview))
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
    .sheet(item: Binding(get: { model.batchConfigReview }, set: { if $0 == nil { model.cancelBatchConfigEdit() } })) { review in
      VStack(alignment: .leading, spacing: 12) {
        Text(AppLocalization.string("Add to all detected apps")).font(.headline)
        ScrollView {
          VStack(alignment: .leading, spacing: 12) {
            ForEach(review.items) { item in
              VStack(alignment: .leading, spacing: 4) {
                Text(item.client.name).font(.callout.bold())
                Text(item.path).font(.callout.monospaced()).textSelection(.enabled)
              }
            }
          }
          .frame(maxWidth: .infinity, alignment: .leading)
        }
        .frame(maxHeight: 240)
        Text(AppLocalization.string("Existing files get a .mrw-backup copy with 0600 permissions. Files changed after review, symbolic links, and JSONC files are refused."))
          .foregroundStyle(.secondary)
        if let error = model.configError {
          Text(error).foregroundStyle(.red).textSelection(.enabled)
        }
        HStack {
          Spacer()
          Button(AppLocalization.string("Cancel")) { model.cancelBatchConfigEdit() }
            .keyboardShortcut(.cancelAction)
          Button(AppLocalization.string("Confirm")) {
            Task { await model.confirmBatchConfigEdit(review) }
          }
        }
      }
      .padding(24)
      .frame(width: 500)
    }
  }

  private func copyButton(_ title: String, _ snippet: @autoclosure @escaping () -> String) -> some View {
    Button(AppLocalization.string(title)) {
      NSPasteboard.general.clearContents()
      if NSPasteboard.general.setString(snippet(), forType: .string) {
        model.showConfigNotice(AppLocalization.string("Configuration copied."))
      }
    }
  }

  private func editButton(_ title: String, client: MCPAgentClient, remove: Bool = false) -> some View {
    Button(AppLocalization.string(title)) { Task { await model.prepareConfigEdit(client, remove: remove) } }
      .disabled(model.isEditingConfig || (!remove && !model.helperExists))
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
