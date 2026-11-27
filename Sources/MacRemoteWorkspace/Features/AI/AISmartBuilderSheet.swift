import AppCore
import SwiftUI

enum AIReviewedPayloadError: LocalizedError {
  case unsupportedCLI

  var errorDescription: String? {
    let key = "CLI AI agents are supported in the SSH and RDP AI sidebar. Select an API-key, Local, or On-device provider instead."
    let translated = AppLocalization.string(key)
    let language = (AppLanguage.current.locale ?? Locale.current).language.languageCode?.identifier
    return translated == key && language == "vi"
      ? "Tác nhân AI dòng lệnh chỉ dùng được trong thanh bên AI của SSH và RDP. Hãy chọn nhà cung cấp dùng khóa API, máy chủ cục bộ hoặc mô hình trên thiết bị."
      : translated
  }
}

@MainActor
func generateReviewedAIPayload(_ payload: String, policy: AIEnvironmentPolicy) async throws -> String {
  let settings = AIAssistantViewModel()
  settings.loadSettings()
  guard settings.errorMessage == nil else { throw AIProviderError.storageFailure }
  return try await generateReviewedAIPayload(payload, policy: policy, profile: settings.profile, credentials: settings.credentials)
}

@MainActor
func generateReviewedAIPayload(_ payload: String, policy: AIEnvironmentPolicy, profile: AIProviderProfile?,
                               credentials: [CredentialRefRecord]) async throws -> String {
  let provider: any AIProviderService
  if let profile {
    guard !profile.kind.isCLIAgent else { throw AIReviewedPayloadError.unsupportedCLI }
    try policy.validate(providerKind: profile.kind)
    if profile.kind.isAPIKeyCloud {
      guard let credential = credentials.first(where: { $0.id == profile.credentialRefID }) else {
        throw AIProviderError.invalidProfile
      }
      provider = try BYOKCloudProvider(profile: profile, credential: credential, policy: policy, confirmedPayload: payload)
    } else if profile.kind == .localOpenAICompatible {
      guard let endpoint = profile.endpointURL, let model = profile.modelName else { throw AIProviderError.invalidProfile }
      provider = try LocalOpenAICompatibleProvider(endpoint: endpoint, model: model)
    } else {
      provider = AppleFoundationModelProvider()
    }
  } else {
    provider = AppleFoundationModelProvider()
  }
  return try await provider.generateDraft(prompt: payload)
}

@MainActor
final class AISmartBuilderViewModel: ObservableObject {
  enum Mode { case host, snippet }

  @Published var mode: Mode = .host { didSet { invalidate() } }
  @Published var prompt = "" { didSet { invalidate() } }
  @Published private(set) var preview: String?
  @Published var hostDraft: AISmartHostDraft?
  @Published var snippetDraft: AISmartSnippetDraft?
  @Published private(set) var isGenerating = false
  @Published var error: String?

  private let generate: (String, AIEnvironmentPolicy) async throws -> String
  private var revision = UUID()

  init(generate: @escaping (String, AIEnvironmentPolicy) async throws -> String = generateReviewedAIPayload) {
    self.generate = generate
  }

  private func invalidate() {
    revision = UUID()
    preview = nil
    hostDraft = nil
    snippetDraft = nil
    error = nil
  }

  func preparePreview() {
    do {
      preview = try mode == .host
        ? AISmartBuilderService.buildHostPrompt(naturalLanguage: prompt)
        : AISmartBuilderService.buildSnippetPrompt(naturalLanguage: prompt)
      error = nil
    } catch {
      self.error = AppLocalization.string("Could not prepare AI payload.")
    }
  }

  func generateDraft(host: HostRecord? = nil, allowCloud: Bool = false) async {
    guard let preview, !isGenerating else { return }
    let revision = revision
    isGenerating = true
    error = nil
    defer { isGenerating = false }
    do {
      let policy = AIEnvironmentPolicy(environment: host?.environment ?? .production, tags: host?.tags ?? [],
                                       allowCloudAIOnProduction: allowCloud)
      let response = try await generate(preview, policy)
      try Task.checkCancellation()
      guard revision == self.revision else { return }
      switch mode {
      case .host: hostDraft = try AISmartBuilderService.parseHostDraft(from: response)
      case .snippet: snippetDraft = try AISmartBuilderService.parseSnippetDraft(from: response)
      }
    } catch {
      guard revision == self.revision, !Task.isCancelled else { return }
      self.error = (error as? AIReviewedPayloadError)?.errorDescription
        ?? AppLocalization.string("Could not generate a valid AI draft. Check the provider and review cloud access.")
    }
  }
}

struct AISmartBuilderSheet: View {
  @Environment(\.appServices) private var services
  @Environment(\.dismiss) private var dismiss
  @ObservedObject var store: WorkspaceStore
  var host: HostRecord?
  var workspaceID: String?
  var groupID: String?

  @StateObject private var model = AISmartBuilderViewModel()
  @State private var workspace: String?
  @State private var group: String?
  @State private var scope: String?
  @State private var allowCloud = false
  @State private var generation: Task<Void, Never>?

