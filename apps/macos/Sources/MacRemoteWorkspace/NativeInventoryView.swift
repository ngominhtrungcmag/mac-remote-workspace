import AppCore
import SwiftUI

/// Main native inventory view for Mac Remote Workspace.
/// Contains the searchable, selectable table and the collapsible host detail inspector.
/// Scope and destination are owned by the shell sidebar.
struct NativeInventoryView: View {
  @ObservedObject var store: WorkspaceStore
  let selectedScope: InventoryScope

  @Binding var activeSheet: InventorySheet?
  @Binding var deleteTarget: DeleteTarget?
  @Binding var operationError: String?

  @State private var selectedHostID: String?
  @State private var searchText: String = ""
  @State private var isInspectorPresented: Bool = true

  private var selectedWorkspace: WorkspaceRecord? {
    switch selectedScope {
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

  private var scopedHosts: [HostRecord] {
    switch selectedScope {
    case .all:
      return store.hosts
    case .workspace(let id):
      return store.hosts.filter { $0.workspaceID == id }
    case .group(let id):
      return store.hosts.filter { $0.groupID == id }
    }
  }

  private var visibleHosts: [HostRecord] {
    let trimmed = searchText.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !trimmed.isEmpty else { return scopedHosts }
    return scopedHosts.filter { host in
      let workspaceName = store.workspaces.first(where: { $0.id == host.workspaceID })?.name ?? ""
      let groupName = host.groupID.flatMap { gid in store.groups.first(where: { $0.id == gid })?.name } ?? ""

      return host.displayName.localizedCaseInsensitiveContains(trimmed)
        || host.address.localizedCaseInsensitiveContains(trimmed)
        || host.environment.title.localizedCaseInsensitiveContains(trimmed)
        || workspaceName.localizedCaseInsensitiveContains(trimmed)
        || groupName.localizedCaseInsensitiveContains(trimmed)
    }
  }

  /// Selected host strictly derived from visibleHosts so filtered-out/deleted hosts are never actionable
  private var selectedHost: HostRecord? {
    guard let selectedHostID else { return nil }
    return visibleHosts.first(where: { $0.id == selectedHostID })
  }

  private var scopeTitle: String {
    switch selectedScope {
    case .all:
      return "All Hosts"
    case .workspace(let id):
      return store.workspaces.first(where: { $0.id == id })?.name ?? "Workspace"
    case .group(let id):
      return store.groups.first(where: { $0.id == id })?.name ?? "Group"
    }
  }

  private var scopeSubtitle: String {
    let count = visibleHosts.count
    let countStr = "\(count) host\(count == 1 ? "" : "s")"
    let trimmed = searchText.trimmingCharacters(in: .whitespacesAndNewlines)
    if !trimmed.isEmpty {
      return "\(countStr) matching \"\(trimmed)\""
    }
    return countStr
  }

  var body: some View {
    Group {
      if let storageError = store.storageError {
        unavailableState(storageError)
      } else {
        HSplitView {
          inventoryMainContent
            .frame(minWidth: 380, maxWidth: .infinity, maxHeight: .infinity)

          if isInspectorPresented, let host = selectedHost {
            HostDetailInspectorView(
              host: host,
              workspaces: store.workspaces,
              groups: store.groups,
              onConnectSSH: { activeSheet = .connectSsh($0) },
              onLaunchRDP: { activeSheet = .launchRdp($0) },
              onBrowseSFTP: { activeSheet = .browseSftp($0) },
              onEdit: { activeSheet = .editHost($0) },
              onMove: { move($0, to: $1, groupID: $2) },
              onDelete: { deleteTarget = .host($0) }
            )
          }
        }
      }
    }
    .navigationTitle(scopeTitle)
    .navigationSubtitle(scopeSubtitle)
    .searchable(
      text: $searchText,
      placement: .toolbar,
      prompt: "Search Hosts"
    )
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
      ToolbarItem {
        Button {
          activeSheet = .serialConsole
        } label: {
          Label("Serial Console", systemImage: "cable.connector")
        }
      }
      ToolbarItem {
        Menu {
          Button {
            activeSheet = .importExport(.importTab)
          } label: {
            Label("Import Inventory…", systemImage: "tray.and.arrow.down")
          }
          Button {
            activeSheet = .importExport(.export)
          } label: {
            Label("Export Inventory…", systemImage: "square.and.arrow.up")
          }
        } label: {
          Label("Import or Export Inventory", systemImage: "arrow.up.arrow.down")
        }
        .accessibilityLabel("Import or Export Inventory")
      }
      ToolbarItem {
        Button {
          isInspectorPresented.toggle()
        } label: {
          Label(isInspectorPresented ? "Hide Inspector" : "Show Inspector", systemImage: "sidebar.right")
        }
        .help("Toggle host inspector")
        .disabled(selectedHost == nil && isInspectorPresented)
      }
    }
    .onChange(of: visibleHosts.map(\.id)) { _, _ in
      clearStaleSelection()
    }
    .onAppear {
      clearStaleSelection()
    }
  }

  /// Explicitly clears stale or hidden selection to nil rather than auto-selecting another item
  private func clearStaleSelection() {
    guard let currentID = selectedHostID else { return }
    if !visibleHosts.contains(where: { $0.id == currentID }) {
      selectedHostID = nil
    }
  }

  private var inventoryMainContent: some View {
    VStack(spacing: 0) {
      if store.hosts.isEmpty {
        emptyAllHostsState
      } else if scopedHosts.isEmpty {
        emptyScopeState
      } else if visibleHosts.isEmpty {
        noSearchResultsState
      } else {
        hostTable
      }
    }
  }

  private var hostTable: some View {
    Table(visibleHosts, selection: $selectedHostID) {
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
        let isProduction = host.environment == .production
        let isSelected = selectedHostID == host.id
        Text(host.environment.title)
          .font(.caption.weight(.semibold))
          .padding(.horizontal, 8)
          .padding(.vertical, 3)
          .background(
            Capsule()
              .fill(
                isSelected
                  ? (isProduction ? Color.white : Color.white.opacity(0.2))
                  : (isProduction ? Color.red.opacity(0.18) : Color.primary.opacity(0.08))
              )
          )
          .foregroundStyle(
            isSelected
              ? (isProduction ? Color.red : Color.white)
              : (isProduction ? Color.red : Color.secondary)
          )
      }
    }
    .tableStyle(.inset(alternatesRowBackgrounds: false))
    .contextMenu(forSelectionType: HostRecord.ID.self) { selection in
      if let hostID = selection.first, let host = visibleHosts.first(where: { $0.id == hostID }) {
        Button {
          activeSheet = .connectSsh(host)
        } label: {
          Label("Connect SSH", systemImage: "terminal")
        }

        Button {
          activeSheet = .launchRdp(host)
        } label: {
          Label("Open in Windows App", systemImage: "arrow.up.forward.app")
        }

        Divider()

        Button {
          activeSheet = .editHost(host)
        } label: {
          Label("Edit…", systemImage: "pencil")
        }

        moveContextMenu(for: host)

        Divider()

        Button(role: .destructive) {
          deleteTarget = .host(host)
        } label: {
          Label("Delete…", systemImage: "trash")
        }
      }
    } primaryAction: { selection in
      if let hostID = selection.first, let host = visibleHosts.first(where: { $0.id == hostID }) {
        activeSheet = .connectSsh(host)
      }
    }
  }

