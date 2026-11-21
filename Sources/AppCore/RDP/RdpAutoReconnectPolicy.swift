import Foundation

/// Bounded recovery for previously connected sessions; trust and authentication failures fail closed.
public struct RdpAutoReconnectPolicy: Sendable {
  public static let maximumAttempts = 5
  public init() {}

  public func delay(
    for state: NativeRdpSessionState, attempt: Int, hadConnected: Bool,
    sample: Double = .random(in: 0..<1)
  ) -> TimeInterval? {
    guard hadConnected, (1...Self.maximumAttempts).contains(attempt) else { return nil }
    switch state {
    case .disconnected(reason: .networkDrop), .interrupted: break
    case .failed(error: .tcpConnectionFailed), .failed(error: .dnsResolutionFailed):
      guard attempt > 1 else { return nil }
    default: return nil
    }
    return SSHReconnectBackoff(base: 2, cap: 30, jitter: 0.2).delay(afterFailures: attempt, sample: sample)
  }

  public func shouldReset(connectedFor duration: TimeInterval) -> Bool { duration >= 30 }
}