  var body: some View {
    VStack(alignment: .leading) {
      Text(AppLocalization.string("Smart AI Builder")).font(.headline)
      Form {
        Picker(AppLocalization.string("Mode"), selection: $model.mode) {
          Text(AppLocalization.string("Host")).tag(AISmartBuilderViewModel.Mode.host)
          Text(AppLocalization.string("Command Snippet")).tag(AISmartBuilderViewModel.Mode.snippet)
        }.pickerStyle(.segmented)
        TextField(AppLocalization.string("Describe the draft"), text: $model.prompt, axis: .vertical)
        Button(AppLocalization.string("Preview Payload")) { model.preparePreview() }
        if let preview = model.preview {
          if AIRedactionFilter.preview(model.prompt) != model.prompt {
            Label(AppLocalization.string("Secrets redacted"), systemImage: "shield")
          }
          ScrollView { Text(preview).font(.body.monospaced()).textSelection(.enabled) }
            .frame(height: 130)
          if let warning = AIEnvironmentPolicy(environment: host?.environment ?? .production, tags: host?.tags ?? []).securityWarning {
            Text(AppLocalization.string(warning)).font(.caption).foregroundStyle(.secondary)
            Toggle(AppLocalization.string("Allow cloud AI for this request"), isOn: $allowCloud)
          }
          Button(AppLocalization.string("Generate Draft")) {
            let allowed = allowCloud
            allowCloud = false
            generation = Task { await model.generateDraft(host: host, allowCloud: allowed) }
          }
        }
        if let draft = Binding($model.hostDraft) { hostReview(draft) }
        if let draft = Binding($model.snippetDraft) { snippetReview(draft) }
      }
      .disabled(model.isGenerating)
      if model.isGenerating { ProgressView() }
      if let error = model.error { Text(error).foregroundStyle(.red) }
      Button(AppLocalization.string("Close")) { dismiss() }.keyboardShortcut(.cancelAction)
    }
    .padding()
    .frame(width: 560, height: 640)
    .onAppear {
      workspace = workspaceID ?? store.workspaces.first?.id
      group = groupID
      scope = host.map { "host:" + $0.id }
    }
    .onChange(of: model.preview) { _, _ in allowCloud = false }
    .onDisappear { generation?.cancel() }
  }

  private func hostReview(_ draft: Binding<AISmartHostDraft>) -> some View {
    Section(AppLocalization.string("Review Draft")) {
      TextField(AppLocalization.string("Name"), text: draft.name)
      TextField(AppLocalization.string("Address"), text: draft.address)
      Picker(AppLocalization.string("Environment"), selection: draft.environment) {
        ForEach(HostEnvironment.allCases) { Text(AppLocalization.string($0.title)).tag($0.rawValue) }
      }
      TextField(AppLocalization.string("Tags"), text: list(draft.tags))
      Toggle("SSH", isOn: enabled("ssh", in: draft.protocols))
      Toggle("RDP", isOn: enabled("rdp", in: draft.protocols))
      if draft.wrappedValue.protocols.contains("ssh") {
        TextField(AppLocalization.string("SSH Username"), text: text(draft.sshUsername))
        TextField(AppLocalization.string("SSH Port"), value: draft.sshPort, format: .number.grouping(.never))
        TextField(AppLocalization.string("ProxyJump (optional)"), text: text(draft.proxyJump))
      }
      if draft.wrappedValue.protocols.contains("rdp") {
        TextField(AppLocalization.string("RDP Username"), text: text(draft.rdpUsername))
        TextField(AppLocalization.string("RDP Port"), value: draft.rdpPort, format: .number.grouping(.never))
      }
      Picker(AppLocalization.string("Workspace"), selection: $workspace) {
        ForEach(store.workspaces) { Text($0.name).tag(Optional($0.id)) }
      }.onChange(of: workspace) { _, _ in
        if !store.groups.contains(where: { $0.id == group && $0.workspaceID == workspace }) { group = nil }
      }
      Picker(AppLocalization.string("Group"), selection: $group) {
        Text(AppLocalization.string("None")).tag(nil as String?)
        ForEach(store.groups.filter { $0.workspaceID == workspace }) { Text($0.name).tag(Optional($0.id)) }
      }
      Button(AppLocalization.string("Save Host")) { saveHost(draft.wrappedValue) }
    }
  }

  private func snippetReview(_ draft: Binding<AISmartSnippetDraft>) -> some View {
    Section(AppLocalization.string("Review Draft")) {
      TextField(AppLocalization.string("Title"), text: draft.title)
      TextField(AppLocalization.string("Command"), text: draft.command, axis: .vertical)
      let risk = AIDestructiveCommandClassifier.assess(draft.wrappedValue.command).level
      Text(riskLabel(risk))
        .foregroundStyle(risk == .destructive ? Color.red : Color.secondary)
      Picker(AppLocalization.string("Scope"), selection: $scope) {
        Text(AppLocalization.string("Select Scope")).tag(nil as String?)
        ForEach(store.hosts) { Text(AppLocalization.format("Host: %@", $0.displayName)).tag(Optional("host:" + $0.id)) }
        ForEach(store.groups) { Text(AppLocalization.format("Group: %@", $0.name)).tag(Optional("group:" + $0.id)) }
      }
      Button(AppLocalization.string("Save Snippet")) { saveSnippet(draft.wrappedValue) }
        .disabled(scope == nil)
    }
  }

