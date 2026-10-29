import AppCore
import SwiftUI

struct NativeInventoryView: View {
  @ObservedObject var store: WorkspaceStore
  @State private var selectedScope: InventoryScope? = .all
  @State private var activeSheet: InventorySheet?
  @State private var deleteTarget: DeleteTarget?
  @State private var operationError: String?

  private var selectedWorkspace: WorkspaceRecord? {
    switch selectedScope ?? .all {
    case .all:
      return nil
    case .workspace(let id):
      return store.workspaces.first { $0.id == id }
    case .group(let id):
      guard let group = store.groups.first(where: { $0.id == id }) else { return nil }
      return store.workspaces.first { $0.id == group.workspaceID }
    }
  }

  private var selectedGroup: HostGroupRecord? {
    guard case .group(let id) = selectedScope else { return nil }
    return store.groups.first { $0.id == id }
  }

  private var visibleHosts: [HostRecord] {
    switch selectedScope ?? .all {
    case .all:
      store.hosts
    case .workspace(let id):
      store.hosts.filter { $0.workspaceID == id }
    case .group(let id):
      store.hosts.filter { $0.groupID == id }
    }
  }

  private var scopeTitle: String {
    switch selectedScope ?? .all {
    case .all:
      "All Hosts"
    case .workspace(let id):
      store.workspaces.first(where: { $0.id == id })?.name ?? "Workspace"
    case .group(let id):
      store.groups.first(where: { $0.id == id })?.name ?? "Group"
    }
  }

  var body: some View {
    Group {
      if let storageError = store.storageError {
        unavailableState(storageError)
      } else {
        HStack(spacing: 0) {
          organizationSidebar
          Divider()
          inventoryContent
        }
      }
    }
    .navigationTitle(AppDestination.hosts.title)
    .toolbar {
      ToolbarItem(placement: .primaryAction) {
        Button(action: addHost) {
          Label("Add Host", systemImage: "plus")
        }
        .disabled(store.storageError != nil)
      }
      ToolbarItem {
        organizationMenu
      }
    }
    .sheet(item: $activeSheet, content: sheetContent)
    .confirmationDialog(
      deleteTarget?.title ?? "Delete item?",
      isPresented: deleteConfirmationPresented,
      titleVisibility: .visible
    ) {
      Button(deleteTarget?.buttonTitle ?? "Delete", role: .destructive, action: deleteSelectedItem)
      Button("Cancel", role: .cancel) { deleteTarget = nil }
    } message: {
      Text(deleteTarget?.message ?? "This action cannot be undone.")
    }
    .alert("Inventory error", isPresented: errorAlertPresented) {
      Button("OK", role: .cancel) { operationError = nil }
    } message: {
      Text(operationError ?? "The operation could not be completed.")
    }
  }

  private var organizationSidebar: some View {
    List(selection: $selectedScope) {
      scopeRow("All Hosts", symbol: "server.rack", count: store.hosts.count)
        .tag(InventoryScope.all)

      Section("Workspaces") {
        ForEach(store.workspaces) { workspace in
          scopeRow(
            workspace.name,
            symbol: "folder",
            count: store.hosts.filter { $0.workspaceID == workspace.id }.count
          )
          .tag(InventoryScope.workspace(workspace.id))
          .contextMenu {
            Button("New Group") { activeSheet = .organization(.createGroup(workspace)) }
            Button("Rename Workspace") { activeSheet = .organization(.renameWorkspace(workspace)) }
            Button("Delete Workspace", role: .destructive) { requestWorkspaceDeletion(workspace) }
          }

          ForEach(groups(in: workspace.id)) { group in
            scopeRow(
              group.name,
              symbol: "folder.fill",
              count: store.hosts.filter { $0.groupID == group.id }.count
            )
            .padding(.leading, 12)
            .tag(InventoryScope.group(group.id))
            .contextMenu {
              Button("Rename Group") { activeSheet = .organization(.renameGroup(group)) }
              Button("Delete Group", role: .destructive) { requestGroupDeletion(group) }
            }
          }
        }
      }
    }
    .listStyle(.sidebar)
    .frame(width: 220)
    .scrollContentBackground(.hidden)
    .background(.ultraThinMaterial)
    .accessibilityLabel("Workspace and group list")
  }

