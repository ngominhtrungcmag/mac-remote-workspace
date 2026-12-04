import AppCore
import SwiftUI
import Observation

/// Explicit Open intent lives only in this process; scene restoration carries only the window key.
@MainActor
@Observable
final class SSHWindowOpenRequests {
  static let shared = SSHWindowOpenRequests()
  private(set) var revision = 0
  @ObservationIgnored private var pending: [String: TaskPinEndpoint?] = [:]

  func request(hostID: String) {
    pending.updateValue(nil, forKey: hostID)
    revision += 1
  }

  func request(pin: TaskPinEndpoint) -> String {
    let windowID = TaskPinWindowID.make(hostID: pin.host.id)
    pending.updateValue(pin, forKey: windowID)
    revision += 1
    return windowID
  }

  static func hostID(for windowID: String) -> String {
    TaskPinWindowID.hostID(for: windowID) ?? windowID
  }

  func consume(hostID windowID: String, hasActiveSession: Bool = false, onRequest: (TaskPinEndpoint?) -> Void = { _ in }) -> Bool {
    guard let endpoint = pending.removeValue(forKey: windowID), !hasActiveSession else { return false }
    onRequest(endpoint)
    return true
  }
}

/// Hosts several independent SSH sessions (one view model, trust flow and PTY per tab) for one host.
/// All tabs stay alive while hidden; closing a tab or the sheet disconnects its session.
struct SSHSessionTabsSheet: View {
  @Environment(\.dismiss) private var dismiss
  private let services: AppServices
  private let host: HostRecord
  private let group: HostGroupRecord?
  private let windowID: String
  @State private var tabs: [Int] = [1]
  @State private var selected = 1
  @State private var nextID = 2
  @State private var running: Set<UUID> = []
  @State private var live: Set<UUID> = []
  @State private var active: Set<UUID> = []
  @State private var endpoints: [UUID: String] = [:]
  @State private var filesModels: [UUID: SFTPBrowserViewModel] = [:]
  @State private var pendingCloseTab: Int?
  @State private var layouts: [Int: SSHPaneLayout] = [:]
  @State private var focused: [Int: UUID] = [:]
  @State private var restoredPanes: Set<UUID> = []
  @State private var pendingClosePane: UUID?
  @State private var autoConnectPane: UUID?
  @State private var autoConnectToken = 0
  @State private var pinnedPanes: [UUID: (id: UUID, endpoint: TaskPinEndpoint)] = [:]
  @State private var restorationFailed = false
  private let canSaveRestoration: Bool
  private let openRequests = SSHWindowOpenRequests.shared

  private static let maxTabs = 8

  init(host: HostRecord, group: HostGroupRecord? = nil, windowID: String? = nil, services: AppServices = .shared) {
    self.services = services
    self.host = host
    self.group = group
    self.windowID = windowID ?? host.id
    // Pinned windows must not overwrite the ordinary host window’s restored layout.
    let layout: SSHSessionPlaceholder?
    if TaskPinWindowID.hostID(for: self.windowID) != nil {
      layout = nil
      canSaveRestoration = false
    } else {
      do {
        layout = try services.makeTabRestoration().load(hostID: host.id)
        canSaveRestoration = true
      } catch {
        layout = Self.store.load().first { $0.hostID == host.id }
        canSaveRestoration = false
        _restorationFailed = State(initialValue: true)
      }
    }
    let count = layout?.tabCount ?? 1
    _tabs = State(initialValue: Array(1...count))
    _selected = State(initialValue: (layout?.selectedTabIndex ?? 0) + 1)
    let panes = Dictionary(uniqueKeysWithValues: (1...count).map { ($0, layout?.paneLayouts[$0 - 1] ?? SSHPaneLayout()) })
    _layouts = State(initialValue: panes)
    _focused = State(initialValue: panes.mapValues { $0.paneIDs[0] })
    _restoredPanes = State(initialValue: Set(panes.values.flatMap(\.paneIDs)))
    _nextID = State(initialValue: count + 1)
  }

