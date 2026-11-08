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
  @State private var rdpPort = "3389"
  @State private var rdpUsername = ""
  @State private var rdpCredentialID: String?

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
        Section(AppLocalization.string("Host")) {
          TextField(AppLocalization.string("Name"), text: $displayName)
            .focused($nameFocused)
            .accessibilityLabel(AppLocalization.string("Host name"))
          TextField(AppLocalization.string("Address"), text: $address)
            .accessibilityLabel(AppLocalization.string("Host address"))
          Picker(AppLocalization.string("Environment"), selection: $environment) {
            ForEach(HostEnvironment.allCases) { value in
              Text(value.localizedTitle).tag(value)
            }
          }
        }

        sshSection

        rdpSection

        Section(AppLocalization.string("Workspace")) {
          if let host {
            Text(workspaces.first(where: { $0.id == host.workspaceID })?.name ?? AppLocalization.string("Unknown workspace"))
          } else if workspaces.count > 1 {
            Picker(AppLocalization.string("Workspace"), selection: $workspaceID) {
              ForEach(workspaces) { workspace in
                Text(workspace.name).tag(workspace.id)
              }
            }
          } else if let workspace = workspaces.first {
            Text(workspace.name)
          } else {
            Text(AppLocalization.string("A Local workspace will be created when you save this host."))
              .foregroundStyle(.secondary)
          }
        }

        if let host {
          Section(AppLocalization.string("Group")) {
            Text(host.groupID.flatMap { id in groups.first(where: { $0.id == id })?.name } ?? AppLocalization.string("Ungrouped"))
            Text(AppLocalization.string("Use Move To in the host row to change its workspace or group."))
              .font(.caption)
              .foregroundStyle(.secondary)
          }
        } else if !selectedWorkspaceGroups.isEmpty {
          Section(AppLocalization.string("Group")) {
            Picker(AppLocalization.string("Group"), selection: $groupID) {
              Text(AppLocalization.string("Ungrouped")).tag("")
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
      .navigationTitle(host == nil ? AppLocalization.string("Add Host") : AppLocalization.string("Edit Host"))
      .toolbar {
        ToolbarItem(placement: .cancellationAction) {
          Button(AppLocalization.string("Cancel")) { dismiss() }
            .keyboardShortcut(.cancelAction)
        }
        ToolbarItem(placement: .confirmationAction) {
          Button(AppLocalization.string("Save"), action: save)
            .buttonStyle(WorkspacePrimaryButtonStyle())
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
      TextField(AppLocalization.string("Username"), text: $preset.username)
      TextField(AppLocalization.string("Port"), text: $portString)
      Picker(AppLocalization.string("Authentication"), selection: $preset.auth) {
        Text(AppLocalization.string("Password")).tag(SSHConnectionPreset.Auth.password)
        Text(AppLocalization.string("Saved Keychain credential")).tag(SSHConnectionPreset.Auth.keychainCredential)
        Text(AppLocalization.string("SSH agent")).tag(SSHConnectionPreset.Auth.sshAgent)
      }
      if preset.auth == .password {
        SecureField(AppLocalization.string("Password"), text: $password, prompt: Text(AppLocalization.string("Leave empty to ask on connect")))
          .accessibilityLabel(AppLocalization.string("SSH password, saved to Keychain"))
      }
      if preset.auth == .keychainCredential {
        Picker(AppLocalization.string("Credential"), selection: $preset.credentialID) {
          Text(AppLocalization.string("Choose…")).tag(String?.none)
          ForEach(credentialRefs) { record in
            Text("\(record.label) — \(record.kind.localizedTitle)").tag(String?.some(record.id))
          }
        }
        TextField(AppLocalization.string("Key file (optional)"), text: $preset.keyFilePath, prompt: Text("~/.ssh/id_ed25519"))
      }
    } header: {
      Text(AppLocalization.string("SSH Connection"))
    } footer: {
      Text(AppLocalization.string("Pre-fills Connect. A password entered here is stored in Keychain, never in plaintext."))
        .font(.caption)
        .foregroundStyle(.secondary)
    }
  }

  private var rdpSection: some View {
    Section {
      TextField(AppLocalization.string("Username"), text: $rdpUsername)
        .accessibilityLabel(AppLocalization.string("RDP username"))
      TextField(AppLocalization.string("Port"), text: $rdpPort)
        .accessibilityLabel(AppLocalization.string("RDP port"))
      Picker(AppLocalization.string("Keychain Credential"), selection: $rdpCredentialID) {
        Text(AppLocalization.string("None")).tag(String?.none)
        ForEach(credentialRefs) { record in
          Text("\(record.label) — \(record.kind.localizedTitle)").tag(String?.some(record.id))
        }
      }
    } header: {
      Text(AppLocalization.string("Remote Desktop (RDP)"))
    } footer: {
      Text(AppLocalization.string("Use DOMAIN\\user or user@domain for Windows domain accounts. Manage passwords in Security → Credentials."))
        .font(.caption)
        .foregroundStyle(.secondary)
    }
  }

  private func loadCredentialRefs() {
    guard let repository = try? SQLiteHostRepository.openApplicationRepository() else { return }
    credentialRefs = (try? repository.listCredentialRefs()) ?? []
    if let host, let profile = try? repository.rdpProfileDefaults(hostID: host.id) {
      rdpPort = String(profile.port)
      rdpUsername = profile.username
      rdpCredentialID = profile.credentialRefID
    }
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
      validationError = AppLocalization.string("SSH port must be between 1 and 65535.")
      return
    }
    guard !username.isEmpty, !username.hasPrefix("-") else {
      validationError = AppLocalization.string("SSH username is invalid.")
      return
    }
    guard let remotePort = Int(rdpPort), (1...65535).contains(remotePort) else {
      validationError = AppLocalization.string("RDP port must be between 1 and 65535.")
      return
    }
    let remoteUser = rdpUsername.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !remoteUser.isEmpty || (rdpCredentialID == nil && remotePort == 3389) else {
      validationError = AppLocalization.string("Enter an RDP username to save the RDP settings.")
      return
    }
    do {
      let saved = try onSave(draft)
      if !remoteUser.isEmpty {
        let repository = try SQLiteHostRepository.openApplicationRepository()
        defer { try? repository.close() }
        try repository.upsertRdpProfile(hostID: saved.id, port: remotePort, username: remoteUser, credentialRefID: rdpCredentialID)
      }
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
      try preset.saveThrowing(hostID: saved.id)
      dismiss()
    } catch {
      validationError = error.localizedDescription
    }
  }
}
