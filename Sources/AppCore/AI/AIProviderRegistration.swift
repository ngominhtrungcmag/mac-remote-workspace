import Foundation

extension AIProviderKind {
  public var isCloud: Bool { isAPIKeyCloud || isCLIAgent }

  public var isCLIAgent: Bool { self == .claudeAgent || self == .codexCLI }

  public var isAPIKeyCloud: Bool {
    switch self {
    case .openAI, .anthropic, .googleGemini, .openRouter: true
    default: false
    }
  }

  public static var cloudProviders: [Self] { [.openAI, .anthropic, .googleGemini, .openRouter] }
}

extension AIProviderSettingsRepository {
  public static var availableProviderKinds: [AIProviderKind] { AIProviderKind.allCases }

  public func listCloudProfiles() throws -> [AIProviderProfile] {
    try listProfiles().filter { $0.kind.isAPIKeyCloud }
  }

  public func registerCloudProfile(_ profile: AIProviderProfile) throws {
    guard profile.kind.isAPIKeyCloud else { throw AIProviderError.invalidProfile }
    try saveProfile(profile)
  }
}