  private static let store = SSHSessionRestoreStore(url: SSHSessionRestoreStore.defaultURL)

  var body: some View {
    NavigationStack {
      VStack(spacing: 0) {
        tabBar
        Divider()
        ZStack {
          ForEach(tabs, id: \.self) { id in
            SSHPaneSplitView(layout: layouts[id] ?? SSHPaneLayout()) { pane in
              paneView(tab: id, pane: pane)
            }
            .opacity(id == selected ? 1 : 0)
            .allowsHitTesting(id == selected)
            .accessibilityHidden(id != selected)
          }
        }
      }
      .background(shortcuts)
      .onChange(of: openRequests.revision, initial: true) { _, _ in
        // Consume even when already open: focusing a window must not queue a future connection.
        var pin: TaskPinEndpoint?
        guard openRequests.consume(hostID: windowID, hasActiveSession: !active.isEmpty || !filesModels.isEmpty, onRequest: { pin = $0 }),
              let firstTab = tabs.first, let pane = layouts[firstTab]?.paneIDs.first else { return }
        pinnedPanes[pane] = pin.map { (UUID(), $0) }
        restoredPanes.remove(pane)
        autoConnectPane = pane
        autoConnectToken += 1
        selected = firstTab
      }
      .onChange(of: tabs) { _, _ in saveLayout() }
      .onChange(of: layouts) { _, _ in saveLayout() }
      .onChange(of: selected) { _, _ in saveLayout() }
      .onAppear { saveLayout() }
      .alert(AppLocalization.string("SSH tab restoration unavailable"), isPresented: $restorationFailed) {
        Button(AppLocalization.string("OK"), role: .cancel) {}
      } message: {
        Text(AppLocalization.string("The SSH tab layout could not be restored or saved. Sessions remain disconnected until you connect."))
      }
      .navigationTitle(AppLocalization.format("SSH: %1$@", String(describing: host.displayName)))
      .interactiveDismissDisabled(!live.isEmpty)  // Esc must not silently kill sessions
      .toolbar {
        ToolbarItemGroup {
          PinCurrentTaskButton(hostID: host.id)
            .disabled(running.isEmpty)
          Button(AppLocalization.string("Split Right"), systemImage: "rectangle.split.2x1") { split(.horizontal) }
            .disabled((layouts[selected]?.paneCount ?? 1) >= 4)
            .help(AppLocalization.string("Up to 4 panes per tab"))
          Button(AppLocalization.string("Split Down"), systemImage: "rectangle.split.1x2") { split(.vertical) }
            .disabled((layouts[selected]?.paneCount ?? 1) >= 4)
            .help(AppLocalization.string("Up to 4 panes per tab"))
          Menu {
            Button(AppLocalization.string("Split Right")) { split(.horizontal) }
              .disabled((layouts[selected]?.paneCount ?? 1) >= 4)
            Button(AppLocalization.string("Split Down")) { split(.vertical) }
              .disabled((layouts[selected]?.paneCount ?? 1) >= 4)
            Divider()
            Button(AppLocalization.string("Next Pane")) { focusPane(1) }
              .disabled((layouts[selected]?.paneCount ?? 1) <= 1)
            Button(AppLocalization.string("Previous Pane")) { focusPane(-1) }
              .disabled((layouts[selected]?.paneCount ?? 1) <= 1)
            Divider()
            Button(AppLocalization.string("Close Pane")) { closePane() }
          } label: {
            Label(AppLocalization.string("Pane"), systemImage: "rectangle.split.3x1")
          }
          .accessibilityLabel(AppLocalization.string("Pane"))
          .help(AppLocalization.string("Pane actions"))
        }
      }
      .background(WindowCloseGuard {
        if !live.isEmpty {
          let alert = NSAlert()
          alert.messageText = AppLocalization.string("Close and disconnect?")
          alert.addButton(withTitle: AppLocalization.string("Keep Sessions"))
          alert.addButton(withTitle: AppLocalization.format(
            live.count == 1 ? "Disconnect %1$@ Session and Close" : "Disconnect %1$@ Sessions and Close",
            String(live.count)
          ))
          guard alert.runModal() == .alertSecondButtonReturn else { return false }
        }
        return confirmClosingFiles(in: Array(filesModels.keys))
      })
      .confirmationDialog(
        AppLocalization.string("Close this session?"),
        isPresented: Binding(get: { pendingCloseTab != nil }, set: { if !$0 { pendingCloseTab = nil } })
      ) {
        Button(AppLocalization.string("Disconnect and Close Tab"), role: .destructive) {
          if let id = pendingCloseTab { removeTab(id) }
          pendingCloseTab = nil
        }
        Button(AppLocalization.string("Keep Session"), role: .cancel) { pendingCloseTab = nil }
      } message: {
        Text(AppLocalization.string("The running SSH session in this tab will end."))
      }
      .confirmationDialog(AppLocalization.string("Close this pane?"), isPresented: Binding(
        get: { pendingClosePane != nil }, set: { if !$0 { pendingClosePane = nil } }
      )) {
        Button(AppLocalization.string("Disconnect and Close Pane"), role: .destructive) {
          if let pane = pendingClosePane { removePane(pane) }
          pendingClosePane = nil
        }
        Button(AppLocalization.string("Keep Session"), role: .cancel) { pendingClosePane = nil }
      } message: {
        Text(AppLocalization.string("The running SSH session in this pane will end."))
      }
    }
  }

