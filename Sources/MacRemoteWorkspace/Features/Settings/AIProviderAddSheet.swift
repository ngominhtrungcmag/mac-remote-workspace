import AppCore
import AppKit
import SwiftUI
#if canImport(FoundationModels)
import FoundationModels
#endif

struct AIProviderAddSheet: View {
  struct Configuration: Identifiable {
    let choice: AIProviderCatalog.Choice
    var profile: AIProviderProfile?
    var testOnOpen = false
    let id = UUID()
  }

  @Environment(\.dismiss) private var dismiss
  let configuration: Configuration
  let model: AIAssistantViewModel
  let status: AICLIAgentStatus?
  let probing: Bool
  @State private var name: String
  @State private var endpoint: String
  @State private var modelName: String
  @State private var credentialID: String
  @State private var path: String
  @State private var customPathExpanded: Bool
  @State private var trustCustomExecutable = false
  @State private var fetchedModels: [String] = []
  @State private var busy = false
  @State private var result: AIConnectionTestState = .idle
  @State private var error: String?

  init(configuration: Configuration, model: AIAssistantViewModel, status: AICLIAgentStatus?, probing: Bool) {
    self.configuration = configuration
    self.model = model
    self.status = status
    self.probing = probing
    let saved = configuration.profile
    _name = State(initialValue: saved?.name ?? AppLocalization.string(configuration.choice.name))
    _endpoint = State(initialValue: (saved?.endpointURL ?? configuration.choice.endpointURL)?.absoluteString ?? "")
    _modelName = State(initialValue: saved?.modelName ?? "")
    _credentialID = State(initialValue: saved?.credentialRefID ?? "")
    _path = State(initialValue: saved?.cliExecutablePath ?? "")
    _customPathExpanded = State(initialValue: saved?.cliExecutablePath != nil)
  }

  private var choice: AIProviderCatalog.Choice { configuration.choice }
  private var kind: AIProviderKind { choice.kind }
  private var isLocal: Bool { kind == .localOpenAICompatible }
  private var endpointURL: URL? {
    guard isLocal, let url = URL(string: endpoint.trimmingCharacters(in: .whitespacesAndNewlines)),
          (try? LocalOpenAICompatibleProvider.validateEndpoint(url)) != nil else { return nil }
    return url
  }

  private var draft: AIProviderProfile {
    let selectedModel = modelName.trimmingCharacters(in: .whitespacesAndNewlines)
    return .init(id: configuration.profile?.id ?? configuration.id.uuidString.lowercased(),
      name: name.trimmingCharacters(in: .whitespacesAndNewlines), kind: kind, endpointURL: endpointURL,
      modelName: selectedModel.isEmpty ? nil : selectedModel,
      credentialRefID: kind.isAPIKeyCloud && !credentialID.isEmpty ? credentialID : nil,
      isEnabled: configuration.profile?.isEnabled ?? true, cliExecutablePath: kind.isCLIAgent && !path.isEmpty ? path : nil)
  }

  private var canSubmit: Bool {
    guard !busy, !draft.name.isEmpty else { return false }
    if kind.isCLIAgent { return path.isEmpty || trustCustomExecutable }
    if isLocal { return endpointURL != nil && draft.modelName != nil }
    if kind.isAPIKeyCloud {
      return draft.modelName != nil && apiKeyCredentials.contains { $0.id == credentialID }
    }
    return true
  }

  var body: some View {
    VStack(spacing: 0) {
      header
      Form {
        if isLocal || kind.isCLIAgent {
          Section { TextField(AppLocalization.string("Display Name"), text: $name) }
        }
        if let disclosure = choice.disclosure {
          cliFields(disclosure)
        } else if kind.isAPIKeyCloud {
          apiFields
        } else if isLocal {
          localFields
        } else {
          Section(AppLocalization.string("On This Mac")) {
            Label(AppLocalization.string(Self.foundationAvailable ? "Available" : "Unavailable"),
              systemImage: Self.foundationAvailable ? "checkmark.circle.fill" : "exclamationmark.triangle")
            note(AppLocalization.string("Requires macOS 26 or later and Apple Intelligence turned on. No configuration is needed."))
          }
        }
      }
      .formStyle(.grouped)
      .disabled(busy)
      Divider()
      footer
    }
    .frame(minWidth: 440, idealWidth: 540, minHeight: 360, idealHeight: 520)
    .interactiveDismissDisabled(busy)
    .onChange(of: endpoint) { fetchedModels = [] }
    .onChange(of: draft) { result = .idle; error = nil }
    .task {
      if configuration.testOnOpen && canSubmit { await testConnection() }
    }
  }