  private func riskLabel(_ risk: AIDestructiveCommandClassifier.RiskLevel) -> String {
    switch risk {
    case .readOnly: AppLocalization.string("Read-only command")
    case .stateChanging: AppLocalization.string("State-changing command")
    case .destructive: AppLocalization.string("Destructive command")
    }
  }

  private func text(_ field: Binding<String?>) -> Binding<String> {
    Binding(get: { field.wrappedValue ?? "" }, set: { field.wrappedValue = $0.isEmpty ? nil : $0 })
  }

  private func list(_ field: Binding<[String]>) -> Binding<String> {
    Binding(get: { field.wrappedValue.joined(separator: ",") }, set: {
      field.wrappedValue = $0.components(separatedBy: ",")
    })
  }

  private func enabled(_ value: String, in field: Binding<[String]>) -> Binding<Bool> {
    Binding(get: { field.wrappedValue.contains(value) }, set: {
      if $0 { field.wrappedValue.append(value) } else { field.wrappedValue.removeAll { $0 == value } }
    })
  }

  private func saveHost(_ draft: AISmartHostDraft) {
    do {
      let repository = try services.openHostRepository()
      try Self.persistHost(draft, workspace: workspace, group: group, store: store, repository: repository) {
        model.hostDraft = nil
      }
      dismiss()
    } catch let error as HostDraftValidationError {
      model.error = error.localizedDescription
    } catch {
      model.error = AppLocalization.string("Could not save the complete host draft. Check the inventory and review the fields.")
    }
  }

  private enum HostDraftValidationError: LocalizedError {
    case rdpUsernameRequired

    var errorDescription: String? {
      AppLocalization.string("Enter an RDP username to save the RDP settings.")
    }
  }

  static func persistHost(
    _ draft: AISmartHostDraft, workspace: String?, group: String?, store: WorkspaceStore,
    repository: SQLiteHostRepository, onRollbackFailure: () -> Void
  ) throws {
    var fields: [String: Any] = [
      "name": draft.name, "address": draft.address, "environment": draft.environment,
      "tags": draft.tags.map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty },
      "protocols": draft.protocols, "sshPort": draft.sshPort, "rdpPort": draft.rdpPort
    ]
    fields["sshUsername"] = draft.sshUsername
    fields["rdpUsername"] = draft.rdpUsername
    fields["proxyJump"] = draft.proxyJump
    let validated = try AISmartBuilderService.parseHostDraft(from: String(decoding: JSONSerialization.data(withJSONObject: fields), as: UTF8.self))
    let rdpUsername = validated.rdpUsername?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
    if validated.protocols.contains("rdp"), validated.rdpPort != 3389, rdpUsername.isEmpty {
      throw HostDraftValidationError.rdpUsernameRequired
    }
    let req = HostDraft(displayName: validated.name, address: validated.address,
                        environment: HostEnvironment(rawValue: validated.environment) ?? .development,
                        workspaceID: workspace, groupID: group, tags: validated.tags, protocols: validated.protocols)
    let saved = try store.createHost(req)
    do {
      if validated.protocols.contains("ssh") {
        try repository.upsertSSHConnectionSettings(hostID: saved.id, settings: SSHConnectionSettings(
          username: validated.sshUsername ?? "", port: validated.sshPort,
          auth: validated.proxyJump == nil ? .password : .sshAgent, proxyJump: validated.proxyJump))
      }
      if validated.protocols.contains("rdp"), !rdpUsername.isEmpty {
        try repository.upsertRdpProfile(hostID: saved.id, port: validated.rdpPort,
                                        username: rdpUsername, credentialRefID: nil)
      }
    } catch {
      do { try store.deleteHost(id: saved.id) }
      catch { onRollbackFailure() }
      throw error
    }
  }

  private func saveSnippet(_ draft: AISmartSnippetDraft) {
    guard let scope else { return }
    do {
      let response = try JSONSerialization.data(withJSONObject: ["title": draft.title, "command": draft.command])
      let validated = try AISmartBuilderService.parseSnippetDraft(from: String(decoding: response, as: UTF8.self))
      let id = String(scope.dropFirst(scope.hasPrefix("host:") ? 5 : 6))
      let repository = try services.openHostRepository()
      _ = try repository.createCommandSnippet(CommandSnippetDraft(
        title: validated.title, commandText: validated.command, scope: scope.hasPrefix("host:") ? .host(id) : .group(id)))
      dismiss()
    } catch {
      model.error = AppLocalization.string("Could not save the snippet. Review its fields and scope.")
    }
  }
}