  /// Hidden buttons carrying the tab shortcuts (⌘T, ⌘W, ⌘⇧[, ⌘⇧]).
  private var shortcuts: some View {
    ZStack {
      Button(AppLocalization.string("Split Right")) { split(.horizontal) }.keyboardShortcut("d", modifiers: .command)
      Button(AppLocalization.string("Split Down")) { split(.vertical) }.keyboardShortcut("d", modifiers: [.command, .shift])
      Button(AppLocalization.string("Close Pane")) { closePane() }.keyboardShortcut("w", modifiers: [.command, .shift])
      Button(AppLocalization.string("Next Pane")) { focusPane(1) }.keyboardShortcut("]", modifiers: [.command, .option])
      Button(AppLocalization.string("Previous Pane")) { focusPane(-1) }.keyboardShortcut("[", modifiers: [.command, .option])
      Button(AppLocalization.string("New Tab")) { newTab() }.keyboardShortcut("t", modifiers: .command)
      Button(AppLocalization.string("Close Tab")) { closeTab(selected) }.keyboardShortcut("w", modifiers: .command)
      Button(AppLocalization.string("Previous Tab")) { switchTab(-1) }.keyboardShortcut("[", modifiers: [.command, .shift])
      Button(AppLocalization.string("Next Tab")) { switchTab(1) }.keyboardShortcut("]", modifiers: [.command, .shift])
    }
    .opacity(0)
    .allowsHitTesting(false)
    .accessibilityHidden(true)
  }

