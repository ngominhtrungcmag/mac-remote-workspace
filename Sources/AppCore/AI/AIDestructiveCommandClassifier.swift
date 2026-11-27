import Foundation

public enum AIDestructiveCommandClassifier {
  public enum Severity: String, Sendable { case high }
  private static let destructive = try! NSRegularExpression(
    pattern: #"(?i)(?:\b(?:rm|rmdir)\s+(?:[^;|\n]*\s)?(?:-[a-z]*[rf][a-z]*|--recursive|--force)\b|\bmkfs(?:\.[a-z0-9]+)?\b|\bdd\s|\b(?:drop\s+(?:database|table)|truncate\s+table)\b|\b(?:shutdown|reboot|wipefs|shred)\b|:\(\)\s*\{)"#)

  public enum RiskLevel: String, Sendable, Equatable, Comparable {
    case readOnly, stateChanging, destructive

    public static func < (lhs: Self, rhs: Self) -> Bool {
      let order: [Self] = [.readOnly, .stateChanging, .destructive]
      return order.firstIndex(of: lhs)! < order.firstIndex(of: rhs)!
    }
  }

  public struct RiskAssessment: Sendable, Equatable {
    public let level: RiskLevel
    public let reasons: [String]

    public init(level: RiskLevel, reasons: [String]) {
      self.level = level
      self.reasons = reasons
    }

    public func requiresElevatedConfirmation(isProduction: Bool) -> Bool {
      level == .destructive || (isProduction && level == .stateChanging)
    }
  }

  private static let rules: [(RiskLevel, String, NSRegularExpression)] = [
    (.destructive, "Destructive command", destructive),
    (.destructive, "Downloaded script piped to shell", try! NSRegularExpression(
      pattern: #"(?i)\b(?:curl|wget)\b[^;\n]*\|\s*(?:/\S*/)?(?:sh|bash)\b"#)),
    (.destructive, "Broad permission or ownership change", try! NSRegularExpression(
      pattern: #"\b(?:chmod\s+(?:[^;|&\n]*\s)?(?:777|-R)\b|chown\s+(?:[^;|&\n]*\s)?-R\b)"#)),
    (.destructive, "Security or service disruption", try! NSRegularExpression(
      pattern: #"\b(?:iptables\s+-F|ufw\s+disable|systemctl\s+(?:stop|disable|mask)|kill\s+-9|killall|mkswap|fdisk|parted)\b"#)),
    (.destructive, "Sensitive system file overwrite", try! NSRegularExpression(
      pattern: #"(?:>{1,2}\s*["']?|\btee\s+(?:-a\s+)?["']?)/etc/(?:ssh/sshd_config|passwd|shadow)\b"#)),
    (.destructive, "Sensitive system file mutation", try! NSRegularExpression(
      pattern: #"\b(?:cp|mv|sed\s+-i|install)\s[^;|&\n]*/etc/(?:ssh/sshd_config|passwd|shadow)\b"#)),
    (.stateChanging, "Package or service mutation", try! NSRegularExpression(
      pattern: #"\b(?:apt(?:-get)?|yum|dnf|brew|pip(?:3)?|service)\s|\bnpm\s+install\b|\bsystemctl\s+(?:restart|reload|start|enable)\b"#)),
    (.stateChanging, "Container or cluster mutation", try! NSRegularExpression(
      pattern: #"\b(?:docker\s+(?:rm|stop|restart|exec|run|compose\s+(?:up|down))|kubectl\s+(?:apply|delete|patch|scale|rollout))\b"#)),
    (.stateChanging, "File, account or shell mutation", try! NSRegularExpression(
      pattern: #"\b(?:rm|rmdir|unlink|truncate|mv|cp|mkdir|touch|tee|crontab|useradd|usermod|passwd|chmod|chown|sudo|su)\b|\bsed\s+-i|\bgit\s+(?:push|reset|checkout|clean)\b|>"#)),
  ]

  /// Advisory only: shell syntax cannot be proven safe with a classifier.
  public static func assess(_ command: String) -> RiskAssessment {
    let range = NSRange(command.startIndex..., in: command)
    var level: RiskLevel = .readOnly
    var reasons: [String] = []
    for (risk, reason, expression) in rules where expression.firstMatch(in: command, range: range) != nil {
      level = max(level, risk)
      if !reasons.contains(reason) { reasons.append(reason) }
    }
    return RiskAssessment(level: level, reasons: reasons)
  }

  /// Advisory only: shell syntax cannot be proven safe with a classifier.
  public static func classify(_ command: String) -> Severity? {
    destructive.firstMatch(in: command, range: NSRange(command.startIndex..., in: command)) == nil ? nil : .high
  }
}
