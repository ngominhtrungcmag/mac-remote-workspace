import Foundation

public struct MCPAgentClient: Identifiable, Equatable, Sendable {
  public enum Config: Equatable, Sendable {
    case json(path: String, keyPath: [String], style: EntryStyle)
    case toml(path: String)
    case ownedFile(path: String)
    case manual(snippet: SnippetFormat, instructions: String)
  }

  public enum EntryStyle: Equatable, Sendable { case standard, claudeCode, vscode, zed, opencode }
  public enum SnippetFormat: Equatable, Sendable { case json, yamlGoose }

  public let id: String
  public let name: String
  public let detectPaths: [String]
  public let config: Config

  public static let serverName = "mac-remote-workspace"

  public func configPath(homeDirectory: String = NSHomeDirectory()) -> String? {
    switch config {
    case .json(let path, _, _), .toml(let path), .ownedFile(let path):
      Self.expand(path, homeDirectory: homeDirectory)
    case .manual:
      nil
    }
  }

  public func isDetected(homeDirectory: String = NSHomeDirectory()) -> Bool {
    detectPaths.contains {
      FileManager.default.fileExists(atPath: Self.expand($0, homeDirectory: homeDirectory))
    }
  }

  private static func expand(_ path: String, homeDirectory: String) -> String {
    path.hasPrefix("~/")
      ? (homeDirectory as NSString).appendingPathComponent(String(path.dropFirst(2))) : path
  }

  private static let appSupport = "~/Library/Application Support"
  private static let vscodeGlobalStorage = "\(appSupport)/Code/User/globalStorage"

  public static let all: [MCPAgentClient] = [
    MCPAgentClient(
      id: "claude-code", name: "Claude Code", detectPaths: ["~/.claude.json", "~/.claude"],
      config: .json(path: "~/.claude.json", keyPath: ["mcpServers"], style: .claudeCode)),
    MCPAgentClient(
      id: "claude-desktop", name: "Claude Desktop",
      detectPaths: [
        "/Applications/Claude.app", "~/Applications/Claude.app", "\(appSupport)/Claude",
      ],
      config: .json(
        path: "\(appSupport)/Claude/claude_desktop_config.json", keyPath: ["mcpServers"],
        style: .standard)),
    MCPAgentClient(
      id: "cursor", name: "Cursor",
      detectPaths: ["/Applications/Cursor.app", "~/Applications/Cursor.app", "~/.cursor"],
      config: .json(path: "~/.cursor/mcp.json", keyPath: ["mcpServers"], style: .standard)),
    MCPAgentClient(
      id: "vscode", name: "VS Code (GitHub Copilot)",
      detectPaths: [
        "/Applications/Visual Studio Code.app", "~/Applications/Visual Studio Code.app",
        "\(appSupport)/Code/User",
      ],
      config: .json(path: "\(appSupport)/Code/User/mcp.json", keyPath: ["servers"], style: .vscode)),
    MCPAgentClient(
      id: "vscode-insiders", name: "VS Code Insiders",
      detectPaths: [
        "/Applications/Visual Studio Code - Insiders.app", "\(appSupport)/Code - Insiders/User",
      ],
      config: .json(
        path: "\(appSupport)/Code - Insiders/User/mcp.json", keyPath: ["servers"], style: .vscode)),
    MCPAgentClient(
      id: "windsurf", name: "Windsurf",
      detectPaths: ["/Applications/Windsurf.app", "~/.codeium/windsurf"],
      config: .json(
        path: "~/.codeium/windsurf/mcp_config.json", keyPath: ["mcpServers"], style: .standard)),
    MCPAgentClient(
      id: "codex", name: "Codex (CLI & IDE)", detectPaths: ["~/.codex", "/Applications/Codex.app"],
      config: .toml(path: "~/.codex/config.toml")),
    MCPAgentClient(
      id: "gemini", name: "Gemini CLI", detectPaths: ["~/.gemini"],
      config: .json(path: "~/.gemini/settings.json", keyPath: ["mcpServers"], style: .standard)),
    MCPAgentClient(
      id: "zed", name: "Zed", detectPaths: ["/Applications/Zed.app", "~/.config/zed"],
      config: .json(path: "~/.config/zed/settings.json", keyPath: ["context_servers"], style: .zed)),
    MCPAgentClient(
      id: "cline", name: "Cline", detectPaths: ["\(vscodeGlobalStorage)/saoudrizwan.claude-dev"],
      config: .json(
        path: "\(vscodeGlobalStorage)/saoudrizwan.claude-dev/settings/cline_mcp_settings.json",
        keyPath: ["mcpServers"], style: .standard)),
    MCPAgentClient(
      id: "roo", name: "Roo Code",
      detectPaths: ["\(vscodeGlobalStorage)/rooveterinaryinc.roo-cline"],
      config: .json(
        path: "\(vscodeGlobalStorage)/rooveterinaryinc.roo-cline/settings/mcp_settings.json",
        keyPath: ["mcpServers"], style: .standard)),
    MCPAgentClient(
      id: "kiro", name: "Kiro", detectPaths: ["/Applications/Kiro.app", "~/.kiro"],
      config: .json(path: "~/.kiro/settings/mcp.json", keyPath: ["mcpServers"], style: .standard)),
    MCPAgentClient(
      id: "amazon-q", name: "Amazon Q Developer", detectPaths: ["~/.aws/amazonq"],
      config: .json(path: "~/.aws/amazonq/mcp.json", keyPath: ["mcpServers"], style: .standard)),
    MCPAgentClient(
      id: "opencode", name: "opencode", detectPaths: ["~/.config/opencode", "~/.opencode"],
      config: .json(path: "~/.config/opencode/opencode.json", keyPath: ["mcp"], style: .opencode)),
    MCPAgentClient(
      id: "lmstudio", name: "LM Studio",
      detectPaths: ["/Applications/LM Studio.app", "~/.lmstudio"],
      config: .json(path: "~/.lmstudio/mcp.json", keyPath: ["mcpServers"], style: .standard)),
    MCPAgentClient(
      id: "continue", name: "Continue", detectPaths: ["~/.continue"],
      config: .ownedFile(path: "~/.continue/mcpServers/mac-remote-workspace.yaml")),
    MCPAgentClient(
      id: "goose", name: "Goose", detectPaths: ["/Applications/Goose.app", "~/.config/goose"],
      config: .manual(
        snippet: .yamlGoose,
        instructions:
          "Paste under extensions: in ~/.config/goose/config.yaml, or add a command-line extension in Goose settings."
      )),
    MCPAgentClient(
      id: "jetbrains", name: "JetBrains AI Assistant",
      detectPaths: ["\(appSupport)/JetBrains"],
      config: .manual(
        snippet: .json,
        instructions:
          "Open Settings › Tools › AI Assistant › Model Context Protocol, choose Add › As JSON and paste."
      )),
    MCPAgentClient(
      id: "warp", name: "Warp", detectPaths: ["/Applications/Warp.app"],
      config: .manual(
        snippet: .json, instructions: "Open Settings › AI › MCP Servers, choose Add and paste.")),
  ]
}
