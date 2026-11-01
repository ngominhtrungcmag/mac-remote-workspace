import AppCore
import SwiftUI

@main
struct MacRemoteWorkspaceApp: App {
  @NSApplicationDelegateAdaptor(AppDelegate.self) private var appDelegate
  @StateObject private var store = WorkspaceStore()

  var body: some Scene {
    WindowGroup("Mac Remote Workspace") {
      WorkspaceShellView(store: store)
        .frame(minWidth: 780, minHeight: 480)
    }
    .defaultSize(width: 1100, height: 700)
    .commands {
      SidebarCommands()
      WorkspaceCommands()
    }

    // SSH sessions open in their own movable/resizable window instead of a sheet.
    WindowGroup("SSH Session", for: String.self) { $hostID in
      if let host = store.hosts.first(where: { $0.id == hostID }) {
        SSHSessionTabsSheet(
          host: host,
          group: host.groupID.flatMap { id in store.groups.first(where: { $0.id == id }) }
        )
        .navigationTitle("SSH: \(host.displayName)")
      }
    }
    .defaultSize(width: 1000, height: 720)

    Settings {
      NativeSettingsView()
    }
  }
}

private struct WorkspaceShellView: View {
  @ObservedObject var store: WorkspaceStore
  @ObservedObject private var transferQueue = AppLifecycle.shared.transferQueue
  @State private var selection: ShellDestination = .inventory(.all)
  @State private var showPalette = false
  @State private var paletteQuery = ""
  @Environment(\.openWindow) private var openWindow

  // Sheets and alerts managed at shell level
  @State private var activeSheet: InventorySheet?
  @State private var deleteTarget: DeleteTarget?
  @State private var operationError: String?

  /// Binding allowing ⌘1-4 commands and external focus to read/set destination
  private var appDestinationBinding: Binding<AppDestination> {
    Binding(
      get: { selection.appDestination },
      set: { destination in
        switch destination {
        case .hosts:
          selection = .inventory(.all)
        case .transfers:
          selection = .security(.transfers)
        case .credentials:
          selection = .security(.credentials)
        case .knownHosts:
          selection = .security(.knownHosts)
        }
      }
    )
  }

  private var optionalSelection: Binding<ShellDestination?> {
    Binding(
      get: { selection },
      set: { if let dest = $0 { selection = dest } }
    )
  }

  var body: some View {
    NavigationSplitView {
      sidebarList
        .listStyle(.sidebar)
        .labelStyle(SidebarIconLabelStyle())
        .navigationTitle("Mac Remote Workspace")
        .navigationSplitViewColumnWidth(min: 200, ideal: 240, max: 320)
    } detail: {
      detailContent
    }
    .focusedSceneValue(\.workspaceDestination, appDestinationBinding)
    .onReceive(NotificationCenter.default.publisher(for: .openCredentialsVault)) { _ in
      selection = .security(.credentials)
    }
    .focusedSceneValue(\.commandPalette, $showPalette)
    .focusedSceneValue(\.activeSheet, $activeSheet)
    .sheet(isPresented: $showPalette) {
      VStack(alignment: .leading, spacing: 12) {
        Text("Switch workspace").font(.headline)
        TextField("Search workspaces", text: $paletteQuery)
        List {
          Button("All Hosts") { selection = .inventory(.all); showPalette = false }
          ForEach(store.workspaces.filter { paletteQuery.isEmpty || $0.name.localizedCaseInsensitiveContains(paletteQuery) }) { workspace in
            Button(workspace.name) { selection = .inventory(.workspace(workspace.id)); showPalette = false }
          }
        }
        Button("Close") { showPalette = false }.keyboardShortcut(.cancelAction)
      }
      .padding()
      .frame(width: 420, height: 360)
      .onDisappear { paletteQuery = "" }
    }
    .sheet(item: $activeSheet, content: sheetContent)
    .onChange(of: activeSheet?.id) { _, _ in openSshWindowIfNeeded(activeSheet) }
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
    .onChange(of: store.workspaces) { _, _ in
      validateSelectionAfterStoreChange()
    }
    .onChange(of: store.groups) { _, _ in
      validateSelectionAfterStoreChange()
    }
  }

  // MARK: - Sidebar

