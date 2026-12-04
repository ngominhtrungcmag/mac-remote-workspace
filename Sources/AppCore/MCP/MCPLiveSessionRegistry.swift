import Foundation
import os

public enum MCPLiveSessionProtocol: String, Equatable, Sendable { case ssh, rdp }
public enum MCPLiveSessionState: String, Equatable, Sendable { case connecting, connected, disconnected }

public struct MCPLiveSessionRecord: Identifiable, Equatable, Sendable {
  public let sessionID: UUID
  public var id: UUID { sessionID }
  public var epoch: UUID
  public let protocolKind: MCPLiveSessionProtocol
  public var state: MCPLiveSessionState
  public var sharingAlias: String
  public var environmentTag: String?
  public var isViewOnly: Bool
  public var sharedCapabilities: Set<MCPCapability> = []
  public var shareExpiresAtNanoseconds: UInt64?
  public var shareExpiresAtDate: Date?
  var shareGrantID: UUID?
}

public struct MCPSessionGrant: Identifiable, Equatable, Sendable {
  public let grantID: UUID
  public var id: UUID { grantID }
  public let peerID: UUID
  public let sessionID: UUID
  public let epoch: UUID
  public fileprivate(set) var capabilities: Set<MCPCapability>
  public var remainingLeaseAllowance: Int
  public let expiresAtNanoseconds: UInt64
  public let expiresAtDate: Date
}

