public struct EmptyState: Equatable, Sendable {
    public let title: String
    public let message: String
}

public enum AppDestination: String, CaseIterable, Hashable, Identifiable, Sendable {
    case hosts
    case transfers
    case credentials
    case knownHosts
    case settings

    public var id: Self { self }

    public var title: String {
        switch self {
        case .hosts: "Hosts"
        case .transfers: "Transfers"
        case .credentials: "Credentials"
        case .knownHosts: "Known Hosts"
        case .settings: "Settings"
        }
    }

    public var symbolName: String {
        switch self {
        case .hosts: "server.rack"
        case .transfers: "arrow.left.arrow.right"
        case .credentials: "key"
        case .knownHosts: "checkmark.shield"
        case .settings: "gearshape"
        }
    }

    public var keyboardShortcut: Character {
        switch self {
        case .hosts: "1"
        case .transfers: "2"
        case .credentials: "3"
        case .knownHosts: "4"
        case .settings: "5"
        }
    }

    public var emptyState: EmptyState {
        switch self {
        case .hosts:
            EmptyState(
                title: "Host inventory is not available yet",
                message: "This M0 shell does not store hosts or connect to servers."
            )
        case .transfers:
            EmptyState(
                title: "Transfers are not available yet",
                message: "SFTP browsing and transfer management have not been implemented."
            )
        case .credentials:
            EmptyState(
                title: "Credential management is not available yet",
                message: "This shell does not read or store credentials."
            )
        case .knownHosts:
            EmptyState(
                title: "Host key review is not available yet",
                message: "SSH host identity verification has not been implemented."
            )
        case .settings:
            EmptyState(
                title: "Using macOS appearance",
                message: "Mac Remote Workspace follows the appearance selected in System Settings."
            )
        }
    }
}
