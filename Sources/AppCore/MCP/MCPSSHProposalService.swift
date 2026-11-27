import Foundation
import os

public struct MCPSSHProposal: Identifiable, Equatable, Sendable {
  public let id: UUID
  public let peerID: UUID
  public let sessionID: UUID
  public let epoch: UUID
  public let command: String
  public let risk: AIDestructiveCommandClassifier.RiskLevel
}

public struct MCPSSHProposalAuthorization: Sendable {
  fileprivate let grantFence: OSAllocatedUnfairLock<Bool>
  fileprivate let sendFence: OSAllocatedUnfairLock<Bool>
  fileprivate let clock: any MCPMonotonicClock
  fileprivate let deadline: UInt64

  public func withFirstWriteFence(
    epochIsLive: OSAllocatedUnfairLock<Bool>, _ write: () -> Int?
  ) -> Int? {
    // Keep the grant, proposal, and session epoch live through byte zero.
    grantFence.withLockUnchecked { grantLive -> Int? in
      guard grantLive else { return nil }
      return sendFence.withLockUnchecked { live in
        guard live else { return nil }
        let count = epochIsLive.withLockUnchecked { epochLive -> Int? in
          guard epochLive, clock.nowNanoseconds() < deadline else { return nil }
          return write()
        }
        if let count, count > 0 { live = false }
        return count
      }
    }
  }
}

public enum MCPSSHProposalSendResult: Sendable {
  case sent, cancelled, failed, unfinishedLine, partialWriteDisconnected
}

final class MCPSSHProposalService: Sendable {
  enum Status: String { case pending, sending, approvedAndSent, cancelled, expired, failed }

  typealias Sender = @Sendable (String, MCPSSHProposalAuthorization) async -> MCPSSHProposalSendResult

  private struct Entry {
    let id: UUID
    let peerID: UUID
    let grantID: UUID
    let epoch: UUID
    let deadline: UInt64
    var proposal: MCPSSHProposal?
    var status: Status = .pending
    var sendFence: OSAllocatedUnfairLock<Bool>?

    mutating func finish(_ status: Status) {
      proposal = nil
      self.status = status
    }
  }

  static let ttl: UInt64 = 60_000_000_000
  private let clock: any MCPMonotonicClock
  private let entries = OSAllocatedUnfairLock(initialState: [UUID: Entry]())

  init(clock: any MCPMonotonicClock) { self.clock = clock }

  static func validate(_ command: String, sessionID: UUID) -> Bool {
    guard command.utf8.count <= 8_192, !command.unicodeScalars.contains(where: {
      CharacterSet.controlCharacters.contains($0) || CharacterSet.newlines.contains($0)
    }) else { return false }
    let ownerID = sessionID.uuidString
    let snippet = CommandSnippetRecord(id: ownerID, title: "SSH command", commandText: command, scope: .host(ownerID), version: 0)
    let target = CommandSnippetExecutionTarget(
      hostID: ownerID, groupID: nil, displayName: "", address: "", environment: .development
    )
    var gate = CommandSnippetSendGate()
    return (try? gate.preview(snippet: snippet, target: target)) != nil
  }

  func create(command: String, peerID: UUID, session: MCPLiveSessionRecord) -> UUID? {
    guard let grantID = session.shareGrantID else { return nil }
    let proposal = MCPSSHProposal(
      id: UUID(), peerID: peerID, sessionID: session.id, epoch: session.epoch,
      command: command, risk: AIDestructiveCommandClassifier.assess(command).level
    )
    return entries.withLock { entries in
      let now = clock.nowNanoseconds()
      guard session.shareExpiresAtNanoseconds.map({ $0 > now }) == true else { return nil }
      if let existing = entries[session.id],
         existing.status == .sending || (existing.status == .pending && existing.deadline > now
           && existing.epoch == session.epoch) { return nil }
      let (deadline, overflow) = now.addingReportingOverflow(Self.ttl)
      guard !overflow else { return nil }
      entries[session.id] = Entry(
        id: proposal.id, peerID: peerID, grantID: grantID, epoch: session.epoch, deadline: deadline, proposal: proposal
      )
      return proposal.id
    }
  }

  func status(id: UUID, peerID: UUID, session: MCPLiveSessionRecord, cancel: Bool) -> Status? {
    entries.withLock { entries in
      guard var entry = entries[session.id], entry.id == id, entry.peerID == peerID,
            entry.epoch == session.epoch, entry.grantID == session.shareGrantID else { return nil }
      if entry.status == .pending {
        if entry.deadline <= clock.nowNanoseconds() { entry.finish(.expired) }
        else if cancel { entry.finish(.cancelled) }
        entries[session.id] = entry
      } else if cancel, entry.status == .sending {
        entry.sendFence?.withLock { $0 = false }
      }
      return entry.status
    }
  }

  func reject(_ proposal: MCPSSHProposal) {
    entries.withLock { entries in
      guard var entry = entries[proposal.sessionID], entry.id == proposal.id else { return }
      if entry.status == .sending {
        entry.sendFence?.withLock { $0 = false }
        return
      }
      guard entry.proposal == proposal else { return }
      entry.finish(entry.deadline <= clock.nowNanoseconds() ? .expired : .cancelled)
      entries[proposal.sessionID] = entry
    }
  }