  private var tabBar: some View {
    ScrollView(.horizontal) {
    HStack(spacing: 4) {
      ForEach(Array(tabs.enumerated()), id: \.element) { index, id in
        let isRunning = focused[id].map { running.contains($0) } ?? false
        let address = focused[id].flatMap { pinnedPanes[$0]?.endpoint.host.address } ?? host.address
        let endpoint = focused[id].flatMap { endpoints[$0] } ?? address
        HStack(spacing: 6) {
          Button { selected = id } label: {
            HStack(spacing: 6) {
              Image(systemName: isRunning ? "circle.fill" : "circle")
                .font(.caption2)
                .foregroundStyle(isRunning ? Color(nsColor: .systemGreen) : Color.secondary)
              Text(endpoint)
              Text(isRunning ? AppLocalization.string("Connected") : AppLocalization.string("Not connected"))
                .font(.caption)
                .foregroundStyle(.secondary)
            }
            .contentShape(Rectangle())
          }
          .buttonStyle(.plain)
          .accessibilityLabel(AppLocalization.format(
            "Session %1$@, %2$@, %3$@",
            String(index + 1),
            endpoint,
            AppLocalization.string(isRunning ? "connected" : "not connected")
          ))
          .accessibilityAddTraits(id == selected ? .isSelected : [])
          Button(AppLocalization.string("Close session"), systemImage: "xmark") { closeTab(id) }
            .labelStyle(.iconOnly)
            .buttonStyle(.plain)
            .help(AppLocalization.string("Close session (\u{2318}W)"))
            .accessibilityLabel(AppLocalization.format("Close session %1$@", String(describing: index + 1)))
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 5)
        .background(id == selected ? Color.accentColor.opacity(0.25) : Color.clear, in: RoundedRectangle(cornerRadius: 6))
        .contentShape(RoundedRectangle(cornerRadius: 6))
      }
      Button(AppLocalization.string("New session"), systemImage: "plus", action: newTab)
        .labelStyle(.iconOnly)
        .disabled(tabs.count >= Self.maxTabs)
        .help(AppLocalization.string("New SSH session tab (\u{2318}T)"))
        .accessibilityLabel(AppLocalization.string("New SSH session tab"))
      Spacer()
    }
    .padding(8)
    }
    .fixedSize(horizontal: false, vertical: true)
    .background(.bar)
  }

  private func paneView(tab: Int, pane: UUID) -> some View {
    let ids = layouts[tab]?.paneIDs ?? [pane]
    let isFocused = selected == tab && focused[tab] == pane
    let pinned = pinnedPanes[pane]
    let paneHost = pinned?.endpoint.host ?? host
    return SSHSessionSheet(
      host: paneHost, group: group, embedded: true, isFocused: isFocused,
      connectOnOpenToken: pane == autoConnectPane ? autoConnectToken : 0,
      pinnedSettings: pinned?.endpoint.settings,
      onEndpointChange: { endpoints[pane] = $0 },
      onRequestPaneFocus: {
        if selected == tab && !restoredPanes.contains(pane) { focused[tab] = pane }
      },
      onFilesChange: { filesModels[pane] = $0 },
      transferQueue: AppLifecycle.shared.transferQueue,
      onLiveChange: { if $0 { live.insert(pane) } else { live.remove(pane) } },
      onActiveChange: { if $0 { active.insert(pane) } else { active.remove(pane) } },
      onRunningChange: { if $0 { running.insert(pane) } else { running.remove(pane) } },
      credentialRepositoryProvider: { try services.openHostRepository() },
      snippetRepositoryProvider: { try services.openHostRepository() }
    )
    .id(pinned?.id ?? pane)
    .allowsHitTesting(!restoredPanes.contains(pane))
    .accessibilityHidden(restoredPanes.contains(pane))
    .overlay {
      if restoredPanes.contains(pane) {
        VStack(spacing: 12) {
          Image(systemName: "bolt.horizontal.circle").font(.largeTitle).foregroundStyle(.secondary)
          Text(AppLocalization.string("Restored session — disconnected")).foregroundStyle(.secondary)
          Button(AppLocalization.string("Reconnect")) {
            focused[tab] = pane
            restoredPanes.remove(pane)
            autoConnectPane = pane
            autoConnectToken += 1
          }.buttonStyle(WorkspacePrimaryButtonStyle())
        }.frame(maxWidth: .infinity, maxHeight: .infinity).background(.background)
      }
    }
    .clipped()
    .overlay {
      if isFocused {
        RoundedRectangle(cornerRadius: 6)
          .strokeBorder(Color(nsColor: .keyboardFocusIndicatorColor), lineWidth: 2)
          .allowsHitTesting(false)
      }
    }
    .simultaneousGesture(TapGesture().onEnded { focused[tab] = pane })
    .accessibilityElement(children: .contain)
    .accessibilityLabel(Self.paneAccessibilityLabel(
      index: (ids.firstIndex(of: pane) ?? 0) + 1, count: ids.count,
      endpoint: endpoints[pane] ?? paneHost.address, isFocused: isFocused
    ))
  }

