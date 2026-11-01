import AppCore
import SwiftUI

struct HostEditorSheet: View {
  @Environment(\.dismiss) private var dismiss
  @FocusState private var nameFocused: Bool
  @State private var displayName: String
  @State private var address: String
  @State private var environment: HostEnvironment
  @State private var workspaceID: String
  @State private var groupID: String
  @State private var validationError: String?
  @State private var preset: SSHConnectionPreset
  @State private var portString: String
  @State private var credentialRefs: [CredentialRefRecord] = []
  @State private var password = ""

  let host: HostRecord?
  let workspaces: [WorkspaceRecord]
  let groups: [HostGroupRecord]
  let preferredWorkspaceID: String?
  let preferredGroupID: String?
  let onSave: (HostDraft) throws -> HostRecord

  init(
    host: HostRecord?,
    workspaces: [WorkspaceRecord],
    groups: [HostGroupRecord],
    preferredWorkspaceID: String?,
    preferredGroupID: String?,
    onSave: @escaping (HostDraft) throws -> HostRecord
  ) {
    self.host = host
    self.workspaces = workspaces
    self.groups = groups
    self.preferredWorkspaceID = preferredWorkspaceID
    self.preferredGroupID = preferredGroupID
    self.onSave = onSave
    _displayName = State(initialValue: host?.displayName ?? "")
    _address = State(initialValue: host?.address ?? "")
    _environment = State(initialValue: host?.environment ?? .development)
    _workspaceID = State(initialValue: host?.workspaceID ?? preferredWorkspaceID ?? workspaces.first?.id ?? "")
    _groupID = State(initialValue: host?.groupID ?? preferredGroupID ?? "")
    let preset = host.flatMap { SSHConnectionPreset.load(hostID: $0.id) } ?? SSHConnectionPreset()
    _preset = State(initialValue: preset)
    _portString = State(initialValue: String(preset.port))
  }

  private var selectedWorkspaceGroups: [HostGroupRecord] {
    groups.filter { $0.workspaceID == workspaceID }
  }

  var body: some View {
    NavigationStack {
      Form {
        Section("Host") {
          TextField("Name", text: $displayName)
            .focused($nameFocused)
            .accessibilityLabel("Host name")
          TextField("Address", text: $address)
            .accessibilityLabel("Host address")
          Picker("Environment", selection: $environment) {
            ForEach(HostEnvironment.allCases) { value in
              Text(value.title).tag(value)
            }
          }
        }

        sshSection

        Section("Workspace") {
          if let host {
            Text(workspaces.first(where: { $0.id == host.workspaceID })?.name ?? "Unknown workspace")
          } else if workspaces.count > 1 {
            Picker("Workspace", selection: $workspaceID) {
              ForEach(workspaces) { workspace in
                Text(workspace.name).tag(workspace.id)
              }
            }
          } else if let workspace = workspaces.first {
            Text(workspace.name)
          } else {
            Text("A Local workspace will be created when you save this host.")
              .foregroundStyle(.secondary)
          }
        }

        if let host {
          Section("Group") {
            Text(host.groupID.flatMap { id in groups.first(where: { $0.id == id })?.name } ?? "Ungrouped")
            Text("Use Move To in the host row to change its workspace or group.")
              .font(.caption)
              .foregroundStyle(.secondary)
          }
        } else if !selectedWorkspaceGroups.isEmpty {
          Section("Group") {
            Picker("Group", selection: $groupID) {
              Text("Ungrouped").tag("")
              ForEach(selectedWorkspaceGroups) { group in
                Text(group.name).tag(group.id)
              }
            }
            .onChange(of: workspaceID) { _, selectedWorkspaceID in
              if !groups.contains(where: { $0.id == groupID && $0.workspaceID == selectedWorkspaceID }) {
                groupID = ""
              }
            }
          }
        }

        if let validationError {
          Text(validationError)
            .foregroundStyle(.red)
            .accessibilityAddTraits(.updatesFrequently)
        }
      }
      .formStyle(.grouped)
      .navigationTitle(host == nil ? "Add Host" : "Edit Host")
      .toolbar {
        ToolbarItem(placement: .cancellationAction) {
          Button("Cancel") { dismiss() }
        }
        ToolbarItem(placement: .confirmationAction) {
          Button("Save", action: save)
            .keyboardShortcut(.defaultAction)
        }
      }
      .frame(minWidth: 440, minHeight: 380)
      .onAppear { nameFocused = host == nil }
      .task { loadCredentialRefs() }
    }
  }

  private var sshSection: some View {
    Section {
      TextField("Username", text: $preset.username)
      TextField("Port", text: $portString)
      Picker("Authentication", selection: $preset.auth) {
        Text("Password").tag(SSHConnectionPreset.Auth.password)
        Text("Saved Keychain credential").tag(SSHConnectionPreset.Auth.keychainCredential)
        Text("SSH agent").tag(SSHConnectionPreset.Auth.sshAgent)
      }
      if preset.auth == .password {
        SecureField("Password", text: $password, prompt: Text("Leave empty to ask on connect"))
          .accessibilityLabel("SSH password, saved to Keychain")
      }
      if preset.auth == .keychainCredential {
        Picker("Credential", selection: $preset.credentialID) {
          Text("Choose…").tag(String?.none)
          ForEach(credentialRefs) { record in
            Text("\(record.label) — \(record.kind.title)").tag(String?.some(record.id))
          }
        }
        TextField("Key file (optional)", text: $preset.keyFilePath, prompt: Text("~/.ssh/id_ed25519"))
      }
    } header: {
      Text("SSH Connection")
    } footer: {
      Text("Pre-fills Connect. A password entered here is stored in Keychain, never in plaintext.")
        .font(.caption)
        .foregroundStyle(.secondary)
    }
  }

  private func loadCredentialRefs() {
    guard let repository = try? SQLiteHostRepository.openApplicationRepository() else { return }
    credentialRefs = (try? repository.listCredentialRefs()) ?? []
    try? repository.close()
  }

  private func save() {
    let selectedGroupID = selectedWorkspaceGroups.first(where: { $0.id == groupID })?.id
    let draft = HostDraft(
      displayName: displayName,
      address: address,
      environment: environment,
      workspaceID: workspaceID.isEmpty ? nil : workspaceID,
      groupID: selectedGroupID
    )
    let username = preset.username.trimmingCharacters(in: .whitespacesAndNewlines)
    guard let port = Int(portString), (1...65535).contains(port) else {
      validationError = "SSH port must be between 1 and 65535."
      return
    }
    guard !username.isEmpty, !username.hasPrefix("-") else {
      validationError = "SSH username is invalid."
      return
    }
    do {
      let saved = try onSave(draft)
      var preset = preset
      preset.username = username
      preset.port = port
      if preset.auth == .password && !password.isEmpty {
        let prepared = try SSHPasswordAuthenticationService().preparePasswordAuthentication(
          secret: ProtectedSecret(data: Data(password.utf8)),
          saveToKeychain: true,
          label: nil,
          defaultLabel: "\(saved.displayName) (\(username))"
        )
        password = ""
        if let record = prepared.savedRecord {
          preset.auth = .keychainCredential
          preset.credentialID = record.id
        }
      }
      preset.save(hostID: saved.id)
      dismiss()
    } catch {
      validationError = error.localizedDescription
    }
  }
}
