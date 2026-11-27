import Foundation

public struct CodexAgentProvider: AIProviderService {
  public static let verifiedContainmentVersions: Set<String> = []

  public enum ContainmentError: LocalizedError, Equatable, Sendable {
    case unverifiedRelease(String)

    public var errorDescription: String? {
      switch self {
      case .unverifiedRelease("0.172.0"):
        "Codex CLI 0.172.0 cannot disable local execution tools (unified_exec); blocked for safety."
      case .unverifiedRelease(let version):
        "Codex CLI \(version) has not been verified for text-only execution."
      }
    }
  }
  private static let disabledFeatures = ["shell_tool", "unified_exec", "plugins", "apps", "browser_use",
    "computer_use", "in_app_browser"]
  private static let requiredFlags = ["--json", "--sandbox", "--ephemeral", "--skip-git-repo-check",
    "--ignore-user-config", "--ignore-rules", "--disable", "--config", "--cd"]
  private let agent: CLIAgentProvider

  public init(profile: AIProviderProfile, policy: AIEnvironmentPolicy = .init(),
              approvedChatRequest: AICloudApprovedRequest? = nil, confirmedPayload: String? = nil,
              trustCustomExecutable: Bool = false, discovery: AgentCLIDiscovery = .init()) throws {
    try self.init(profile: profile, policy: policy, approvedChatRequest: approvedChatRequest,
      confirmedPayload: confirmedPayload, trustCustomExecutable: trustCustomExecutable, discovery: discovery,
      verifiedContainmentVersions: Self.verifiedContainmentVersions)
  }

  init(profile: AIProviderProfile, policy: AIEnvironmentPolicy = .init(),
       approvedChatRequest: AICloudApprovedRequest? = nil, confirmedPayload: String? = nil,
       trustCustomExecutable: Bool = false, discovery: AgentCLIDiscovery,
       verifiedContainmentVersions: Set<String>) throws {
    agent = try .init(kind: .codexCLI, profile: profile, policy: policy, approval: approvedChatRequest,
      confirmedPayload: confirmedPayload, trustCustomExecutable: trustCustomExecutable, discovery: discovery,
      verifiedContainmentVersions: verifiedContainmentVersions)
  }

  public func status() async throws -> AICLIAgentStatus { try await agent.status() }
  public func testConnection() async throws -> AIProviderConnectionCheckResult { try await agent.testConnection() }
  public func generateDraft(prompt: String) async throws -> String { try await agent.generateDraft(prompt: prompt) }
  public func streamDraft(prompt: String) -> AsyncThrowingStream<String, Error> { agent.streamDraft(prompt: prompt) }
  public func streamChat(request: AIChatRequest) -> AsyncThrowingStream<AIChatStreamEvent, Error> { agent.streamChat(request: request) }

  static func arguments(cwd: URL) -> [String] {
    ["exec", "--json", "--sandbox", "read-only", "--ephemeral", "--skip-git-repo-check",
     "--ignore-user-config", "--ignore-rules"]
      + disabledFeatures.flatMap { ["--disable", $0] }
      + ["-c", "mcp_servers={}", "-c", "web_search=\"disabled\"", "-C", cwd.path]
  }

  static func probe(_ runner: AgentCLIProcess,
                    verifiedContainmentVersions: Set<String> = Self.verifiedContainmentVersions) async throws -> String {
    let version = String(decoding: try await runner.run(["--version"]), as: UTF8.self)
      .trimmingCharacters(in: .whitespacesAndNewlines)
    let prefix = "codex-cli "
    let release = String(version.dropFirst(prefix.count))
    guard version.hasPrefix(prefix), release.utf8.count <= 32,
          release.range(of: #"^[0-9]+\.[0-9]+\.[0-9]+$"#, options: .regularExpression) != nil else { throw AIProviderError.invalidResponse }
    guard verifiedContainmentVersions.contains(release) else { throw ContainmentError.unverifiedRelease(release) }
    let help = String(decoding: try await runner.run(["exec", "--help"]), as: UTF8.self)
    let featureArgs = disabledFeatures.flatMap { ["--disable", $0] }
    let features = String(decoding: try await runner.run(featureArgs
      + ["features", "list"]), as: UTF8.self)
    try validateContainment(help: help, features: features)
    return release
  }

  static func validateContainment(help: String, features: String) throws {
    let flags = Set(help.split { $0.isWhitespace || $0 == "," })
    let disabled = Set(features.split(separator: "\n").compactMap { row -> Substring? in
      let columns = row.split(whereSeparator: \.isWhitespace)
      guard columns.count >= 3, columns.last == "false" else { return nil }
      return columns.first
    })
    guard requiredFlags.allSatisfy({ flags.contains(Substring($0)) }), help.contains("[possible values: read-only,"),
          disabledFeatures.allSatisfy({ disabled.contains(Substring($0)) }) else { throw AIProviderError.unavailable }
  }

  static func consume(_ event: [String: Any], completed: inout Bool) throws -> String {
    switch event["type"] as? String {
    case "thread.started", "turn.started": return ""
    case "turn.completed":
      completed = true
      return ""
    case "item.started", "item.updated", "item.completed":
      guard let item = event["item"] as? [String: Any] else { throw AIProviderError.invalidResponse }
      switch item["type"] as? String {
      case "reasoning": return ""
      case "agent_message":
        return event["type"] as? String == "item.completed" ? item["text"] as? String ?? "" : ""
      default: throw AIProviderError.invalidResponse
      }
    default: throw AIProviderError.invalidResponse
    }
  }
}