  private var inventoryContent: some View {
    VStack(spacing: 0) {
      HStack(alignment: .firstTextBaseline) {
        VStack(alignment: .leading, spacing: 3) {
          Text(scopeTitle)
            .font(.title2.weight(.semibold))
            .accessibilityAddTraits(.isHeader)
          Text("\(visibleHosts.count) hosts")
            .font(.caption)
            .foregroundStyle(.secondary)
        }
        Spacer()
      }
      .padding(.horizontal, 20)
      .padding(.top, 16)
      .padding(.bottom, 10)

      if visibleHosts.isEmpty {
        emptyState
      } else {
        Table(visibleHosts) {
          TableColumn("Host") { host in
            VStack(alignment: .leading, spacing: 3) {
              Text(host.displayName).font(.headline)
              Text(host.address).font(.caption).foregroundStyle(.secondary)
            }
            .padding(.vertical, 4)
          }
          TableColumn("Workspace") { host in
            Text(store.workspaces.first(where: { $0.id == host.workspaceID })?.name ?? "Unknown")
          }
          TableColumn("Group") { host in
            Text(host.groupID.flatMap { id in store.groups.first(where: { $0.id == id })?.name } ?? "Ungrouped")
              .foregroundStyle(.secondary)
          }
          TableColumn("Environment") { host in
            Text(host.environment.title)
              .font(.caption.weight(.semibold))
              .padding(.horizontal, 8)
              .padding(.vertical, 3)
              .background(
                Capsule()
                  .fill(host.environment == .production ? Color.red.opacity(0.18) : Color.primary.opacity(0.08))
              )
              .foregroundStyle(host.environment == .production ? .red : .secondary)
          }
          TableColumn("Actions") { host in
            HStack(spacing: 8) {
              Button {
                activeSheet = .connectSsh(host)
              } label: {
                Label("Connect SSH for \(host.displayName)", systemImage: "terminal")
              }
              .buttonStyle(.plain)
              .labelStyle(.iconOnly)
              .accessibilityLabel("Connect SSH for \(host.displayName)")

              Button {
                activeSheet = .launchRdp(host)
              } label: {
                Label("Launch RDP for \(host.displayName)", systemImage: "arrow.up.forward.app")
              }
              .buttonStyle(.plain)
              .labelStyle(.iconOnly)
              .accessibilityLabel("Launch RDP for \(host.displayName)")

              Button {
                activeSheet = .editHost(host)
              } label: {
                Label("Edit \(host.displayName)", systemImage: "pencil")
              }
              .buttonStyle(.plain)
              .labelStyle(.iconOnly)
              .accessibilityLabel("Edit \(host.displayName)")

              moveMenu(for: host)

              Button(role: .destructive) {
                deleteTarget = .host(host)
              } label: {
                Label("Delete \(host.displayName)", systemImage: "trash")
              }
              .buttonStyle(.plain)
              .labelStyle(.iconOnly)
            }
          }
        }
        .tableStyle(.inset(alternatesRowBackgrounds: true))
        .scrollContentBackground(.hidden)
      }
    }
    .background(.regularMaterial)
    .frame(maxWidth: .infinity, maxHeight: .infinity)
  }

  private var emptyState: some View {
    VStack(spacing: 12) {
      Image(systemName: "server.rack")
        .font(.system(size: 40))
        .foregroundStyle(.secondary)
        .accessibilityHidden(true)
      Text(visibleHosts.isEmpty && store.hosts.isEmpty ? "No saved hosts" : "No hosts in this selection")
        .font(.title2.weight(.semibold))
        .accessibilityAddTraits(.isHeader)
      Text("Add a host to keep its address and environment on this Mac.")
        .foregroundStyle(.secondary)
        .multilineTextAlignment(.center)
      Button("Add Host", action: addHost)
        .buttonStyle(.borderedProminent)
    }
    .frame(maxWidth: .infinity, maxHeight: .infinity)
  }

  private func unavailableState(_ message: String) -> some View {
    VStack(spacing: 12) {
      Image(systemName: "externaldrive.badge.xmark")
        .font(.system(size: 36))
        .foregroundStyle(.secondary)
        .accessibilityHidden(true)
      Text("Workspace inventory is unavailable")
        .font(.title2.weight(.semibold))
        .accessibilityAddTraits(.isHeader)
      Text(message)
        .foregroundStyle(.secondary)
        .multilineTextAlignment(.center)
      Button("Try Again", action: store.retry)
    }
    .frame(maxWidth: .infinity, maxHeight: .infinity)
    .navigationTitle(AppDestination.hosts.title)
  }