  func invalidate(peerID: UUID? = nil, sessionID: UUID? = nil, grantID: UUID? = nil) {
    entries.withLock { entries in
      for (id, entry) in entries where (entry.status == .pending || entry.status == .sending)
        && (peerID == nil || peerID == entry.peerID)
        && (sessionID == nil || sessionID == id)
        && (grantID == nil || grantID == entry.grantID) {
        if entry.status == .sending {
          entry.sendFence?.withLock { $0 = false }
        } else {
          entries[id]?.finish(.cancelled)
        }
      }
    }
  }

  func replacingGrant(
    _ grantID: UUID?, sessionID: UUID, replace: () throws -> MCPSessionGrant
  ) rethrows -> MCPSessionGrant {
    // Replacement invalidates the old grant fence before taking proposal locks.
    let grant = try replace()
    if let grantID {
      entries.withLock { entries in
        guard let entry = entries[sessionID], entry.grantID == grantID else { return }
        entry.sendFence?.withLock { $0 = false }
        if entry.status == .pending { entries[sessionID]?.finish(.cancelled) }
      }
    }
    return grant
  }

  func pending(
    sessions: [MCPLiveSessionRecord], grants: [MCPSessionGrant], prune: Bool = false
  ) -> [MCPSSHProposal] {
    let sessionIDs = Set(sessions.map(\.id))
    let grantIDs = Set(grants.map(\.id))
    return entries.withLock { entries in
      let now = clock.nowNanoseconds()
      var proposals: [MCPSSHProposal] = []
      for (id, entry) in entries {
        if entry.status == .sending {
          if prune, !grantIDs.contains(entry.grantID) {
            entry.sendFence?.withLock { $0 = false }
          }
        } else if prune, !sessionIDs.contains(id) {
          entries[id] = nil
        } else if let proposal = entry.proposal {
          if entry.deadline <= now { entries[id]?.finish(.expired) }
          else if grantIDs.contains(entry.grantID) { proposals.append(proposal) }
          else if prune { entries[id]?.finish(.cancelled) }
        }
      }
      return proposals
    }
  }

  func nextExpiryDelay() -> UInt64? {
    entries.withLock { entries in
      let now = clock.nowNanoseconds()
      for (id, entry) in entries where entry.status == .pending && entry.deadline <= now {
        entries[id]?.finish(.expired)
      }
      return entries.values.filter { $0.status == .pending }.map(\.deadline).min().map { $0 - now }
    }
  }

  func refresh(registry: isolated MCPLiveSessionRegistry) -> (sessions: [MCPLiveSessionRecord], grants: [MCPSessionGrant]) {
    let snapshot = registry.snapshot()
    _ = pending(sessions: snapshot.sessions, grants: snapshot.grants, prune: true)
    return snapshot
  }

  func beginSend(
    _ proposal: MCPSSHProposal, registry: isolated MCPLiveSessionRegistry
  ) -> MCPSSHProposalAuthorization? {
    let session = registry.authorizedSession(
      peerID: proposal.peerID, sessionID: proposal.sessionID, epoch: proposal.epoch,
      requiredCapabilities: MCPToolGate.sshProposalCapabilities
    )
    let grantFence = session?.shareGrantID.flatMap { registry.liveFence(forGrantID: $0) }
    return entries.withLock { entries in
      guard var entry = entries[proposal.sessionID], entry.status == .pending,
            entry.proposal == proposal else { return nil }
      let now = clock.nowNanoseconds()
      guard entry.deadline > now else {
        entries[proposal.sessionID]?.finish(.expired)
        return nil
      }
      guard let session, session.shareGrantID == entry.grantID,
            let grantDeadline = session.shareExpiresAtNanoseconds, grantDeadline > now,
            let grantFence else {
        entries[proposal.sessionID]?.finish(.cancelled)
        return nil
      }
      let sendFence = OSAllocatedUnfairLock(initialState: true)
      let deadline = min(entry.deadline, grantDeadline)
      entry.finish(.sending)
      entry.sendFence = sendFence
      entries[proposal.sessionID] = entry
      return MCPSSHProposalAuthorization(
        grantFence: grantFence, sendFence: sendFence, clock: clock, deadline: deadline
      )
    }
  }

  func finishSend(_ proposal: MCPSSHProposal, result: MCPSSHProposalSendResult) {
    entries.withLock { entries in
      guard var entry = entries[proposal.sessionID], entry.id == proposal.id, entry.status == .sending else { return }
      switch result {
      case .sent: entry.finish(.approvedAndSent)
      case .cancelled: entry.finish(entry.deadline <= clock.nowNanoseconds() ? .expired : .cancelled)
      case .failed, .unfinishedLine, .partialWriteDisconnected: entry.finish(.failed)
      }
      entry.sendFence?.withLock { $0 = false }
      entry.sendFence = nil
      entries[proposal.sessionID] = entry
    }
  }
}
