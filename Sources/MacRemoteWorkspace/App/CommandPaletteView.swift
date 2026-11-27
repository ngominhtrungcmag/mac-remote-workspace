import AppCore
import SwiftUI

struct PaletteResult: Identifiable, Equatable {
  let id: String
  let title: String

  static func buildResults(
    hosts: [HostRecord],
    workspaces: [WorkspaceRecord],
    groups: [HostGroupRecord],
    query: String,
    quickConnectTitle: String = quickConnectText("Quick Connect…"),
    allHostsTitle: String = AppLocalization.string("All Hosts")
  ) -> [PaletteResult] {
    let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
    let workspaceNames = Dictionary(workspaces.map { ($0.id, $0.name) }, uniquingKeysWith: { first, _ in first })
    let groupNames = Dictionary(groups.map { ($0.id, $0.name) }, uniquingKeysWith: { first, _ in first })
    let filteredHosts = HostSearch.filter(hosts, query: query, workspaceNames: workspaceNames, groupNames: groupNames)
      .map { PaletteResult(id: "host:" + $0.id, title: $0.displayName) }
    let filteredWorkspaces = workspaces.filter { query.isEmpty || $0.name.localizedStandardContains(query) }
      .map { PaletteResult(id: "workspace:" + $0.id, title: $0.name) }
    let quickConnectItem = PaletteResult(id: "quick-connect", title: quickConnectTitle)

    if trimmed.isEmpty {
      return [
        quickConnectItem,
        PaletteResult(id: "all", title: allHostsTitle),
      ] + filteredWorkspaces + filteredHosts
    }

    let matchesQuickConnect = quickConnectTitle.localizedStandardContains(trimmed)
      || "quick connect".localizedStandardContains(trimmed)
    let prefix = matchesQuickConnect ? [quickConnectItem] : []
    return prefix + filteredHosts + filteredWorkspaces
  }
}

struct CommandPaletteView: View {
  @Binding var query: String
  @Binding var index: Int
  let results: [PaletteResult]
  let open: () -> Void
  let move: (Int) -> Void
  let close: () -> Void
  @FocusState private var focused: Bool

  var body: some View {
      VStack(alignment: .leading, spacing: 12) {
        Text(AppLocalization.string("Search hosts and workspaces")).font(.headline)
        TextField(AppLocalization.string("Search hosts and workspaces"), text: $query)
          .focused($focused)
          .onSubmit { open() }
          .onKeyPress(.downArrow) { move(1); return .handled }
          .onKeyPress(.upArrow) { move(-1); return .handled }
        if results.isEmpty {
          Text(AppLocalization.string("No results"))
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
          List(Array(results.enumerated()), id: \.element.id) { rowIndex, result in
            Button(result.title) { index = rowIndex; open() }
              .buttonStyle(.plain)
              .frame(maxWidth: .infinity, alignment: .leading)
              .accessibilityAddTraits(rowIndex == index ? .isSelected : [])
              .listRowBackground(rowIndex == index ? Color.accentColor.opacity(0.2) : Color.clear)
          }
        }
        Button(AppLocalization.string("Close")) { close() }.keyboardShortcut(.cancelAction)
      }
      .padding()
      .frame(minWidth: 420, idealWidth: 420, minHeight: 360, idealHeight: 360)
      .onAppear { index = 0; focused = true }
      .onChange(of: query) { _, _ in index = 0 }
      .onDisappear { query = "" }
  }
}