  static func paneAccessibilityLabel(index: Int, count: Int, endpoint: String, isFocused: Bool, locale: Locale? = nil) -> String {
    AppLocalization.format(
      isFocused ? "Focused SSH pane %1$@ of %2$@, %3$@" : "SSH pane %1$@ of %2$@, %3$@",
      String(index), String(count), endpoint, locale: locale
    )
  }

  private func split(_ orientation: SSHPaneLayout.Orientation) {
    guard let pane = focused[selected], let added = layouts[selected]?.split(pane, orientation: orientation) else { return }
    focused[selected] = added
  }

  private func focusPane(_ offset: Int) {
    guard let pane = focused[selected] else { return }
    focused[selected] = layouts[selected]?.adjacent(to: pane, offset: offset)
  }

  private func closePane() {
    guard let pane = focused[selected] else { return }
    if live.contains(pane) { pendingClosePane = pane } else { removePane(pane) }
  }

  private func removePane(_ pane: UUID) {
    guard let tab = tabs.first(where: { layouts[$0]?.paneIDs.contains(pane) == true }) else { return }
    guard layouts[tab]?.paneCount != 1 else { return removeTab(tab) }
    guard confirmClosingFiles(in: [pane]) else { return }
    focused[tab] = layouts[tab]?.close(pane)
    clearPane(pane)
  }

  private func clearPane(_ pane: UUID) {
    running.remove(pane); live.remove(pane); active.remove(pane)
    endpoints.removeValue(forKey: pane); restoredPanes.remove(pane)
    filesModels.removeValue(forKey: pane)
    pinnedPanes.removeValue(forKey: pane)
    if autoConnectPane == pane { autoConnectPane = nil }
  }

  private func saveLayout() {
    guard canSaveRestoration else { return }
    do {
      try services.makeTabRestoration().save(SSHSessionPlaceholder(
        hostID: host.id, tabCount: tabs.count, selectedTabIndex: tabs.firstIndex(of: selected) ?? 0,
        paneLayouts: tabs.compactMap { layouts[$0] }))
    } catch {
      restorationFailed = true
    }
  }

  private func newTab() {
    guard tabs.count < Self.maxTabs else { return }
    let layout = SSHPaneLayout()
    layouts[nextID] = layout
    focused[nextID] = layout.paneIDs[0]
    tabs.append(nextID)
    selected = nextID
    nextID += 1
  }

  private func switchTab(_ delta: Int) {
    guard let i = tabs.firstIndex(of: selected) else { return }
    selected = tabs[(i + delta + tabs.count) % tabs.count]
  }

  private func closeTab(_ id: Int) {
    if !(Set(layouts[id]?.paneIDs ?? []).intersection(live)).isEmpty { pendingCloseTab = id } else { removeTab(id) }
  }

  private func removeTab(_ id: Int) {
    let panes = layouts[id]?.paneIDs ?? []
    guard confirmClosingFiles(in: panes) else { return }
    guard tabs.count > 1 else { return dismiss() }  // last tab closes the window
    guard let i = tabs.firstIndex(of: id) else { return }
    tabs.remove(at: i)  // removal triggers onDisappear -> disconnect
    for pane in panes { clearPane(pane) }
    layouts.removeValue(forKey: id)
    focused.removeValue(forKey: id)
    if selected == id { selected = tabs[min(i, tabs.count - 1)] }
  }

  private func confirmClosingFiles(in panes: [UUID]) -> Bool {
    let models = panes.compactMap { filesModels[$0] }
    return models.isEmpty || SFTPBrowserSheet.confirmClosing(models: models, transferQueue: AppLifecycle.shared.transferQueue)
  }
}

#if DEBUG
// Previews and restored windows have no explicit Open authorization.
#Preview("SSHSessionTabsSheet") {
  SSHSessionTabsSheet(host: PreviewFixtures.host).frame(width: 1000, height: 650)
}
#endif