public actor MCPLiveSessionRegistry {
  public enum SharingError: Error, Equatable {
    case peerNotApproved
    case sessionNotConnected, staleEpoch, invalidDuration, metadataRequired, productionOverrideRequired, viewOnly
    case invalidCapabilities
  }

  private let clock: any MCPMonotonicClock
  private var grants: [UUID: MCPSessionGrant] = [:]
  private var grantFences: [UUID: OSAllocatedUnfairLock<Bool>] = [:]
  struct RDPFrameProvider: Sendable {
    let session: NativeRdpSession
    let epochIsLive: OSAllocatedUnfairLock<Bool>
  }

  private let rdpLocalInputReaders = OSAllocatedUnfairLock<[UUID: @Sendable () -> UInt64]>(initialState: [:])
  private var rdpFrameProviders: [UUID: RDPFrameProvider] = [:]
  private var sessions: [UUID: MCPLiveSessionRecord] = [:]
  private var observers: [UUID: AsyncStream<Void>.Continuation] = [:]
  private var expiryTask: Task<Void, Never>?

  public init(clock: any MCPMonotonicClock = SystemMCPMonotonicClock()) {
    self.clock = clock
  }

  @discardableResult
  public func register(
    protocolKind: MCPLiveSessionProtocol, sharingAlias: String? = nil,
    environmentTag: String? = nil, isViewOnly: Bool = false
  ) -> MCPLiveSessionRecord {
    let scalars = (sharingAlias ?? "").unicodeScalars.lazy.filter {
      !CharacterSet.controlCharacters.contains($0) && !CharacterSet.newlines.contains($0)
    }.prefix(80)
    let alias = String(String.UnicodeScalarView(scalars)).trimmingCharacters(in: .whitespaces)
    let record = MCPLiveSessionRecord(
      sessionID: UUID(), epoch: UUID(), protocolKind: protocolKind, state: .connecting,
      sharingAlias: alias.isEmpty ? "\(protocolKind.rawValue.uppercased()) Session" : alias,
      environmentTag: environmentTag, isViewOnly: isViewOnly
    )
    sessions[record.sessionID] = record
    notify()
    return record
  }

  public func updateState(
    sessionID: UUID, state: MCPLiveSessionState, newEpoch: UUID? = nil,
    rdpSession: NativeRdpSession? = nil, epochIsLive: OSAllocatedUnfairLock<Bool>? = nil,
    isViewOnly: Bool? = nil
  ) {
    guard var record = sessions[sessionID] else { return }
    if state != .connected || record.state != .connected || (newEpoch != nil && newEpoch != record.epoch) {
      record.epoch = newEpoch ?? UUID()
      removeGrants { $0.sessionID == sessionID }
      rdpFrameProviders[sessionID] = nil
      if state == .connected, record.protocolKind == .rdp, let rdpSession, let epochIsLive {
        rdpFrameProviders[sessionID] = .init(session: rdpSession, epochIsLive: epochIsLive)
      }
    }
    if state == .connected, record.protocolKind == .rdp, let rdpSession {
      rdpLocalInputReaders.withLock { $0[sessionID] = { rdpSession.localInputGeneration } }
    } else if state != .connected || rdpFrameProviders[sessionID] == nil {
      rdpLocalInputReaders.withLock { $0[sessionID] = nil }
    }
    record.state = state
    sessions[sessionID] = record
    if let isViewOnly, record.isViewOnly != isViewOnly {
      updateViewOnly(sessionID: sessionID, isViewOnly: isViewOnly)
    } else {
      notify()
    }
  }

  nonisolated func currentRDPLocalInputGeneration(sessionID: UUID) -> UInt64? {
    rdpLocalInputReaders.withLock { $0[sessionID]?() }
  }

  @discardableResult
  public func updateViewOnly(sessionID: UUID, isViewOnly: Bool) -> [MCPSessionGrant] {
    guard var session = sessions[sessionID], session.isViewOnly != isViewOnly else { return [] }
    session.isViewOnly = isViewOnly
    sessions[sessionID] = session
    if isViewOnly { return stripRDPInput(sessionID: sessionID) }
    notify()
    return []
  }

  @discardableResult
  func stripRDPInput(sessionID: UUID? = nil) -> [MCPSessionGrant] {
    let affected = grants.values.filter {
      $0.capabilities.contains(.rdpInput) && (sessionID == nil || $0.sessionID == sessionID)
    }
    for var grant in affected {
      grant.capabilities.remove(.rdpInput)
      grant.remainingLeaseAllowance = 0
      grants[grant.id] = grant
      grantFences[grant.id]?.withLock { $0 = false }
      grantFences[grant.id] = OSAllocatedUnfairLock(initialState: true)
    }
    notify()
    return affected
  }

  public func activeGrant(peerID: UUID, sessionID: UUID, epoch: UUID) -> MCPSessionGrant? {
    let now = clock.nowNanoseconds()
    return grants.values.first {
      $0.peerID == peerID && $0.sessionID == sessionID && $0.epoch == epoch
        && sharedRecord(for: $0, now: now) != nil
    }
  }

  public func consumeLeaseAllowance(grantID: UUID) -> Bool {
    guard var grant = grants[grantID], grant.remainingLeaseAllowance == 1,
          grant.capabilities.contains(.rdpInput),
          sharedRecord(for: grant, now: clock.nowNanoseconds()) != nil else { return false }
    grant.remainingLeaseAllowance = 0
    grants[grantID] = grant
    notify()
    return true
  }

  public func restoreLeaseAllowance(grantID: UUID) {
    guard var grant = grants[grantID], grant.remainingLeaseAllowance == 0,
          grant.capabilities.contains(.rdpInput),
          sharedRecord(for: grant, now: clock.nowNanoseconds()) != nil else { return }
    grant.remainingLeaseAllowance = 1
    grants[grantID] = grant
    notify()
  }

  public func unregister(sessionID: UUID) {
    guard sessions.removeValue(forKey: sessionID) != nil else { return }
    rdpLocalInputReaders.withLock { $0[sessionID] = nil }
    removeGrants { $0.sessionID == sessionID }
    rdpFrameProviders[sessionID] = nil
    notify()
  }

  func rdpObservation(
    for session: MCPLiveSessionRecord
  ) -> (RDPFrameProvider, OSAllocatedUnfairLock<Bool>, any MCPMonotonicClock)? {
    guard let grantID = session.shareGrantID, let fence = liveFence(forGrantID: grantID),
          let current = sessions[session.id], current.epoch == session.epoch, current.state == .connected,
          let provider = rdpFrameProviders[session.id]
    else { return nil }
    return (provider, fence, clock)
  }

  @discardableResult
  public func grantSession(
    peerID: UUID, sessionID: UUID, expectedEpoch: UUID, capabilities: Set<MCPCapability>, durationSeconds: Int,
    allowProductionOverride: Bool = false
  ) throws -> MCPSessionGrant {
    guard let record = sessions[sessionID], record.state == .connected else {
      throw SharingError.sessionNotConnected
    }
    guard record.epoch == expectedEpoch else { throw SharingError.staleEpoch }
    guard (1...900).contains(durationSeconds) else { throw SharingError.invalidDuration }
    guard capabilities.contains(.sessionMetadata) else { throw SharingError.metadataRequired }
    guard !capabilities.contains(.rdpInput) || capabilities.contains(.rdpSnapshot) else {
      throw SharingError.invalidCapabilities
    }
    let environment = record.environmentTag?.trimmingCharacters(in: .whitespacesAndNewlines)
    let production = AIEnvironmentPolicy(environmentBadge: environment).isProduction
      || environment?.lowercased() == "prod"
    guard !production || allowProductionOverride else { throw SharingError.productionOverrideRequired }
    guard capabilities.isDisjoint(with: [.rdpSnapshot, .rdpInput]) || record.protocolKind == .rdp else {
      throw SharingError.sessionNotConnected
    }
    guard !record.isViewOnly || !capabilities.contains(.rdpInput) else { throw SharingError.viewOnly }
    let (deadline, overflow) = clock.nowNanoseconds().addingReportingOverflow(UInt64(durationSeconds) * 1_000_000_000)
    guard !overflow else { throw SharingError.invalidDuration }
    let grant = MCPSessionGrant(
      grantID: UUID(), peerID: peerID, sessionID: sessionID, epoch: record.epoch, capabilities: capabilities,
      remainingLeaseAllowance: capabilities.contains(.rdpInput) ? 1 : 0,
      expiresAtNanoseconds: deadline, expiresAtDate: Date().addingTimeInterval(Double(durationSeconds))
    )
    removeGrants { $0.peerID == peerID && $0.sessionID == sessionID }
    grants[grant.id] = grant
    grantFences[grant.id] = OSAllocatedUnfairLock(initialState: true)
    notify()
    return grant
  }

  public func revokeGrant(grantID: UUID) {
    if removeGrant(grantID) { notify() }
  }

  public func revokeGrants(peerID: UUID) {
    removeGrants { $0.peerID == peerID }
    notify()
  }

  public func revokeGrants(sessionID: UUID) {
    removeGrants { $0.sessionID == sessionID }
    notify()
  }

  public func revokeAllGrants() {
    removeGrants { _ in true }
    notify()
  }

  func liveFence(forGrantID grantID: UUID) -> OSAllocatedUnfairLock<Bool>? {
    grantFences[grantID]
  }

  @discardableResult
  private func removeGrant(_ grantID: UUID) -> Bool {
    grantFences.removeValue(forKey: grantID)?.withLock { $0 = false }
    return grants.removeValue(forKey: grantID) != nil
  }

  private func removeGrants(where shouldRemove: (MCPSessionGrant) -> Bool) {
    for (id, grant) in grants where shouldRemove(grant) {
      removeGrant(id)
    }
  }

  public func allSessions() -> [MCPLiveSessionRecord] {
    sessions.values.sorted { $0.sessionID.uuidString < $1.sessionID.uuidString }
  }

  public func activeGrants() -> [MCPSessionGrant] {
    let now = clock.nowNanoseconds()
    return grants.values.filter { $0.expiresAtNanoseconds > now }.sorted { $0.id.uuidString < $1.id.uuidString }
  }

  func snapshot() -> (sessions: [MCPLiveSessionRecord], grants: [MCPSessionGrant]) {
    (allSessions(), activeGrants())
  }

  public func sharedSessions(for peerID: UUID) -> [MCPLiveSessionRecord] {
    let now = clock.nowNanoseconds()
    return grants.values.compactMap { grant in
      guard grant.peerID == peerID else { return nil }
      return sharedRecord(for: grant, now: now)
    }.sorted { $0.sessionID.uuidString < $1.sessionID.uuidString }
  }

  public func authorizedSession(
    peerID: UUID, sessionID: UUID, epoch: UUID, requiredCapabilities: Set<MCPCapability>
  ) -> MCPLiveSessionRecord? {
    guard let record = sharedSession(peerID: peerID, sessionID: sessionID), record.epoch == epoch,
          requiredCapabilities.isSubset(of: record.sharedCapabilities) else { return nil }
    return record
  }

  func sharedSession(peerID: UUID, sessionID: UUID) -> MCPLiveSessionRecord? {
    guard let grant = grants.values.first(where: { $0.peerID == peerID && $0.sessionID == sessionID }) else {
      return nil
    }
    return sharedRecord(for: grant, now: clock.nowNanoseconds())
  }

  func revalidateMetadata(_ prepared: [MCPLiveSessionRecord], for peerID: UUID) -> [MCPLiveSessionRecord] {
    let now = clock.nowNanoseconds()
    return prepared.compactMap { session in
      guard let grantID = session.shareGrantID, let grant = grants[grantID],
            grant.peerID == peerID, grant.epoch == session.epoch,
            grant.capabilities.contains(.sessionMetadata) else { return nil }
      return sharedRecord(for: grant, now: now)
    }
  }

  func metadataValidationFence(
    for visible: [MCPLiveSessionRecord],
    additionalLock: (@Sendable (_ body: () -> Int?) -> Int?)? = nil
  ) -> MCPSocketServer.FirstWriteFence? {
    let grantIDs = Set(visible.compactMap(\.shareGrantID))
    let fences = grantIDs.sorted { $0.uuidString < $1.uuidString }.compactMap(liveFence(forGrantID:))
    guard fences.count == visible.count, let deadline = visible.compactMap(\.shareExpiresAtNanoseconds).min(),
          visible.allSatisfy({ $0.shareExpiresAtNanoseconds != nil }) else { return nil }
    let clock = self.clock
    return { write in
      // Use the same lock order for every frame and check expiry after taking all locks.
      func withGrantsLocked(_ index: Int) -> Int? {
        guard index < fences.count else {
          if let additionalLock {
            return additionalLock { clock.nowNanoseconds() < deadline ? write() : nil }
          }
          return clock.nowNanoseconds() < deadline ? write() : nil
        }
        return fences[index].withLockUnchecked { live in
          live ? withGrantsLocked(index + 1) : nil
        }
      }
      return withGrantsLocked(0)
    }
  }

  private func sharedRecord(for grant: MCPSessionGrant, now: UInt64) -> MCPLiveSessionRecord? {
    guard grant.expiresAtNanoseconds > now, var record = sessions[grant.sessionID],
          record.state == .connected, record.epoch == grant.epoch else { return nil }
    record.shareGrantID = grant.id
    record.sharedCapabilities = grant.capabilities
    record.shareExpiresAtNanoseconds = grant.expiresAtNanoseconds
    record.shareExpiresAtDate = grant.expiresAtDate
    return record
  }

  func changes() -> AsyncStream<Void> {
    let id = UUID()
    let (stream, continuation) = AsyncStream<Void>.makeStream(bufferingPolicy: .bufferingNewest(1))
    observers[id] = continuation
    continuation.onTermination = { [weak self] _ in
      Task { await self?.removeObserver(id) }
    }
    continuation.yield(())
    return stream
  }

  private func removeObserver(_ id: UUID) { observers[id] = nil }

  private func notify() {
    let now = clock.nowNanoseconds()
    removeGrants { $0.expiresAtNanoseconds <= now }
    expiryTask?.cancel()
    if let deadline = grants.values.map(\.expiresAtNanoseconds).min() {
      expiryTask = Task { [weak self] in
        do { try await Task.sleep(for: .nanoseconds(Int64(deadline - now))) }
        catch { return }
        await self?.notify()
      }
    }
    for observer in observers.values { observer.yield(()) }
  }
}
