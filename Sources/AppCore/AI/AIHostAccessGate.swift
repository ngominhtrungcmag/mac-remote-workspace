import Foundation

public enum AIHostAccessPolicy: String, Codable, CaseIterable, Sendable { case askEachTime, alwaysAllow, never }

/// Host access is independent of the per-request cloud approval required by AIEnvironmentPolicy.
public struct AIHostAccessGate: Sendable {
  private var policies: [String: AIHostAccessPolicy]
  private var approvals: [String: Set<String>] = [:]

  public init(policies: [String: AIHostAccessPolicy] = [:]) {
    self.policies = policies
  }

  public func policy(for hostID: String) -> AIHostAccessPolicy { policies[hostID] ?? .askEachTime }

  public mutating func setPolicy(_ policy: AIHostAccessPolicy, hostID: String) {
    policies[hostID] = policy
    approvals.removeValue(forKey: hostID)
  }

  public mutating func approve(hostID: String, sessionID: String) {
    guard policy(for: hostID) == .askEachTime else { return }
    approvals[hostID, default: []].insert(sessionID)
  }

  public func allows(hostID: String, sessionID: String) -> Bool {
    switch policy(for: hostID) {
    case .alwaysAllow: true
    case .never: false
    case .askEachTime: approvals[hostID]?.contains(sessionID) == true
    }
  }

  public mutating func finishTurn(hostID: String, sessionID: String) {
    approvals[hostID]?.remove(sessionID)
    if approvals[hostID]?.isEmpty == true { approvals.removeValue(forKey: hostID) }
  }

  public mutating func clear(sessionID: String) {
    for host in Array(approvals.keys) { finishTurn(hostID: host, sessionID: sessionID) }
  }

  public mutating func clear() { approvals.removeAll() }
}