  private var emptyAllHostsState: some View {
    VStack(spacing: 12) {
      Image(systemName: "server.rack")
        .font(.system(size: 40))
        .foregroundStyle(.secondary)
        .accessibilityHidden(true)
      Text("No saved hosts")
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

  private var emptyScopeState: some View {
    VStack(spacing: 12) {
      Image(systemName: "folder")
        .font(.system(size: 40))
        .foregroundStyle(.secondary)
        .accessibilityHidden(true)
      Text("No hosts in \(scopeTitle)")
        .font(.title2.weight(.semibold))
        .accessibilityAddTraits(.isHeader)
      Text("Move hosts into this \(selectedGroup != nil ? "group" : "workspace") or create a new host.")
        .foregroundStyle(.secondary)
        .multilineTextAlignment(.center)
      Button("Add Host", action: addHost)
        .buttonStyle(.borderedProminent)
    }
    .frame(maxWidth: .infinity, maxHeight: .infinity)
  }

  private var noSearchResultsState: some View {
    VStack(spacing: 12) {
      Image(systemName: "magnifyingglass")
        .font(.system(size: 40))
        .foregroundStyle(.secondary)
        .accessibilityHidden(true)
      Text("No matching hosts")
        .font(.title2.weight(.semibold))
        .accessibilityAddTraits(.isHeader)
      Text("No hosts in \(scopeTitle) match \"\(searchText)\". Check the spelling or clear the filter.")
        .foregroundStyle(.secondary)
        .multilineTextAlignment(.center)
      Button("Clear Search") {
        searchText = ""
      }
      .buttonStyle(.bordered)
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

  private func moveContextMenu(for host: HostRecord) -> some View {
    Menu {
      ForEach(store.workspaces) { workspace in
        Menu(workspace.name) {
          Button("Ungrouped") {
            move(host, to: workspace, groupID: nil)
          }
          .disabled(host.workspaceID == workspace.id && host.groupID == nil)

          let workspaceGroups = store.groups.filter { $0.workspaceID == workspace.id }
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
      Label("Move…", systemImage: "folder")
    }
    .disabled(store.workspaces.isEmpty)
  }

  private func addHost() {
    let workspace = selectedWorkspace ?? (store.workspaces.count == 1 ? store.workspaces.first : nil)
    activeSheet = .addHost(workspaceID: workspace?.id, groupID: selectedGroup?.id)
  }

  private func requestWorkspaceDeletion(_ workspace: WorkspaceRecord) {
    let hostCount = store.hosts.filter { $0.workspaceID == workspace.id }.count
    deleteTarget = .workspace(workspace, hostCount: hostCount)
  }

  private func requestGroupDeletion(_ group: HostGroupRecord) {
    let hostCount = store.hosts.filter { $0.groupID == group.id }.count
    deleteTarget = .group(group, hostCount: hostCount)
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
