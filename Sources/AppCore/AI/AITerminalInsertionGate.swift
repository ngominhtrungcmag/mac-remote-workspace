import Foundation

public struct AITerminalInsertionGate: Sendable {
  public enum Rejection: Error, Equatable {
    case invalidCommand
    case targetMismatch
    case shellPromptRequired
    case confirmationRequired
    case riskAcknowledgementRequired
  }

  public init() {}

  /// Call immediately before inserting, with freshly observed session and foreground state.
  /// Returns text without a submit key; this gate never writes to a PTY.
  public func validate(command: String, targetSessionID: String?, currentSessionID: String?,
                       isAtShellPrompt: Bool, confirmed: Bool,
                       isProduction: Bool = true, riskAcknowledged: Bool = false) throws -> String {
    guard let targetSessionID, !targetSessionID.isEmpty, targetSessionID == currentSessionID else {
      throw Rejection.targetMismatch
    }
    guard isAtShellPrompt else { throw Rejection.shellPromptRequired }
    guard confirmed else { throw Rejection.confirmationRequired }
    guard !command.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
          command.utf8.count <= 8192,
          !command.unicodeScalars.contains(where: {
            CharacterSet.controlCharacters.contains($0) || CharacterSet.newlines.contains($0)
              || CharacterSet.illegalCharacters.contains($0) || $0.properties.generalCategory == .format
          }) else { throw Rejection.invalidCommand }
    let assessment = AIDestructiveCommandClassifier.assess(command)
    if assessment.requiresElevatedConfirmation(isProduction: isProduction) && !riskAcknowledged {
      throw Rejection.riskAcknowledgementRequired
    }
    return command
  }
}