  private var header: some View {
    HStack(spacing: 12) {
      Image(systemName: kind.settingsIcon)
        .font(.title2)
        .foregroundStyle(.secondary)
        .accessibilityHidden(true)
      VStack(alignment: .leading, spacing: 4) {
        Text(AppLocalization.format(configuration.profile == nil ? "Add %@" : "Edit %@",
          AppLocalization.string(choice.name)))
          .font(.title2.bold())
          .accessibilityAddTraits(.isHeader)
        Text(headerSubtitle).font(.subheadline).foregroundStyle(.secondary)
      }
      Spacer(minLength: 0)
    }
    .padding(20)
  }

  private var headerSubtitle: String {
    if kind.isCLIAgent { return AppLocalization.string("Uses your local CLI sign-in") }
    if kind.isAPIKeyCloud { return AppLocalization.string("Uses an API key from Credential Vault") }
    return endpointURL?.host ?? AppLocalization.string("Runs on this Mac")
  }

  private func cliFields(_ disclosure: AICLIAgentDisclosure) -> some View {
    Group {
      Section(AppLocalization.string("CLI Sign-In")) {
        if path.isEmpty {
          AIProviderStatusView(status: status, probing: probing)
        } else {
          note(AppLocalization.string("Test the custom executable to check its status."))
        }
        LabeledContent(AppLocalization.string("Sign in from Terminal")) {
          ViewThatFits(in: .horizontal) {
            HStack { loginCommand(disclosure); copyButton(disclosure) }
            VStack(alignment: .trailing) { loginCommand(disclosure); copyButton(disclosure) }
          }
        }
        modelFields
        DisclosureGroup(AppLocalization.string("Custom Executable Path"), isExpanded: $customPathExpanded) {
          TextField(AppLocalization.string("Executable path"), text: Binding(
            get: { path },
            set: { newPath in
              if newPath != path { trustCustomExecutable = false }
              path = newPath
            }
          ))
            .autocorrectionDisabled()
          if !path.isEmpty {
            Toggle(AppLocalization.string("I trust this custom executable path"), isOn: $trustCustomExecutable)
          }
        }
      }
      Section(AppLocalization.string("Privacy & Tradeoffs")) {
        note(AppLocalization.string(disclosure.privacy))
        note(AppLocalization.string(disclosure.tradeoffs))
      }
    }
  }

  private func loginCommand(_ disclosure: AICLIAgentDisclosure) -> some View {
    Text(disclosure.loginCommand).font(.body.monospaced()).textSelection(.enabled)
  }

  private func copyButton(_ disclosure: AICLIAgentDisclosure) -> some View {
    Button(AppLocalization.string("Copy sign-in command"), systemImage: "doc.on.doc") {
      NSPasteboard.general.clearContents()
      NSPasteboard.general.setString(disclosure.loginCommand, forType: .string)
    }
    .labelStyle(.iconOnly)
  }

  private var apiKeyCredentials: [CredentialRefRecord] {
    model.credentials.filter { $0.kind == .password }
  }

  private var apiFields: some View {
    Section(AppLocalization.string("API Key")) {
      modelFields
      Picker(AppLocalization.string("API key from credential vault"), selection: $credentialID) {
        Text(AppLocalization.string("Select credential")).tag("")
        ForEach(apiKeyCredentials) { Text($0.label).tag($0.id) }
      }
      note(AppLocalization.string("Add your API key in the credential vault. Only its Keychain reference is saved here. Cloud requests require a sanitized payload preview; production hosts require explicit approval."))
    }
  }

  private var localFields: some View {
    Section(AppLocalization.string("Local Server")) {
      TextField(AppLocalization.string("Endpoint URL"), text: $endpoint)
        .autocorrectionDisabled()
      note(AppLocalization.string("Only HTTP localhost or 127.0.0.1 endpoints are allowed."))
      modelFields
      Button(AppLocalization.string("Fetch Models"), systemImage: "arrow.clockwise") {
        busy = true
        Task { await fetchModels() }
      }
      .disabled(endpointURL == nil)
    }
  }

  private var modelFields: some View {
    Group {
      TextField(AppLocalization.string("Model name"), text: $modelName,
        prompt: kind.isCLIAgent ? Text(AppLocalization.string("Account default")) : nil)
        .autocorrectionDisabled()
      let presets = isLocal && choice.endpointURL != nil ? ["qwen2.5-coder:7b", "llama3.2"] : choice.modelPresets
      let serverModels = fetchedModels.filter { !presets.contains($0) }
      if !presets.isEmpty || !serverModels.isEmpty {
        Menu(AppLocalization.string(serverModels.isEmpty ? "Model Presets" : "Choose Model")) {
          ForEach(presets, id: \.self) { preset in Button(preset) { modelName = preset } }
          if !presets.isEmpty && !serverModels.isEmpty { Divider() }
          ForEach(serverModels, id: \.self) { serverModel in Button(serverModel) { modelName = serverModel } }
        }
      }
      AIProviderCapabilitiesView(profile: draft)
    }
  }

