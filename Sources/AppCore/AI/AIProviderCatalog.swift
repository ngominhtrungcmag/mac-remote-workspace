import Foundation

public struct AICLIAgentDisclosure: Equatable, Sendable {
  public let loginCommand: String
  public let privacy: String
  public let tradeoffs: String
}

public enum AIProviderCatalog {
  public enum Group: String, CaseIterable, Sendable { case aiAgents, apiKey, onThisMac, custom }

  public struct Choice: Identifiable, Equatable, Sendable {
    public var id: String { name }
    public let name: String
    public let kind: AIProviderKind
    public let endpointURL: URL?
    public let modelPresets: [String]
    public let disclosure: AICLIAgentDisclosure?

    fileprivate init(_ name: String, _ kind: AIProviderKind, endpoint: String? = nil,
                     models: [String] = [], disclosure: AICLIAgentDisclosure? = nil) {
      self.name = name
      self.kind = kind
      endpointURL = endpoint.flatMap(URL.init(string:))
      modelPresets = models
      self.disclosure = disclosure
    }
  }

  public static func choices(in group: Group) -> [Choice] {
    let privacy = "Approved text is sent to the provider using your existing CLI sign-in."
    switch group {
    case .aiAgents:
      return [
        .init("Claude Code", .claudeAgent, models: ["sonnet", "opus", "haiku"],
              disclosure: .init(loginCommand: "claude auth login", privacy: privacy,
                tradeoffs: "Text only. Sign in to Claude Code in Terminal. Team and Enterprise accounts remain subject to organization-managed policies and hooks; use an API key, Ollama, or Apple Foundation Models for strict hook-free isolation.")),
        .init("Codex CLI", .codexCLI, models: ["gpt-5.5", "gpt-5.4"],
              disclosure: .init(loginCommand: "codex login", privacy: privacy,
                tradeoffs: "Text only. Requires a verified Codex CLI release.")),
      ]
    case .apiKey:
      return [
        .init("OpenAI", .openAI, models: ["gpt-5", "gpt-4.1"]),
        .init("Anthropic", .anthropic, models: ["claude-sonnet-4-6", "claude-opus-4-6"]),
        .init("Google Gemini", .googleGemini, models: ["gemini-2.5-flash", "gemini-2.5-pro"]),
        .init("OpenRouter", .openRouter, models: ["openai/gpt-5", "google/gemini-2.5-flash"]),
      ]
    case .onThisMac:
      return [
        .init("Apple Foundation Models", .appleFoundationModels),
        .init("Ollama", .localOpenAICompatible, endpoint: "http://127.0.0.1:11434/v1"),
        .init("LM Studio", .localOpenAICompatible, endpoint: "http://127.0.0.1:1234/v1"),
        .init("MLX VLM / llama.cpp", .localOpenAICompatible, endpoint: "http://127.0.0.1:8080/v1"),
      ]
    case .custom:
      return [.init("Custom Local Server", .localOpenAICompatible)]
    }
  }
}
