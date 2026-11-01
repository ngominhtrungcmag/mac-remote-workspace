import AppCore
import SwiftUI

/// Hosts several independent SSH sessions (one view model, trust flow and PTY per tab) for one host.
/// All tabs stay alive while hidden; closing a tab or the sheet disconnects its session.
struct SSHSessionTabsSheet: View {
  @Environment(\.dismiss) private var dismiss
  private let host: HostRecord
  private let group: HostGroupRecord?
  @State private var tabs: [Int] = [1]
  @State private var selected = 1
  @State private var nextID = 2
  @State private var running: Set<Int> = []
  @State private var pendingCloseTab: Int?
  @State private var confirmCloseSheet = false

  private static let maxTabs = 8

  init(host: HostRecord, group: HostGroupRecord? = nil) {
    self.host = host
    self.group = group
    // Restored tabs are placeholders only: unconnected, no command replay (US-014).
    let count = Self.store.tabCount(forHost: host.id)
    _tabs = State(initialValue: Array(1...count))
    _selected = State(initialValue: 1)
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
            SSHSessionSheet(host: host, group: group, embedded: true) { isRunning in
              if isRunning { running.insert(id) } else { running.remove(id) }
            }
            .opacity(id == selected ? 1 : 0)
            .allowsHitTesting(id == selected)
            .accessibilityHidden(id != selected)
          }
        }
      }
      .background(shortcuts)
      .onChange(of: tabs) { _, new in Self.store.save(hostID: host.id, tabCount: new.count) }
      .navigationTitle("SSH: \(host.displayName)")
      .interactiveDismissDisabled(!running.isEmpty)  // Esc must not silently kill sessions
      .toolbar {
        ToolbarItem(placement: .principal) { EnvironmentBadge(environment: host.environment) }
        ToolbarItem(placement: .primaryAction) {
          Button("Close") {
            if running.isEmpty { dismiss() } else { confirmCloseSheet = true }
          }
        }
      }
      .confirmationDialog("Close and disconnect?", isPresented: $confirmCloseSheet) {
        Button("Disconnect \(running.count) Session\(running.count == 1 ? "" : "s") and Close", role: .destructive) { dismiss() }
        Button("Keep Sessions", role: .cancel) {}
      }
      .confirmationDialog(
        "Close this session?",
        isPresented: Binding(get: { pendingCloseTab != nil }, set: { if !$0 { pendingCloseTab = nil } })
      ) {
        Button("Disconnect and Close Tab", role: .destructive) {
          if let id = pendingCloseTab { removeTab(id) }
          pendingCloseTab = nil
        }
        Button("Keep Session", role: .cancel) { pendingCloseTab = nil }
      } message: {
        Text("The running SSH session in this tab will end.")
      }
    }
  }

  /// Hidden buttons carrying the tab shortcuts (⌘T, ⌘W, ⌘⇧[, ⌘⇧]).
  private var shortcuts: some View {
    ZStack {
      Button("New Tab") { newTab() }.keyboardShortcut("t", modifiers: .command)
      Button("Close Tab") { closeTab(selected) }.keyboardShortcut("w", modifiers: .command)
      Button("Previous Tab") { switchTab(-1) }.keyboardShortcut("[", modifiers: [.command, .shift])
      Button("Next Tab") { switchTab(1) }.keyboardShortcut("]", modifiers: [.command, .shift])
    }
    .opacity(0)
    .allowsHitTesting(false)
    .accessibilityHidden(true)
  }

  private var tabBar: some View {
    HStack(spacing: 4) {
      ForEach(Array(tabs.enumerated()), id: \.element) { index, id in
        let isRunning = running.contains(id)
        HStack(spacing: 6) {
          Button { selected = id } label: {
            HStack(spacing: 6) {
              Image(systemName: isRunning ? "circle.fill" : "circle")
                .font(.system(size: 8))
                .foregroundStyle(isRunning ? Color(nsColor: .systemGreen) : Color.secondary)
              Text("Session \(index + 1)")
              Text(isRunning ? "Connected" : "Not connected")
                .font(.caption)
                .foregroundStyle(.secondary)
            }
            .contentShape(Rectangle())
          }
          .buttonStyle(.plain)
          .accessibilityLabel("Session \(index + 1), \(isRunning ? "connected" : "not connected")")
          .accessibilityAddTraits(id == selected ? .isSelected : [])
          Button { closeTab(id) } label: { Image(systemName: "xmark").contentShape(Rectangle()) }
            .buttonStyle(.plain)
            .help("Close session (\u{2318}W)")
            .accessibilityLabel("Close session \(index + 1)")
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 5)
        .background(id == selected ? Color.accentColor.opacity(0.25) : Color.clear, in: RoundedRectangle(cornerRadius: 6))
        .contentShape(RoundedRectangle(cornerRadius: 6))
        .onTapGesture { selected = id }
      }
      Button { newTab() } label: { Image(systemName: "plus") }
        .disabled(tabs.count >= Self.maxTabs)
        .help("New SSH session tab (\u{2318}T)")
        .accessibilityLabel("New SSH session tab")
      Spacer()
    }
    .padding(6)
    .background(.bar)
  }

  private func newTab() {
    guard tabs.count < Self.maxTabs else { return }
    tabs.append(nextID)
    selected = nextID
    nextID += 1
  }

  private func switchTab(_ delta: Int) {
    guard let i = tabs.firstIndex(of: selected) else { return }
    selected = tabs[(i + delta + tabs.count) % tabs.count]
  }

  private func closeTab(_ id: Int) {
    if running.contains(id) { pendingCloseTab = id } else { removeTab(id) }
  }

  private func removeTab(_ id: Int) {
    guard tabs.count > 1 else { return dismiss() }  // last tab closes the window
    guard let i = tabs.firstIndex(of: id) else { return }
    tabs.remove(at: i)  // removal triggers onDisappear -> disconnect
    running.remove(id)
    if selected == id { selected = tabs[min(i, tabs.count - 1)] }
  }
}