  private var organizationMenu: some View {
    Menu {
      Button("New Workspace") { activeSheet = .organization(.createWorkspace) }
      if let workspace = selectedWorkspace {
        Divider()
        Button("New Group in \(workspace.name)") { activeSheet = .organization(.createGroup(workspace)) }
        Button("Rename Workspace…") { activeSheet = .organization(.renameWorkspace(workspace)) }
        Button("Delete Workspace…", role: .destructive) { requestWorkspaceDeletion(workspace) }
      }
      if let group = selectedGroup {
        Divider()
        Button("Rename Group…") { activeSheet = .organization(.renameGroup(group)) }
        Button("Delete Group…", role: .destructive) { requestGroupDeletion(group) }
      }
    } label: {
      Label("Manage Organization", systemImage: "folder.badge.gearshape")
    }
    .disabled(store.storageError != nil)
    .accessibilityLabel("Manage workspaces and groups")
  }

  private func moveMenu(for host: HostRecord) -> some View {
    Menu {
      ForEach(store.workspaces) { workspace in
        Menu(workspace.name) {
          Button("Ungrouped") {
            move(host, to: workspace, groupID: nil)
          }
          .disabled(host.workspaceID == workspace.id && host.groupID == nil)
          let workspaceGroups = groups(in: workspace.id)
          if !workspaceGroups.isEmpty { Divider() }
          ForEach(workspaceGroups) { group in
            Button(group.name) {
              move(host, to: workspace, groupID: group.id)
            }
            .disabled(host.workspaceID == workspace.id && host.groupID == group.id)
          }
        }
      }
    } label: {
      Label("Move \(host.displayName)", systemImage: "folder")
    }
    .labelStyle(.iconOnly)
    .accessibilityLabel("Move \(host.displayName) to workspace or group")
    .disabled(store.workspaces.isEmpty)
  }

  private var errorAlertPresented: Binding<Bool> {
    Binding(
      get: { operationError != nil },
      set: { if !$0 { operationError = nil } }
    )
  }

  private var deleteConfirmationPresented: Binding<Bool> {
    Binding(
      get: { deleteTarget != nil },
      set: { if !$0 { deleteTarget = nil } }
    )
  }

  private func scopeRow(_ name: String, symbol: String, count: Int) -> some View {
    HStack(spacing: 8) {
      Label(name, systemImage: symbol)
        .lineLimit(1)
      Spacer(minLength: 4)
      Text(count.formatted())
        .font(.caption.monospacedDigit())
        .foregroundStyle(.secondary)
        .accessibilityHidden(true)
    }
    .padding(.vertical, 3)
    .contentShape(Rectangle())
  }

  private func groups(in workspaceID: String) -> [HostGroupRecord] {
    store.groups.filter { $0.workspaceID == workspaceID }
  }

  private func isSelected(_ scope: InventoryScope) -> Bool {
    selectedScope == scope
  }

  private func addHost() {
    let workspace = selectedWorkspace ?? (store.workspaces.count == 1 ? store.workspaces.first : nil)
    activeSheet = .addHost(workspaceID: workspace?.id, groupID: selectedGroup?.id)
  }

  @ViewBuilder
  private func sheetContent(for sheet: InventorySheet) -> some View {
    switch sheet {
    case .connectSsh(let host):
      SSHSessionSheet(host: host)
    case .launchRdp(let host):
      RdpLaunchSheet(host: host)
    case .addHost(let workspaceID, let groupID):
      HostEditorSheet(
        host: nil,
        workspaces: store.workspaces,
        groups: store.groups,
        preferredWorkspaceID: workspaceID,
        preferredGroupID: groupID
      ) { draft in
        _ = try store.createHost(draft)
      }
    case .editHost(let host):
      HostEditorSheet(
        host: host,
        workspaces: store.workspaces,
        groups: store.groups,
        preferredWorkspaceID: nil,
        preferredGroupID: nil
      ) { draft in
        _ = try store.updateHost(id: host.id, expectedVersion: host.version, draft: draft)
      }
    case .organization(let kind):
      organizationSheet(for: kind)
    }
  }

  private func organizationSheet(for kind: OrganizationSheetKind) -> some View {
    switch kind {
    case .createWorkspace:
      OrganizationNameSheet(title: "New Workspace", fieldLabel: "Workspace name") { name in
        _ = try store.createWorkspace(name: name)
      }
    case .renameWorkspace(let workspace):
      OrganizationNameSheet(
        title: "Rename Workspace", fieldLabel: "Workspace name", initialName: workspace.name
      ) { name in
        _ = try store.updateWorkspace(id: workspace.id, expectedVersion: workspace.version, name: name)
      }
    case .createGroup(let workspace):
      OrganizationNameSheet(title: "New Group", fieldLabel: "Group name") { name in
        _ = try store.createGroup(workspaceID: workspace.id, name: name)
      }
    case .renameGroup(let group):
      OrganizationNameSheet(title: "Rename Group", fieldLabel: "Group name", initialName: group.name) { name in
        _ = try store.updateGroup(id: group.id, expectedVersion: group.version, name: name)
      }
    }
  }

