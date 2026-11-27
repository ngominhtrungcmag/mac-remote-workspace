import Foundation

/// US-028 / SEC-T01: evaluate the selected host before each cloud request.
public struct AIEnvironmentPolicy: Sendable {
  public enum Rejection: Error, Equatable, Sendable {
    case cloudAIBlockedOnProduction
    case payloadPreviewRequired
  }

  public let isProduction: Bool
  public let allowCloudAIOnProduction: Bool

  public init(environment: HostEnvironment? = nil, environmentBadge: String? = nil,
              tags: [String] = [], allowCloudAIOnProduction: Bool = false) {
    isProduction = environment == .production || ([environmentBadge].compactMap { $0 } + tags).contains {
      $0.trimmingCharacters(in: .whitespacesAndNewlines).uppercased() == "PRODUCTION"
    }
    self.allowCloudAIOnProduction = allowCloudAIOnProduction
  }

  public var securityWarning: String? {
    isProduction ? "Cloud AI sends production host data to an external provider. Review the redacted payload before explicitly allowing access." : nil
  }

  public func validate(providerKind: AIProviderKind) throws {
    if providerKind.isCloud && isProduction && !allowCloudAIOnProduction {
      throw Rejection.cloudAIBlockedOnProduction
    }
  }
}
