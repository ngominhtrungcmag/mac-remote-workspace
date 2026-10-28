import AppCore
import SwiftUI

struct HostInventoryView: View {
  @State private var repository: SQLiteHostRepository?
  @State private var hosts: [HostRecord] = []
  @State private var workspaces: [WorkspaceRecord] = []
  @State private var storageError: String?
  @State private var operationError: String?
  @State private var editingHost: HostRecord?
  @State private var showingEditor = false
  @State private var deletingHost: HostRecord?
  @State private var confirmingDelete = false

  private var workspaceNames: [String: String] {
    Dictionary(uniqueKeysWithValues: workspaces.map { ($0.id, $0.name) })
  }

  var body: some View {
    Group {
      if let storageError {
        VStack(spacing: 12) {
          Image(systemName: "externaldrive.badge.xmark")
            .font(.system(size: 36))
            .foregroundStyle(.secondary)
            .accessibilityHidden(true)
          Text("Host inventory is unavailable")
            .font(.title2.weight(.semibold))
            .accessibilityAddTraits(.isHeader)
          Text(storageError)
            .foregroundStyle(.secondary)
            .multilineTextAlignment(.center)
          Button("Try Again", action: loadInventory)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
      } else if repository == nil {
        ProgressView("Opening local inventory…")
          .frame(maxWidth: .infinity, maxHeight: .infinity)
      } else if hosts.isEmpty {
        emptyState
      } else {
        List {
          ForEach(hosts) { host in
            hostRow(host)
          }
        }
        .listStyle(.inset)
      }
    }
    .navigationTitle(AppDestination.hosts.title)
    .toolbar {
      ToolbarItem(placement: .primaryAction) {
        Button {
          editingHost = nil
          showingEditor = true
        } label: {
          Label("Add Host", systemImage: "plus")
        }
        .disabled(repository == nil || storageError != nil)
      }
    }
    .onAppear(perform: loadInventory)
    .sheet(isPresented: $showingEditor, onDismiss: { editingHost = nil }) {
      HostEditorSheet(host: editingHost, workspaces: workspaces) { draft in
        try save(draft, editing: editingHost)
      }
    }
    .confirmationDialog(
      "Delete \(deletingHost?.displayName ?? "host")?",
      isPresented: $confirmingDelete,
      titleVisibility: .visible
    ) {
      Button("Delete Host", role: .destructive) {
        if let deletingHost { delete(deletingHost) }
      }
    } message: {
      Text("Its connection profiles and history will be removed. Saved credentials are kept.")
    }
    .alert("Inventory error", isPresented: errorAlertPresented) {
      Button("OK", role: .cancel) { operationError = nil }
    } message: {
      Text(operationError ?? "The operation could not be completed.")
    }
  }

  private var errorAlertPresented: Binding<Bool> {
    Binding(
      get: { operationError != nil },
      set: { if !$0 { operationError = nil } }
    )
  }

  private var emptyState: some View {
    VStack(spacing: 12) {
      Image(systemName: AppDestination.hosts.symbolName)
        .font(.system(size: 40))
        .foregroundStyle(.secondary)
        .accessibilityHidden(true)
      Text(AppDestination.hosts.emptyState.title)
        .font(.title2.weight(.semibold))
        .accessibilityAddTraits(.isHeader)
      Text(AppDestination.hosts.emptyState.message)
        .foregroundStyle(.secondary)
        .multilineTextAlignment(.center)
      Button("Add Host") {
        editingHost = nil
        showingEditor = true
      }
      .buttonStyle(.borderedProminent)
    }
    .frame(maxWidth: .infinity, maxHeight: .infinity)
  }

  private func hostRow(_ host: HostRecord) -> some View {
    HStack(spacing: 14) {
      VStack(alignment: .leading, spacing: 4) {
        Text(host.displayName)
          .font(.headline)
        Text("\(host.address) · \(workspaceNames[host.workspaceID] ?? "Unknown workspace")")
          .foregroundStyle(.secondary)
      }
      Spacer(minLength: 16)
      Text(host.environment.title)
        .font(.caption.weight(.semibold))
        .foregroundColor(host.environment == .production ? .red : .secondary)
        .padding(.horizontal, 8)
        .padding(.vertical, 4)
        .background(
          Capsule().fill(host.environment == .production ? Color.red.opacity(0.12) : Color.secondary.opacity(0.12))
        )
      Button {
        editingHost = host
        showingEditor = true
      } label: {
        Label("Edit Host", systemImage: "pencil")
      }
      .labelStyle(.iconOnly)
      Button(role: .destructive) {
        deletingHost = host
        confirmingDelete = true
      } label: {
        Label("Delete Host", systemImage: "trash")
      }
      .labelStyle(.iconOnly)
    }
    .padding(.vertical, 6)
  }

  private func loadInventory() {
    do {
      if repository == nil {
        guard let applicationSupportDirectory = FileManager.default.urls(
          for: .applicationSupportDirectory, in: .userDomainMask
        ).first else {
          throw CocoaError(.fileNoSuchFile)
        }
        repository = try SQLiteHostRepository(
          databaseURL: SQLiteHostRepository.applicationDatabaseURL(
            applicationSupportDirectory: applicationSupportDirectory
          )
        )
      }
      try refresh()
    } catch {
      storageError = error.localizedDescription
    }
  }

  private func refresh() throws {
    guard let repository else { throw SQLiteRepositoryError.closed }
    workspaces = try repository.listWorkspaces()
    hosts = try repository.listHosts()
    storageError = nil
  }

  private func save(_ draft: HostDraft, editing host: HostRecord?) throws {
    guard let repository else { throw SQLiteRepositoryError.closed }
    let saved: HostRecord
    if let host {
      saved = try repository.updateHost(id: host.id, expectedVersion: host.version, draft: draft)
    } else {
      saved = try repository.createHost(draft)
    }
    hosts.removeAll { $0.id == saved.id }
    hosts.append(saved)
    hosts.sort { $0.displayName.localizedCaseInsensitiveCompare($1.displayName) == .orderedAscending }
    do {
      workspaces = try repository.listWorkspaces()
      storageError = nil
    } catch {
      operationError = error.localizedDescription
    }
  }

  private func delete(_ host: HostRecord) {
    do {
      guard let repository else { throw SQLiteRepositoryError.closed }
      try repository.deleteHost(id: host.id)
      hosts.removeAll { $0.id == host.id }
      do {
        try refresh()
      } catch {
        operationError = error.localizedDescription
      }
    } catch {
      operationError = error.localizedDescription
    }
  }
}

private struct HostEditorSheet: View {
  @Environment(\.dismiss) private var dismiss
  @State private var displayName: String
  @State private var address: String
  @State private var environment: HostEnvironment
  @State private var workspaceID: String
  @State private var validationError: String?

  let host: HostRecord?
  let workspaces: [WorkspaceRecord]
  let onSave: (HostDraft) throws -> Void

  init(
    host: HostRecord?,
    workspaces: [WorkspaceRecord],
    onSave: @escaping (HostDraft) throws -> Void
  ) {
    self.host = host
    self.workspaces = workspaces
    self.onSave = onSave
    _displayName = State(initialValue: host?.displayName ?? "")
    _address = State(initialValue: host?.address ?? "")
    _environment = State(initialValue: host?.environment ?? .development)
    _workspaceID = State(initialValue: host?.workspaceID ?? workspaces.first?.id ?? "")
  }

  var body: some View {
    NavigationStack {
      Form {
        Section("Host") {
          TextField("Name", text: $displayName)
          TextField("Address", text: $address)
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
          Button("Save") { save() }
            .keyboardShortcut(.defaultAction)
        }
      }
      .frame(minWidth: 440, minHeight: 360)
    }
  }

  private func save() {
    let draft = HostDraft(
      displayName: displayName,
      address: address,
      environment: environment,
      workspaceID: workspaceID.isEmpty ? nil : workspaceID
    )
    do {
      try onSave(draft)
      dismiss()
    } catch {
      validationError = error.localizedDescription
    }
  }
}