  private var footer: some View {
    VStack(alignment: .leading, spacing: 10) {
      if let error {
        Label(error, systemImage: "exclamationmark.circle").foregroundStyle(.red)
      } else if busy {
        ProgressView(AppLocalization.string("Checking provider…")).controlSize(.small)
      } else {
        switch result {
        case let .succeeded(latency, count):
          Label(count.map { AppLocalization.format("%1$@ models", String($0)) }
            ?? AppLocalization.format("Connected in %1$@ ms", String(latency)), systemImage: "checkmark.circle.fill")
        case let .failed(message):
          Label(message, systemImage: "exclamationmark.circle").foregroundStyle(.red)
        default: EmptyView()
        }
      }
      HStack {
        Button(AppLocalization.string("Test Connection")) {
          busy = true
          Task { await testConnection() }
        }
        .disabled(!canSubmit)
        Spacer()
        Button(AppLocalization.string("Cancel")) { dismiss() }
          .keyboardShortcut(.cancelAction)
          .disabled(busy)
        Button(AppLocalization.string(configuration.profile == nil ? "Add" : "Save")) { save() }
          .keyboardShortcut(.defaultAction)
          .buttonStyle(.borderedProminent)
          .disabled(!canSubmit)
      }
    }
    .padding(16)
  }

  private func note(_ message: String) -> some View {
    Text(message).font(.caption).foregroundStyle(.secondary)
  }

  private func testConnection() async {
    busy = true
    error = nil
    await model.testConnection(profile: draft, trustCustomExecutable: trustCustomExecutable)
    result = model.connectionTestState
    busy = false
  }

  private func fetchModels() async {
    defer { busy = false }
    guard let endpointURL else { return }
    error = nil
    result = .idle
    do {
      let discovered = try await model.fetchLocalModels(endpoint: endpointURL)
      fetchedModels = Array(Set(discovered.filter { !$0.isEmpty })).sorted()
      result = .succeeded(latencyMs: 0, modelCount: fetchedModels.count)
    } catch {
      fetchedModels = []
      self.error = AppLocalization.string("Could not fetch models from the local server.")
    }
  }

  private func save() {
    guard canSubmit else { return }
    do {
      if configuration.profile == nil {
        try model.addProfile(draft, trustCustomExecutable: trustCustomExecutable)
      } else {
        try model.updateProfile(draft, trustCustomExecutable: trustCustomExecutable)
      }
      dismiss()
    } catch {
      self.error = AppLocalization.string("Could not save the provider. Check its configuration.")
    }
  }

  private static var foundationAvailable: Bool {
    #if canImport(FoundationModels)
    if #available(macOS 26.0, *) { return SystemLanguageModel.default.isAvailable }
    #endif
    return false
  }
}

struct AIProviderStatusView: View {
  let status: AICLIAgentStatus?
  let probing: Bool

  var body: some View {
    if probing {
      ProgressView(Self.title(for: status, probing: true)).controlSize(.small)
    } else {
      VStack(alignment: .leading, spacing: 4) {
        Label(Self.title(for: status, probing: false),
          systemImage: status?.isAuthenticated == true ? "checkmark.circle.fill" : "exclamationmark.triangle")
          .symbolRenderingMode(.multicolor)
        if let detail = status?.detail {
          let message = if let version = status?.version,
                           detail == CodexAgentProvider.ContainmentError.unverifiedRelease(version).localizedDescription,
                           version != "0.172.0" {
            AppLocalization.format("Codex CLI %@ has not been verified for text-only execution.", version)
          } else {
            AppLocalization.string(detail)
          }
          Text(message).font(.caption).foregroundStyle(.secondary)
        }
      }
    }
  }

  static func title(for status: AICLIAgentStatus?, probing: Bool) -> String {
    if probing { return AppLocalization.string("Checking CLI status…") }
    guard let status, status.isInstalled else { return AppLocalization.string("Not installed or could not be verified") }
    if status.isAuthenticated { return AppLocalization.string("Installed and signed in") }
    if status.detail == "Sign in to the CLI in Terminal." || status.detail == nil {
      return AppLocalization.string("Installed · Sign-in required")
    }
    return AppLocalization.string("Blocked for safety")
  }
}

struct AIProviderCapabilitiesView: View {
  let profile: AIProviderProfile

  var body: some View {
    let capabilities = AIModelCapabilities.resolve(for: profile)
    HStack(spacing: 5) {
      AIProviderBadge(title: AppLocalization.string("Text"))
      if capabilities.supportsImages { AIProviderBadge(title: AppLocalization.string("Vision")) }
      if capabilities.supportsToolUse { AIProviderBadge(title: AppLocalization.string("Tools")) }
    }
  }
}

struct AIProviderBadge: View {
  let title: String

  var body: some View {
    Text(title)
      .font(.caption2.weight(.medium))
      .padding(.horizontal, 7)
      .padding(.vertical, 2)
      .background(.quaternary, in: Capsule())
  }
}