  private var sidebarList: some View {
    List(selection: optionalSelection) {
      Section("Workspace") {
        NavigationLink(value: ShellDestination.inventory(.all)) {
          scopeRow("All Hosts", symbol: "server.rack", count: store.hosts.count)
        }
        .accessibilityLabel("All Hosts, \(store.hosts.count) hosts")

        NavigationLink(value: ShellDestination.security(.transfers)) {
          Label(AppDestination.transfers.title, systemImage: AppDestination.transfers.symbolName)
        }
        .accessibilityLabel(AppDestination.transfers.title)
      }

      if !store.workspaces.isEmpty {
        Section("Workspaces") {
          ForEach(store.workspaces) { workspace in
            let hostCount = store.hosts.filter { $0.workspaceID == workspace.id }.count
            NavigationLink(value: ShellDestination.inventory(.workspace(workspace.id))) {
              scopeRow(
                workspace.name,
                symbol: "folder",
                count: hostCount
              )
            }
            .accessibilityLabel("Workspace \(workspace.name), \(hostCount) hosts")
            .contextMenu {
              Button("New Group") { activeSheet = .organization(.createGroup(workspace)) }
              Button("Rename Workspace") { activeSheet = .organization(.renameWorkspace(workspace)) }
              Button("Delete Workspace", role: .destructive) { requestWorkspaceDeletion(workspace) }
            }

            ForEach(groups(in: workspace.id)) { group in
              let groupHostCount = store.hosts.filter { $0.groupID == group.id }.count
              NavigationLink(value: ShellDestination.inventory(.group(group.id))) {
                scopeRow(
                  group.name,
                  symbol: "folder.fill",
                  count: groupHostCount
                )
                .padding(.leading, 12)
              }
              .accessibilityLabel("Group \(group.name), \(groupHostCount) hosts")
              .contextMenu {
                Button("Rename Group") { activeSheet = .organization(.renameGroup(group)) }
                Button("Delete Group", role: .destructive) { requestGroupDeletion(group) }
              }
            }
          }
        }
      }

      Section("Security") {
        NavigationLink(value: ShellDestination.security(.credentials)) {
          Label(AppDestination.credentials.title, systemImage: AppDestination.credentials.symbolName)
        }
        .accessibilityLabel(AppDestination.credentials.title)

        NavigationLink(value: ShellDestination.security(.knownHosts)) {
          Label(AppDestination.knownHosts.title, systemImage: AppDestination.knownHosts.symbolName)
        }
        .accessibilityLabel(AppDestination.knownHosts.title)
      }
    }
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

  // MARK: - Detail Content

  @ViewBuilder
  private var detailContent: some View {
    switch selection {
    case .inventory(let scope):
      NativeInventoryView(
        store: store,
        selectedScope: scope,
        activeSheet: $activeSheet,
        deleteTarget: $deleteTarget,
        operationError: $operationError
      )
    case .security(let destination):
      if destination == .credentials {
        CredentialVaultView()
          .navigationTitle(destination.title)
      } else if destination == .knownHosts {
        KnownHostsVaultView()
          .navigationTitle(destination.title)
      } else if destination == .transfers {
        TransfersQueueView(queue: transferQueue)
      } else {
        VStack(spacing: 12) {
          Image(systemName: destination.symbolName)
            .font(.system(size: 40))
            .foregroundStyle(.secondary)
            .accessibilityHidden(true)

          Text(destination.emptyState.title)
            .font(.title2.weight(.semibold))
            .accessibilityAddTraits(.isHeader)

          Text(destination.emptyState.message)
            .foregroundStyle(.secondary)
            .multilineTextAlignment(.center)
            .frame(maxWidth: 420)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .navigationTitle(destination.title)
        .navigationSubtitle("")
      }
    }
  }

  // MARK: - Stale Selection Handling

  private func validateSelectionAfterStoreChange() {
    switch selection {
    case .inventory(let scope):
      switch scope {
      case .all:
        break
      case .workspace(let id):
        if !store.workspaces.contains(where: { $0.id == id }) {
          selection = .inventory(.all)
        }
      case .group(let id):
        if let group = store.groups.first(where: { $0.id == id }) {
          if !store.workspaces.contains(where: { $0.id == group.workspaceID }) {
            selection = .inventory(.all)
          }
        } else {
          selection = .inventory(.all)
        }
      }
    case .security:
      break
    }
  }

  // MARK: - Deletion & CRUD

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
        if case .inventory(let scope) = selection {
          switch scope {
          case .all:
            scopeBelongsToWorkspace = false
          case .workspace(let id):
            scopeBelongsToWorkspace = id == workspace.id
          case .group(let id):
            scopeBelongsToWorkspace = store.groups.first(where: { $0.id == id })?.workspaceID == workspace.id
          }
        } else {
          scopeBelongsToWorkspace = false
        }

        try store.deleteWorkspace(id: workspace.id, expectedVersion: workspace.version)
        if scopeBelongsToWorkspace {
          selection = .inventory(.all)
        }
      case .group(let group, _):
        try store.deleteGroup(id: group.id, expectedVersion: group.version)
        if case .inventory(.group(let gid)) = selection, gid == group.id {
          selection = .inventory(.workspace(group.workspaceID))
        }
      case .host(let host):
        try store.deleteHost(id: host.id)
      }
      self.deleteTarget = nil
    } catch {
      operationError = error.localizedDescription
    }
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

