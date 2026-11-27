import AppCore
import SwiftUI

struct AIProviderSettingsView: View {
  @State private var model = AIAssistantViewModel()
  @State private var editor: AIProviderAddSheet.Configuration?
  @State private var removal: AIProviderProfile?
  @State private var statuses: [AIProviderKind: AICLIAgentStatus] = [:]
  @State private var probing = true
  @State private var probeRequest = 0
  @State private var loaded = false
  @State private var actionError: String?

  var body: some View {
    Form {
      Section {
        if !loaded {
          ProgressView(AppLocalization.string("Loading providers…"))
        } else if model.savedProfiles.isEmpty, model.errorMessage == nil {
          ContentUnavailableView(
            AppLocalization.string("No providers configured"),
            systemImage: "sparkles",
            description: Text(AppLocalization.string("Choose Add Provider to get started. Apple Foundation Models requires no provider setup on a compatible Mac with macOS 26 or later."))
          )
        } else {
          ForEach(model.savedProfiles) { profile in
            providerRow(profile)
          }
        }
        if let error = actionError ?? model.errorMessage {
          Label(error, systemImage: "exclamationmark.circle")
            .foregroundStyle(.red)
        }
      } header: {
        HStack {
          Text(AppLocalization.string("Providers"))
          Spacer()
          addMenu
        }
      }

      Section {
        ForEach(AIProviderCatalog.choices(in: .aiAgents)) { choice in
          LabeledContent {
            AIProviderStatusView(status: statuses[choice.kind], probing: probing)
          } label: {
            Label(AppLocalization.string(choice.name), systemImage: choice.kind.settingsIcon)
          }
        }
      } header: {
        HStack {
          Text(AppLocalization.string("AI Agents"))
          Spacer()
          Button(AppLocalization.string("Refresh"), systemImage: "arrow.clockwise") {
            probing = true
            probeRequest += 1
          }
          .disabled(probing)
        }
      } footer: {
        Text(AppLocalization.string("AI drafts stay in memory and are never executed automatically."))
      }
    }
    .formStyle(.grouped)
    .task {
      model.loadSettings()
      loaded = true
    }
    .task(id: probeRequest) {
      statuses = await model.probeCLIAgents()
      probing = false
    }
    .sheet(item: $editor) { configuration in
      AIProviderAddSheet(configuration: configuration, model: model,
        status: statuses[configuration.choice.kind], probing: probing)
    }
    .alert(AppLocalization.string("Remove Provider?"), isPresented: Binding(
      get: { removal != nil }, set: { if !$0 { removal = nil } }
    ), presenting: removal) { profile in
      Button(AppLocalization.string("Remove"), role: .destructive) {
        do {
          try model.deleteProfile(id: profile.id)
          actionError = nil
        } catch {
          actionError = AppLocalization.string("Could not remove the provider.")
        }
      }
      Button(AppLocalization.string("Cancel"), role: .cancel) {}
    } message: { profile in
      Text(AppLocalization.format("Remove %@ from the configured providers?", profile.name))
    }
  }

  private var addMenu: some View {
    Menu {
      ForEach(AIProviderCatalog.Group.allCases, id: \.self) { group in
        if group == .custom {
          Divider()
          addChoices(in: group)
        } else {
          Section(group.settingsTitle) { addChoices(in: group) }
        }
      }
    } label: {
      Label(AppLocalization.string("Add Provider"), systemImage: "plus")
    }
    .buttonStyle(.bordered)
    .disabled(!loaded)
  }

  private func addChoices(in group: AIProviderCatalog.Group) -> some View {
    ForEach(AIProviderCatalog.choices(in: group)) { choice in
      Button {
        actionError = nil
        editor = .init(choice: choice)
      } label: {
        Label(AppLocalization.string(choice.name), systemImage: choice.kind.settingsIcon)
      }
    }
  }

  private func providerRow(_ profile: AIProviderProfile) -> some View {
    let active = profile.id == model.selectedProfileID
    return ViewThatFits(in: .horizontal) {
      HStack(spacing: 12) {
        providerDetails(profile, active: active)
        Spacer(minLength: 8)
        actions(profile, active: active)
      }
      VStack(alignment: .leading, spacing: 8) {
        providerDetails(profile, active: active)
        actions(profile, active: active)
      }
    }
    .padding(.vertical, 4)
  }

  private func providerDetails(_ profile: AIProviderProfile, active: Bool) -> some View {
    HStack(alignment: .top, spacing: 10) {
      Image(systemName: profile.kind.settingsIcon)
        .font(.title3)
        .foregroundStyle(.secondary)
        .frame(width: 22)
        .accessibilityHidden(true)
      VStack(alignment: .leading, spacing: 5) {
        HStack {
          Text(profile.name).fontWeight(.medium)
          if active { AIProviderBadge(title: AppLocalization.string("Active")) }
        }
        Text(subtitle(profile)).font(.caption).foregroundStyle(.secondary)
        AIProviderCapabilitiesView(profile: profile)
      }
    }
  }

  private func subtitle(_ profile: AIProviderProfile) -> String {
    if profile.kind == .appleFoundationModels { return AppLocalization.string("Runs on this Mac") }
    if profile.kind.isCLIAgent {
      let status = statuses[profile.kind]
      let label = profile.cliExecutablePath == nil
        ? AIProviderStatusView.title(for: status, probing: probing)
        : AppLocalization.string("Custom executable")
      return [profile.modelName, label].compactMap { $0 }.joined(separator: " · ")
    }
    return [profile.endpointURL?.host, profile.modelName].compactMap { $0 }.joined(separator: " · ")
  }

  private func actions(_ profile: AIProviderProfile, active: Bool) -> some View {
    HStack {
      if !active {
        Button(AppLocalization.string("Set Active")) {
          actionError = nil
          model.selectActiveProfile(id: profile.id)
        }
        .disabled(!profile.isEnabled)
      }
      Menu {
        Button(AppLocalization.string("Edit")) { edit(profile) }
        Button(AppLocalization.string("Test Connection")) { edit(profile, testOnOpen: true) }
        Divider()
        Button(AppLocalization.string("Remove"), role: .destructive) { removal = profile }
      } label: {
        Image(systemName: "ellipsis.circle")
          .accessibilityLabel(AppLocalization.format("Actions for %@", profile.name))
      }
      .fixedSize()
    }
    .buttonStyle(.bordered)
    .fixedSize()
  }

  private func edit(_ profile: AIProviderProfile, testOnOpen: Bool = false) {
    let choices = AIProviderCatalog.Group.allCases.flatMap { AIProviderCatalog.choices(in: $0) }
    guard let choice = choices.first(where: { $0.kind == profile.kind &&
      ($0.kind != .localOpenAICompatible || $0.endpointURL?.port == profile.endpointURL?.port) })
      ?? choices.first(where: { $0.kind == profile.kind && $0.endpointURL == nil }) else { return }
    actionError = nil
    editor = .init(choice: choice, profile: profile, testOnOpen: testOnOpen)
  }
}

extension AIProviderKind {
  var settingsIcon: String {
    switch self {
    case .appleFoundationModels: "apple.logo"
    case .localOpenAICompatible: "desktopcomputer"
    case .claudeAgent, .codexCLI: "terminal"
    default: "key"
    }
  }
}

private extension AIProviderCatalog.Group {
  var settingsTitle: String {
    switch self {
    case .aiAgents: AppLocalization.string("AI Agents")
    case .apiKey: AppLocalization.string("API Key")
    case .onThisMac: AppLocalization.string("On This Mac")
    case .custom: AppLocalization.string("Custom Local Server")
    }
  }
}
