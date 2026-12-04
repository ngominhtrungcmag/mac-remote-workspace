public enum MCPCapability: String, CaseIterable, Hashable, Sendable {
  case sessionMetadata = "session.metadata"
  case sshPropose = "ssh.propose"
  case rdpSnapshot = "rdp.snapshot"
  case rdpInput = "rdp.input"
}

public struct GlobalPermissions: Equatable, Sendable {
  public var isEnabled: Bool
  public var allowSSHPropose: Bool
  public var allowRDPSnapshot: Bool
  public var allowRDPInput: Bool
  public var isEmergencyStopped: Bool

  public init(
    isEnabled: Bool = false, allowSSHPropose: Bool = false, allowRDPSnapshot: Bool = false,
    allowRDPInput: Bool = false, isEmergencyStopped: Bool = false
  ) {
    self.isEnabled = isEnabled
    self.allowSSHPropose = allowSSHPropose
    self.allowRDPSnapshot = allowRDPSnapshot
    self.allowRDPInput = allowRDPInput
    self.isEmergencyStopped = isEmergencyStopped
  }
}

public enum ToolCategory: Equatable, Sendable {
  case statusOnly, sessionMetadata, sshPropose, rdpSnapshot, rdpInput, forbidden
}

public enum MCPToolGate {
  static let sshProposalCapabilities: Set<MCPCapability> = [.sessionMetadata, .sshPropose]

  public static func category(for tool: String) -> ToolCategory {
    switch tool {
    case "access_status": .statusOnly
    case "sessions_list", "sessions_status": .sessionMetadata
    case "ssh_propose_command", "ssh_proposal_status", "ssh_proposal_cancel": .sshPropose
    case "rdp_screenshot": .rdpSnapshot
    case "rdp_lease_acquire", "rdp_lease_status", "rdp_lease_release", "rdp_click", "rdp_move_mouse", "rdp_scroll", "rdp_drag", "rdp_key", "rdp_type": .rdpInput
    default: .forbidden
    }
  }

  public static func refusal(tool: String, permissions: GlobalPermissions) -> String? {
    guard permissions.isEnabled else { return "AI Agents are disabled." }
    let category = category(for: tool)
    if permissions.isEmergencyStopped, category != .statusOnly { return "AI Agents have been stopped." }
    switch category {
    case .statusOnly, .sessionMetadata: return nil
    case .sshPropose: return permissions.allowSSHPropose ? nil : "SSH proposals are disabled."
    case .rdpSnapshot: return permissions.allowRDPSnapshot ? nil : "RDP screenshots are disabled."
    case .rdpInput:
      return permissions.allowRDPSnapshot && permissions.allowRDPInput ? nil : "RDP input is disabled."
    case .forbidden: return "This tool is unavailable."
    }
  }

  public static func requiredCapabilities(for tool: String) -> Set<MCPCapability>? {
    switch category(for: tool) {
    case .statusOnly: []
    case .sessionMetadata: [.sessionMetadata]
    case .sshPropose: sshProposalCapabilities
    case .rdpSnapshot: [.sessionMetadata, .rdpSnapshot]
    case .rdpInput: [.sessionMetadata, .rdpSnapshot, .rdpInput]
    case .forbidden: nil
    }
  }
}
