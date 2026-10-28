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

  let host: HostRecord?
  let workspaces: [WorkspaceRecord]
  let groups: [HostGroupRecord]
  let preferredWorkspaceID: String?
  let preferredGroupID: String?
  let onSave: (HostDraft) throws -> Void

  init(
    host: HostRecord?,
    workspaces: [WorkspaceRecord],
    groups: [HostGroupRecord],
    preferredWorkspaceID: String?,
    preferredGroupID: String?,
    onSave: @escaping (HostDraft) throws -> Void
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
    }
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
    do {
      try onSave(draft)
      dismiss()
    } catch {
      validationError = error.localizedDescription
    }
  }
}
