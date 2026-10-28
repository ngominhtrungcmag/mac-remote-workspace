import AppCore
import SwiftUI

@main
struct MacRemoteWorkspaceApp: App {
    @StateObject private var store = WorkspaceStore()

    var body: some Scene {
        WindowGroup("Mac Remote Workspace") {
            WorkspaceShellView(store: store)
        }
        .defaultSize(width: 1100, height: 700)
        .windowStyle(.hiddenTitleBar)
        .windowToolbarStyle(.unified(showsTitle: false))
        .commands {
            SidebarCommands()
            WorkspaceCommands()
        }

        Settings {
            NativeSettingsView()
        }
    }
}

private struct WorkspaceShellView: View {
    @ObservedObject var store: WorkspaceStore
    @State private var selection: AppDestination = .hosts

    private var optionalSelection: Binding<AppDestination?> {
        Binding(
            get: { selection },
            set: { if let destination = $0 { selection = destination } }
        )
    }

    var body: some View {
        NavigationSplitView {
            List(selection: optionalSelection) {
                Section("Workspace") {
                    destinationLink(.hosts)
                    destinationLink(.transfers)
                }
                Section("Security") {
                    destinationLink(.credentials)
                    destinationLink(.knownHosts)
                }
            }
            .listStyle(.sidebar)
            .navigationTitle("Mac Remote Workspace")
            .navigationSplitViewColumnWidth(min: 190, ideal: 230)
        } detail: {
            DestinationView(destination: selection, store: store)
        }
        .focusedSceneValue(\.workspaceDestination, $selection)
    }

    private func destinationLink(_ destination: AppDestination) -> some View {
        NavigationLink(value: destination) {
            Label(destination.title, systemImage: destination.symbolName)
        }
    }
}

private struct DestinationView: View {
    let destination: AppDestination
    @ObservedObject var store: WorkspaceStore

    @ViewBuilder
    var body: some View {
        switch destination {
        case .hosts:
            NativeInventoryView(store: store)
        default:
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
        }
    }
}

private struct WorkspaceDestinationKey: FocusedValueKey {
    typealias Value = Binding<AppDestination>
}

private extension FocusedValues {
    var workspaceDestination: Binding<AppDestination>? {
        get { self[WorkspaceDestinationKey.self] }
        set { self[WorkspaceDestinationKey.self] = newValue }
    }
}

private struct WorkspaceCommands: Commands {
    @FocusedValue(\.workspaceDestination) private var destination: Binding<AppDestination>?

    var body: some Commands {
        CommandMenu("Navigate") {
            ForEach(AppDestination.allCases) { item in
                Button(item.title) {
                    destination?.wrappedValue = item
                }
                .keyboardShortcut(KeyEquivalent(item.keyboardShortcut), modifiers: .command)
            }
        }
    }
}