  // MARK: - Sheets

  private func openSshWindowIfNeeded(_ sheet: InventorySheet?) {
    guard case .connectSsh(let host) = sheet else { return }
    activeSheet = nil
    openWindow(value: host.id)
  }

  @ViewBuilder
  private func sheetContent(for sheet: InventorySheet) -> some View {
    switch sheet {
    case .connectSsh(let host):
      SSHSessionTabsSheet(
        host: host,
        group: host.groupID.flatMap { id in store.groups.first(where: { $0.id == id }) }
      )
    case .launchRdp(let host):
      RdpLaunchSheet(host: host)
    case .serialConsole:
      SerialConsoleSheet()
    case .hostMetrics(let host):
      HostMetricsSheet(host: host)
    case .browseSftp(let host):
      SFTPBrowserSheet(host: host, transferQueue: transferQueue)
    case .addHost(let workspaceID, let groupID):
      HostEditorSheet(
        host: nil,
        workspaces: store.workspaces,
        groups: store.groups,
        preferredWorkspaceID: workspaceID,
        preferredGroupID: groupID
      ) { draft in
        try store.createHost(draft)
      }
    case .editHost(let host):
      HostEditorSheet(
        host: host,
        workspaces: store.workspaces,
        groups: store.groups,
        preferredWorkspaceID: nil,
        preferredGroupID: nil
      ) { draft in
        try store.updateHost(id: host.id, expectedVersion: host.version, draft: draft)
      }
    case .organization(let kind):
      organizationSheet(for: kind)
    case .importExport(let tab):
      InventoryImportExportSheet(store: store, initialTab: tab)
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
}

// MARK: - Focus & Commands

private struct WorkspaceDestinationKey: FocusedValueKey {
  typealias Value = Binding<AppDestination>
}

private struct CommandPaletteKey: FocusedValueKey {
  typealias Value = Binding<Bool>
}

private struct ActiveSheetKey: FocusedValueKey {
  typealias Value = Binding<InventorySheet?>
}

private extension FocusedValues {
  var commandPalette: Binding<Bool>? {
    get { self[CommandPaletteKey.self] }
    set { self[CommandPaletteKey.self] = newValue }
  }

  var activeSheet: Binding<InventorySheet?>? {
    get { self[ActiveSheetKey.self] }
    set { self[ActiveSheetKey.self] = newValue }
  }

  var workspaceDestination: Binding<AppDestination>? {
    get { self[WorkspaceDestinationKey.self] }
    set { self[WorkspaceDestinationKey.self] = newValue }
  }
}

private struct WorkspaceCommands: Commands {
  @FocusedValue(\.workspaceDestination) private var destination: Binding<AppDestination>?
  @FocusedValue(\.commandPalette) private var commandPalette: Binding<Bool>?
  @FocusedValue(\.activeSheet) private var activeSheet: Binding<InventorySheet?>?

  var body: some Commands {
    CommandGroup(replacing: .importExport) {
      Button("Import Inventory…") {
        activeSheet?.wrappedValue = .importExport(.importTab)
      }
      .disabled(activeSheet == nil)

      Button("Export Inventory…") {
        activeSheet?.wrappedValue = .importExport(.export)
      }
      .disabled(activeSheet == nil)
    }

    CommandMenu("Navigate") {
      Button("Command Palette…") { commandPalette?.wrappedValue = true }
        .keyboardShortcut("k", modifiers: .command)
        .disabled(commandPalette == nil)
      Divider()
      ForEach(AppDestination.allCases) { item in
        Button(item.title) {
          destination?.wrappedValue = item
        }
        .keyboardShortcut(KeyEquivalent(item.keyboardShortcut), modifiers: .command)
      }
    }

    CommandGroup(replacing: .help) {
      Button("Export Diagnostics Report…") {
        exportDiagnostics()
      }
    }
  }

  private func exportDiagnostics() {
    let report = RedactedLogger.generateDiagnosticsReport(repository: nil)
    let savePanel = NSSavePanel()
    savePanel.canCreateDirectories = true
    savePanel.title = "Save Diagnostics Report"
    savePanel.nameFieldStringValue = "mrw-diagnostics-\(Date().formatted(.iso8601.year().month().day())).md"
    savePanel.allowedContentTypes = [.plainText]
    if savePanel.runModal() == .OK, let targetURL = savePanel.url {
      try? report.write(to: targetURL, atomically: true, encoding: .utf8)
    }
  }
}

/// Sidebar rows: fixed-width, medium-scale icons so titles align (Homebrew-style).
private struct SidebarIconLabelStyle: LabelStyle {
  func makeBody(configuration: Configuration) -> some View {
    HStack(spacing: 8) {
      configuration.icon
        .imageScale(.medium)
        .frame(width: 20)
      configuration.title
    }
  }
}