  private func requestWorkspaceDeletion(_ workspace: WorkspaceRecord) {
    let hostCount = store.hosts.filter { $0.workspaceID == workspace.id }.count
    deleteTarget = .workspace(workspace, hostCount: hostCount)
  }

  private func requestGroupDeletion(_ group: HostGroupRecord) {
    let hostCount = store.hosts.filter { $0.groupID == group.id }.count
    deleteTarget = .group(group, hostCount: hostCount)
  }

  private func deleteSelectedItem() {
    guard let deleteTarget else { return }
    do {
      switch deleteTarget {
      case .workspace(let workspace, _):
        let scopeBelongsToWorkspace: Bool
        switch selectedScope ?? .all {
        case .all:
          scopeBelongsToWorkspace = false
        case .workspace(let id):
          scopeBelongsToWorkspace = id == workspace.id
        case .group(let id):
          scopeBelongsToWorkspace = store.groups.first(where: { $0.id == id })?.workspaceID == workspace.id
        }
        try store.deleteWorkspace(id: workspace.id, expectedVersion: workspace.version)
        if scopeBelongsToWorkspace { selectedScope = .all }
      case .group(let group, _):
        try store.deleteGroup(id: group.id, expectedVersion: group.version)
        if selectedScope == .group(group.id) { selectedScope = .workspace(group.workspaceID) }
      case .host(let host):
        try store.deleteHost(id: host.id)
      }
      self.deleteTarget = nil
    } catch {
      operationError = error.localizedDescription
    }
  }

  private func move(_ host: HostRecord, to workspace: WorkspaceRecord, groupID: String?) {
    do {
      _ = try store.moveHost(
        id: host.id, expectedVersion: host.version, toWorkspaceID: workspace.id, groupID: groupID)
    } catch {
      operationError = error.localizedDescription
    }
  }
}

private enum InventoryScope: Hashable {
  case all
  case workspace(String)
  case group(String)
}

private enum OrganizationSheetKind: Identifiable {
  case createWorkspace
  case renameWorkspace(WorkspaceRecord)
  case createGroup(WorkspaceRecord)
  case renameGroup(HostGroupRecord)

  var id: String {
    switch self {
    case .createWorkspace: "create-workspace"
    case .renameWorkspace(let workspace): "rename-workspace-\(workspace.id)"
    case .createGroup(let workspace): "create-group-\(workspace.id)"
    case .renameGroup(let group): "rename-group-\(group.id)"
    }
  }
}

private enum InventorySheet: Identifiable {
  case connectSsh(HostRecord)
  case launchRdp(HostRecord)
  case addHost(workspaceID: String?, groupID: String?)
  case editHost(HostRecord)
  case organization(OrganizationSheetKind)

  var id: String {
    switch self {
    case .connectSsh(let host): "connect-ssh-\(host.id)"
    case .launchRdp(let host): "launch-rdp-\(host.id)"
    case .addHost: "add-host"
    case .editHost(let host): "edit-host-\(host.id)"
    case .organization(let kind): kind.id
    }
  }
}

private enum DeleteTarget {
  case workspace(WorkspaceRecord, hostCount: Int)
  case group(HostGroupRecord, hostCount: Int)
  case host(HostRecord)

  var title: String {
    switch self {
    case .workspace(let workspace, _): "Delete \(workspace.name)?"
    case .group(let group, _): "Delete \(group.name)?"
    case .host(let host): "Delete \(host.displayName)?"
    }
  }

  var buttonTitle: String {
    switch self {
    case .workspace: "Delete Workspace"
    case .group: "Delete Group"
    case .host: "Delete Host"
    }
  }

  var message: String {
    switch self {
    case .workspace(_, let count):
      "This removes \(count) host(s), groups, profiles, and history from this Mac. Saved credentials are kept. Active sessions or transfers block deletion."
    case .group(_, let count):
      "\(count) host(s) stay in this workspace and become ungrouped."
    case .host:
      "Its connection profiles and history will be removed. Saved credentials are kept."
    }
  }
}
