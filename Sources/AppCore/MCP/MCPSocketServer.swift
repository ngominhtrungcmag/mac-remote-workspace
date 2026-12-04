import Darwin
import Dispatch
import Foundation
import Security
import os

public protocol MCPMonotonicClock: Sendable {
  func nowNanoseconds() -> UInt64
}

public struct SystemMCPMonotonicClock: MCPMonotonicClock {
  public init() {}

  public func nowNanoseconds() -> UInt64 { DispatchTime.now().uptimeNanoseconds }
}

public struct MCPSocketLimits: Equatable, Sendable {
  public var maxIncomingFrameBytes: Int
  public var maxTotalConnections: Int
  public var maxUnauthenticatedConnections: Int
  public var handshakeDeadlineSeconds: Double
  public var frameAssemblyDeadlineSeconds: Double
  public var maxOutboundQueuedFrames: Int
  public var maxOutboundQueuedBytes: Int
  public var outboundWriteDeadlineSeconds: Double

  public init(
    maxIncomingFrameBytes: Int = 65_536, maxTotalConnections: Int = 8, maxUnauthenticatedConnections: Int = 2,
    handshakeDeadlineSeconds: Double = 5, frameAssemblyDeadlineSeconds: Double = 5,
    maxOutboundQueuedFrames: Int = 16, maxOutboundQueuedBytes: Int = 1_048_576,
    outboundWriteDeadlineSeconds: Double = 5
  ) {
    self.maxIncomingFrameBytes = maxIncomingFrameBytes
    self.maxTotalConnections = maxTotalConnections
    self.maxUnauthenticatedConnections = maxUnauthenticatedConnections
    self.handshakeDeadlineSeconds = handshakeDeadlineSeconds
    self.frameAssemblyDeadlineSeconds = frameAssemblyDeadlineSeconds
    self.maxOutboundQueuedFrames = maxOutboundQueuedFrames
    self.maxOutboundQueuedBytes = maxOutboundQueuedBytes
    self.outboundWriteDeadlineSeconds = outboundWriteDeadlineSeconds
  }
}

public struct MCPAuthenticatedPeer: Equatable, Sendable {
  /// Process attribution for display only.
  public let executablePath: String
  public let isVerifiedHelper: Bool
  public let peerCDHash: Data?

  public init(executablePath: String, isVerifiedHelper: Bool = false, peerCDHash: Data? = nil) {
    self.executablePath = executablePath
    self.isVerifiedHelper = isVerifiedHelper
    self.peerCDHash = peerCDHash
  }
}

public protocol MCPPeerAuthenticator: Sendable {
  func authenticate(socketFD: Int32) -> MCPAuthenticatedPeer?
}

public struct DarwinMCPPeerAuthenticator: MCPPeerAuthenticator {
  private static let bundledHelperURL = Bundle.main.executableURL?
    .deletingLastPathComponent().appendingPathComponent("mrw-mcp")

  private let pinnedHelperCDHash: Data?
  private let appTeamIdentifier: String?

  #if DEBUG
  private var testPeerVerifier: (@Sendable (audit_token_t) -> Bool)?

  init(testPeerVerifier: @escaping @Sendable (audit_token_t) -> Bool) {
    self.init()
    if let url = Self.bundledHelperURL, FileManager.default.fileExists(atPath: url.path) { return }
    self.testPeerVerifier = testPeerVerifier
  }
  #endif

  public init() {
    self.init(expectedHelperURL: Self.bundledHelperURL)
  }

  init(expectedHelperURL: URL?) {
    let appIdentity = Bundle.main.executableURL.flatMap { Self.signingIdentity(at: $0) }
    pinnedHelperCDHash = appIdentity == nil ? nil : expectedHelperURL.flatMap { Self.signingIdentity(at: $0)?.cdhash }
    appTeamIdentifier = appIdentity?.teamIdentifier
  }

  static func signingIdentity(at url: URL) -> (cdhash: Data, teamIdentifier: String?)? {
    var code: SecStaticCode?
    guard SecStaticCodeCreateWithPath(url as CFURL, [], &code) == errSecSuccess, let code else { return nil }
    return signingIdentity(of: code)
  }

  private static func signingIdentity(of code: SecStaticCode) -> (cdhash: Data, teamIdentifier: String?)? {
    var information: CFDictionary?
    guard SecCodeCopySigningInformation(code, SecCSFlags(rawValue: kSecCSSigningInformation), &information)
            == errSecSuccess,
          let fields = information as? [String: Any],
          let cdhash = fields[kSecCodeInfoUnique as String] as? Data, !cdhash.isEmpty else { return nil }
    let team = fields[kSecCodeInfoTeamIdentifier as String] as? String
    return (cdhash, team?.isEmpty == false ? team : nil)
  }

  public func authenticate(socketFD: Int32) -> MCPAuthenticatedPeer? {
    var uid: uid_t = 0
    var gid: gid_t = 0
    guard getpeereid(socketFD, &uid, &gid) == 0, uid == getuid() else { return nil }

    var auditToken = audit_token_t()
    let tokenSize = MemoryLayout<audit_token_t>.size
    var tokenLength = socklen_t(tokenSize)
    guard getsockopt(socketFD, SOL_LOCAL, LOCAL_PEERTOKEN, &auditToken, &tokenLength) == 0,
          tokenLength == tokenSize else { return nil }

    var pid: pid_t = 0
    var pidLength = socklen_t(MemoryLayout<pid_t>.size)
    if getsockopt(socketFD, SOL_LOCAL, LOCAL_PEERPID, &pid, &pidLength) != 0
        || pidLength != MemoryLayout<pid_t>.size {
      pid = 0
    }

    #if DEBUG
    if let testPeerVerifier {
      guard testPeerVerifier(auditToken), let path = Self.executablePath(pid) else { return nil }
      return .init(executablePath: path)
    }
    #endif

    guard let pinnedHelperCDHash else { return nil }
    let attributes = [kSecGuestAttributeAudit as String: Data(bytes: &auditToken, count: tokenSize)] as CFDictionary
    var code: SecCode?
    var staticCode: SecStaticCode?
    guard SecCodeCopyGuestWithAttributes(nil, attributes, [], &code) == errSecSuccess, let code,
          SecCodeCheckValidity(code, [], nil) == errSecSuccess,
          SecCodeCopyStaticCode(code, [], &staticCode) == errSecSuccess, let staticCode,
          let identity = Self.signingIdentity(of: staticCode), identity.cdhash == pinnedHelperCDHash,
          appTeamIdentifier == nil || identity.teamIdentifier == appTeamIdentifier else { return nil }

    return .init(
      executablePath: Self.parentExecutablePath(pid) ?? Self.executablePath(pid) ?? "mrw-mcp",
      isVerifiedHelper: true, peerCDHash: identity.cdhash
    )
  }

  private static func parentExecutablePath(_ pid: pid_t) -> String? {
    guard pid > 0 else { return nil }
    var info = proc_bsdinfo()
    let size = Int32(MemoryLayout<proc_bsdinfo>.size)
    guard proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, &info, size) == size,
          info.pbi_ppid > 1, let parent = pid_t(exactly: info.pbi_ppid) else { return nil }
    return executablePath(parent)
  }

  private static func executablePath(_ pid: pid_t) -> String? {
    guard pid > 0 else { return nil }
    var buffer = [UInt8](repeating: 0, count: 4 * Int(MAXPATHLEN))
    guard proc_pidpath(pid, &buffer, UInt32(buffer.count)) > 0,
          let end = buffer.firstIndex(of: 0), end > 0,
          let path = String(bytes: buffer[..<end], encoding: .utf8), path.hasPrefix("/") else { return nil }
    return path
  }
}

/// All mutable state and callbacks are confined to one serial queue. Callbacks must return promptly.
public final class MCPSocketServer: @unchecked Sendable {
  public typealias ConnectionID = UUID

  public enum SocketError: Error, LocalizedError {
    case invalidLimits
    case invalidPath
    case unsafeDirectory
    case unsafeEndpoint
    case endpointInUse
    case systemCall(String, Int32)

    public var errorDescription: String? {
      switch self {
      case .invalidLimits: "Invalid MCP socket limits."
      case .invalidPath: "Invalid MCP socket path."
      case .unsafeDirectory: "The MCP socket directory must be an owner-controlled directory."
      case .unsafeEndpoint: "The MCP endpoint must be an owner-controlled Unix socket."
      case .endpointInUse: "The MCP socket is already in use."
      case .systemCall(let operation, let code): "MCP socket \(operation) failed (errno \(code))."
      }
    }
  }

  /// Invoke the supplied write once under authorization, or return nil to discard the pending payload.
  public typealias FirstWriteFence = @Sendable (_ performNonBlockingWrite: () -> Int) -> Int?

  public enum FirstWriteOutcome: Sendable {
    case committed, denied, stopped, discarded
  }

  public enum SendOverflowPolicy: Sendable {
    case disconnect, dropWithoutDisconnect, reservedCleanup
  }

  public enum SendResult: Sendable {
    case enqueued, dropped, disconnected
  }

  private static let reservedCleanupFrames = 2
  private static let maxCleanupIDExpansionFactor = 3
  private static let cleanupReplyEnvelopeBytes = 1_024

  private var reservedCleanupBytes: Int {
    let maxIDBytes = min(
      limits.maxIncomingFrameBytes,
      (Int.max - Self.cleanupReplyEnvelopeBytes) / Self.maxCleanupIDExpansionFactor
    ) * Self.maxCleanupIDExpansionFactor
    let perReplyBytes = maxIDBytes + Self.cleanupReplyEnvelopeBytes
    return min(Self.reservedCleanupFrames, Int.max / max(perReplyBytes, 1)) * perReplyBytes
  }

  private struct OutboundFrame {
    let data: Data
    let queuedAt: UInt64
    let isReservedCleanup: Bool
    var firstWriteFence: FirstWriteFence?
    var fallbackDenialFrame: Data?
    var onFirstWriteOutcome: (@Sendable (FirstWriteOutcome) -> Void)?

    var reservedBytes: Int { max(data.count, fallbackDenialFrame?.count ?? 0) }
  }

  private final class Connection {
    let fd: Int32
    let readSource: DispatchSourceRead
    let writeSource: DispatchSourceWrite
    var cancelledSources = 0
    var writeSuspended = true
    var handshakeStarted: UInt64?
    var frameStarted: UInt64?
    var frame = Data()
    var outbound: [OutboundFrame] = []
    var outboundBytes = 0
    var writeOffset = 0

    init(fd: Int32, queue: DispatchQueue, acceptedAt: UInt64) {
      self.fd = fd
      readSource = DispatchSource.makeReadSource(fileDescriptor: fd, queue: queue)
      writeSource = DispatchSource.makeWriteSource(fileDescriptor: fd, queue: queue)
      handshakeStarted = acceptedAt
    }

    func sourceCancelled() {
      cancelledSources += 1
      if cancelledSources == 2 { close(fd) }
    }
  }

  public let socketPath: String
  private let limits: MCPSocketLimits
  private let clock: any MCPMonotonicClock
  private let authenticator: any MCPPeerAuthenticator
  private let onConnect: @Sendable (ConnectionID, MCPAuthenticatedPeer) -> Void
  private let onLine: @Sendable (ConnectionID, Data) -> Void
  private let onClose: @Sendable (ConnectionID) -> Void
  private let queue = DispatchQueue(label: "mrw.mcp.socket")
  private let outcomeQueue = DispatchQueue(label: "mrw.mcp.socket.outcome")
  private let queueKey = DispatchSpecificKey<UInt8>()
  private static let bindLock = NSLock()
  private let stopOutcome = OSAllocatedUnfairLock<FirstWriteOutcome?>(initialState: nil)
  private var listener: DispatchSourceRead?
  private var timer: DispatchSourceTimer?
  private var boundEndpoint: (directory: Int32, socket: stat)?
  var afterBindHook: (() throws -> Void)?
  private var connections: [ConnectionID: Connection] = [:]

  public init(
    socketPath: String, limits: MCPSocketLimits = .init(),
    clock: any MCPMonotonicClock = SystemMCPMonotonicClock(),
    authenticator: any MCPPeerAuthenticator = DarwinMCPPeerAuthenticator(),
    onConnect: @escaping @Sendable (ConnectionID, MCPAuthenticatedPeer) -> Void = { _, _ in },
    onLine: @escaping @Sendable (ConnectionID, Data) -> Void = { _, _ in },
    onClose: @escaping @Sendable (ConnectionID) -> Void = { _ in }
  ) {
    self.socketPath = socketPath
    self.limits = limits
    self.clock = clock
    self.authenticator = authenticator
    self.onConnect = onConnect
    self.onLine = onLine
    self.onClose = onClose
    queue.setSpecific(key: queueKey, value: 1)
  }

  deinit { stop() }

  public func start() throws {
    try synchronized {
      guard listener == nil else { return }
      guard limits.maxIncomingFrameBytes > 0, limits.maxTotalConnections > 0,
            limits.maxUnauthenticatedConnections > 0, limits.maxOutboundQueuedFrames > 0,
            limits.maxOutboundQueuedBytes > 0,
            [limits.handshakeDeadlineSeconds, limits.frameAssemblyDeadlineSeconds, limits.outboundWriteDeadlineSeconds]
              .allSatisfy({ $0.isFinite && $0 > 0 }) else { throw SocketError.invalidLimits }
      var address = try socketAddress()
      let (directory, parent) = try prepareDirectory()
      guard flock(directory, LOCK_EX | LOCK_NB) == 0 else {
        let lockError = errno
        close(directory)
        throw SocketError.systemCall("lock socket directory", lockError)
      }
      var started = false
      defer {
        if !started {
          _ = flock(directory, LOCK_UN)
          close(directory)
        }
      }
      try removeStaleEndpoint(address: &address, directory: directory, parent: parent)

      let fd = socket(AF_UNIX, SOCK_STREAM, 0)
      guard fd >= 0 else { throw SocketError.systemCall("socket", errno) }
      var createdEndpoint: stat?
      defer {
        if !started {
          close(fd)
          if let createdEndpoint {
            removeEndpoint(in: directory, matching: createdEndpoint)
          }
        }
      }
      guard Self.configure(fd) else { throw SocketError.systemCall("configure", errno) }

      let bindError = try Self.bindLock.withLock {
        let previous = umask(0o077)
        defer { umask(previous) }
        try verifyParent(parent)
        return withUnsafePointer(to: &address) {
          $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
            bind(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size)) == 0 ? nil : errno
          }
        }
      }
      if let bindError { throw SocketError.systemCall("bind", bindError) }

      var createdInDir = stat()
      if fstatat(directory, socketName, &createdInDir, AT_SYMLINK_NOFOLLOW) == 0,
         Self.isOwnedSocket(createdInDir) {
        createdEndpoint = createdInDir
      }
      try afterBindHook?()
      try verifyParent(parent)
      guard let createdEndpoint, Self.sameFile(try verifiedEndpoint(in: directory), createdEndpoint) else {
        throw SocketError.unsafeEndpoint
      }
      guard fchmodat(directory, socketName, 0o600, AT_SYMLINK_NOFOLLOW) == 0 else {
        throw SocketError.systemCall("fchmodat", errno)
      }
      guard listen(fd, SOMAXCONN) == 0 else { throw SocketError.systemCall("listen", errno) }

      let source = DispatchSource.makeReadSource(fileDescriptor: fd, queue: queue)
      let listenerID = UUID()
      self.listenerID = listenerID
      source.setEventHandler { [weak self] in
        guard let self, self.listenerID == listenerID else { return }
        self.acceptConnections(fd, listenerID: listenerID)
      }
      source.setCancelHandler { close(fd) }
      listener = source
      source.activate()

      let timer = DispatchSource.makeTimerSource(queue: queue)
      timer.schedule(deadline: .now() + .milliseconds(50), repeating: .milliseconds(50), leeway: .milliseconds(5))
      timer.setEventHandler { [weak self] in self?.sweepDeadlines() }
      self.timer = timer
      timer.activate()
      boundEndpoint = (directory, createdEndpoint)
      stopOutcome.withLock { $0 = nil }
      started = true
    }
  }

  private var listenerID: UUID?

  public func stop(emergency: Bool = false) {
    stopOutcome.withLock { $0 = emergency ? .stopped : .discarded }
    synchronized {
      timer?.cancel()
      timer = nil
      listenerID = nil
      listener?.cancel()
      listener = nil
      removeBoundEndpoint()
      let ids = Array(connections.keys)
      for id in ids { disconnect(id) }
    }
  }

  /// Call after a successful protocol initialize response.
  public func markAuthenticated(_ id: ConnectionID) {
    synchronized {
      guard let connection = connections[id], checkDeadlines(id, connection) else { return }
      connection.handshakeStarted = nil
    }
  }

  public func disconnect(_ id: ConnectionID) {
    synchronized {
      guard let connection = connections.removeValue(forKey: id) else { return }
      _ = shutdown(connection.fd, SHUT_RDWR)
      connection.readSource.cancel()
      connection.writeSource.cancel()
      if connection.writeSuspended { connection.writeSource.resume() }
      let outcome = stopOutcome.withLock { $0 } ?? .discarded
      for index in connection.outbound.indices {
        dispatchOutcome(outcome, for: &connection.outbound[index])
      }
      onClose(id)
    }
  }

  public func sweepDeadlines() {
    synchronized {
      for id in Array(connections.keys) {
        if let connection = connections[id] { _ = checkDeadlines(id, connection) }
      }
    }
  }

  /// Enqueues one JSON payload and its newline. The overflow policy controls admission when full.
  /// Reserved cleanup replies can use extra capacity and prevent overflow disconnection while queued.
  /// The outcome callback resolves asynchronously on the outcome queue, even if enqueue fails.
  @discardableResult
  public func send(
    _ line: Data, to id: ConnectionID, firstWriteFence: FirstWriteFence? = nil, fallbackDenialFrame: Data? = nil,
    overflowPolicy: SendOverflowPolicy = .disconnect,
    onFirstWriteOutcome: (@Sendable (FirstWriteOutcome) -> Void)? = nil
  ) -> Bool {
    sendWithResult(line, to: id, firstWriteFence: firstWriteFence, fallbackDenialFrame: fallbackDenialFrame,
                   overflowPolicy: overflowPolicy, onFirstWriteOutcome: onFirstWriteOutcome) == .enqueued
  }

  public func sendWithResult(
    _ line: Data, to id: ConnectionID, firstWriteFence: FirstWriteFence? = nil, fallbackDenialFrame: Data? = nil,
    overflowPolicy: SendOverflowPolicy = .disconnect,
    onFirstWriteOutcome: (@Sendable (FirstWriteOutcome) -> Void)? = nil
  ) -> SendResult {
    synchronized {
      var data = line
      data.append(10)
      var denial = fallbackDenialFrame
      denial?.append(10)
      var frame = OutboundFrame(data: data, queuedAt: clock.nowNanoseconds(),
                                isReservedCleanup: overflowPolicy == .reservedCleanup,
                                firstWriteFence: firstWriteFence, fallbackDenialFrame: denial,
                                onFirstWriteOutcome: onFirstWriteOutcome)
      guard let connection = connections[id], checkDeadlines(id, connection) else {
        dispatchOutcome(.discarded, for: &frame)
        return .disconnected
      }
      let maxFrames = limits.maxOutboundQueuedFrames +
        (overflowPolicy == .reservedCleanup ? min(Self.reservedCleanupFrames, Int.max - limits.maxOutboundQueuedFrames) : 0)
      let maxBytes = limits.maxOutboundQueuedBytes +
        (overflowPolicy == .reservedCleanup ? min(reservedCleanupBytes, Int.max - limits.maxOutboundQueuedBytes) : 0)
      guard connection.outbound.count < maxFrames, connection.outboundBytes <= maxBytes,
            frame.reservedBytes <= maxBytes - connection.outboundBytes else {
        if overflowPolicy == .disconnect, !connection.outbound.contains(where: \.isReservedCleanup) {
          disconnect(id)
          dispatchOutcome(.discarded, for: &frame)
          return .disconnected
        }
        dispatchOutcome(.discarded, for: &frame)
        return .dropped
      }
      connection.outbound.append(frame)
      connection.outboundBytes += frame.reservedBytes
      resumeWrites(connection)
      return .enqueued
    }
  }

  private func dispatchOutcome(_ outcome: FirstWriteOutcome, for frame: inout OutboundFrame) {
    guard let callback = frame.onFirstWriteOutcome else { return }
    frame.onFirstWriteOutcome = nil
    outcomeQueue.async { callback(outcome) }
  }

  #if DEBUG
  private var simulateFencedWriteBackpressure = false
  private var writesPaused = false

  func outboundQueuedFrameCountForTesting(_ id: ConnectionID) -> Int {
    synchronized { connections[id]?.outbound.count ?? 0 }
  }

  func outboundQueuedByteCountForTesting(_ id: ConnectionID) -> Int {
    synchronized { connections[id]?.outboundBytes ?? 0 }
  }

  func pauseWritesForTesting(_ paused: Bool) {
    synchronized {
      writesPaused = paused
      for connection in connections.values {
        if paused, !connection.writeSuspended {
          connection.writeSource.suspend()
          connection.writeSuspended = true
        } else if !paused, !connection.outbound.isEmpty {
          resumeWrites(connection)
        }
      }
    }
  }

  func pauseAfterNextFencedWriteEAGAINForTesting() {
    synchronized { simulateFencedWriteBackpressure = true }
  }

  var writesPausedForTesting: Bool { synchronized { writesPaused } }

  func hasQueuedFencedFrameForTesting(_ id: ConnectionID) -> Bool {
    synchronized { connections[id]?.outbound.contains { $0.firstWriteFence != nil } ?? false }
  }
  #endif

  private func resumeWrites(_ connection: Connection) {
    #if DEBUG
    guard !writesPaused else { return }
    #endif
    if connection.writeSuspended {
      connection.writeSuspended = false
      connection.writeSource.resume()
    }
  }

  func bufferedIncomingBytes(for id: ConnectionID) -> Int? {
    synchronized { connections[id]?.frame.count }
  }

  private func synchronized<T>(_ work: () throws -> T) rethrows -> T {
    if DispatchQueue.getSpecific(key: queueKey) != nil { return try work() }
    return try queue.sync(execute: work)
  }

  private func acceptConnections(_ fd: Int32, listenerID: UUID) {
    for _ in 0..<16 {
      guard self.listenerID == listenerID else { return }
      let client = accept(fd, nil, nil)
      if client < 0 {
        if errno == EINTR { continue }
        return
      }
      let acceptedAt = clock.nowNanoseconds()
      guard connections.count < limits.maxTotalConnections,
            connections.values.lazy.filter({ $0.handshakeStarted != nil }).count < limits.maxUnauthenticatedConnections,
            Self.configure(client),
            let peer = authenticator.authenticate(socketFD: client), !peer.executablePath.isEmpty,
            !expired(acceptedAt, at: clock.nowNanoseconds(), after: limits.handshakeDeadlineSeconds) else {
        close(client)
        continue
      }
      let id = UUID()
      let connection = Connection(fd: client, queue: queue, acceptedAt: acceptedAt)
      connections[id] = connection
      connection.readSource.setEventHandler { [weak self] in self?.readFrames(id) }
      connection.writeSource.setEventHandler { [weak self] in self?.writeFrames(id) }
      connection.readSource.setCancelHandler { [connection] in connection.sourceCancelled() }
      connection.writeSource.setCancelHandler { [connection] in connection.sourceCancelled() }
      connection.readSource.activate()
      onConnect(id, peer)
    }
  }

  private func readFrames(_ id: ConnectionID) {
    guard let connection = connections[id], checkDeadlines(id, connection) else { return }
    var buffer = [UInt8](repeating: 0, count: 4096)
    let count = read(connection.fd, &buffer, buffer.count)
    if count <= 0 {
      if count == 0 || (errno != EAGAIN && errno != EWOULDBLOCK && errno != EINTR) { disconnect(id) }
      return
    }

    var start = 0
    while start < count {
      guard connections[id] != nil, checkDeadlines(id, connection) else { return }
      let newline = buffer[start..<count].firstIndex(of: 10)
      let end = newline ?? count
      guard end - start <= limits.maxIncomingFrameBytes - connection.frame.count else {
        disconnect(id)
        return
      }
      connection.frame.append(contentsOf: buffer[start..<end])
      guard let newline else {
        if connection.frameStarted == nil { connection.frameStarted = clock.nowNanoseconds() }
        return
      }
      let frame = connection.frame
      connection.frame = Data()
      connection.frameStarted = nil
      onLine(id, frame)
      start = newline + 1
    }
  }

  private func writeFrames(_ id: ConnectionID) {
    #if DEBUG
    guard !writesPaused else { return }
    #endif
    guard let connection = connections[id] else { return }
    while let frame = connection.outbound.first, checkDeadlines(id, connection) {
      var writeError: Int32 = 0
      #if DEBUG
      var simulatedEAGAIN = false
      #endif
      func write() -> Int {
        #if DEBUG
        if simulateFencedWriteBackpressure, connection.writeOffset == 0, frame.firstWriteFence != nil {
          simulateFencedWriteBackpressure = false
          simulatedEAGAIN = true
          writeError = EAGAIN
          return -1
        }
        #endif
        let count = frame.data.withUnsafeBytes {
          Darwin.write(connection.fd, $0.baseAddress?.advanced(by: connection.writeOffset), $0.count - connection.writeOffset)
        }
        if count < 0 { writeError = errno }
        return count
      }
      let count: Int
      if connection.writeOffset == 0, let fence = frame.firstWriteFence {
        let written = stopOutcome.withLockUnchecked { outcome in outcome == nil ? fence(write) : nil }
        guard let written else {
          guard stopOutcome.withLock({ $0 }) == nil, let denial = frame.fallbackDenialFrame else {
            disconnect(id)
            return
          }
          dispatchOutcome(.denied, for: &connection.outbound[0])
          connection.outbound[0] = OutboundFrame(
            data: denial, queuedAt: frame.queuedAt, isReservedCleanup: frame.isReservedCleanup
          )
          connection.outboundBytes += denial.count - frame.reservedBytes
          continue
        }
        count = written
      } else {
        guard let written = stopOutcome.withLockUnchecked({ outcome in outcome == nil ? write() : nil }) else {
          disconnect(id)
          return
        }
        count = written
      }
      if count < 0, writeError == EINTR || writeError == EAGAIN || writeError == EWOULDBLOCK {
        #if DEBUG
        if simulatedEAGAIN { pauseWritesForTesting(true) }
        #endif
        return
      }
      guard count > 0 else {
        disconnect(id)
        return
      }
      dispatchOutcome(.committed, for: &connection.outbound[0])
      connection.writeOffset += count
      if connection.writeOffset == frame.data.count {
        connection.outboundBytes -= frame.reservedBytes
        connection.outbound.removeFirst()
        connection.writeOffset = 0
      }
    }
    if connections[id] != nil {
      connection.writeSource.suspend()
      connection.writeSuspended = true
    }
  }

  private func checkDeadlines(_ id: ConnectionID, _ connection: Connection) -> Bool {
    let now = clock.nowNanoseconds()
    if expired(connection.handshakeStarted, at: now, after: limits.handshakeDeadlineSeconds)
      || expired(connection.frameStarted, at: now, after: limits.frameAssemblyDeadlineSeconds)
      || expired(connection.outbound.first?.queuedAt, at: now, after: limits.outboundWriteDeadlineSeconds) {
      disconnect(id)
      return false
    }
    return true
  }

  private func expired(_ start: UInt64?, at now: UInt64, after seconds: Double) -> Bool {
    guard let start, now >= start else { return false }
    return Double(now - start) >= seconds * 1_000_000_000
  }

  private func socketAddress() throws -> sockaddr_un {
    var address = sockaddr_un()
    let bytes = socketPath.utf8CString
    guard socketPath.hasPrefix("/"), !socketPath.hasSuffix("/"), !socketPath.utf8.contains(0),
          bytes.count <= MemoryLayout.size(ofValue: address.sun_path) else { throw SocketError.invalidPath }
    address.sun_len = UInt8(MemoryLayout<sockaddr_un>.size)
    address.sun_family = sa_family_t(AF_UNIX)
    withUnsafeMutableBytes(of: &address.sun_path) { destination in
      bytes.withUnsafeBytes { destination.copyBytes(from: $0) }
    }
    return address
  }

  private var parentPath: String { (socketPath as NSString).deletingLastPathComponent }
  private var socketName: String { (socketPath as NSString).lastPathComponent }

  private func prepareDirectory() throws -> (Int32, stat) {
    var info = stat()
    if lstat(parentPath, &info) != 0, errno == ENOENT,
       mkdir(parentPath, 0o700) != 0, errno != EEXIST {
      throw SocketError.systemCall("mkdir", errno)
    }
    let fd = open(parentPath, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
    guard fd >= 0 else { throw SocketError.unsafeDirectory }
    var prepared = false
    defer { if !prepared { close(fd) } }
    var opened = stat()
    guard fstat(fd, &opened) == 0, opened.st_uid == getuid(), opened.st_mode & 0o777 == 0o700 else {
      throw SocketError.unsafeDirectory
    }
    try verifyParent(opened)
    prepared = true
    return (fd, opened)
  }

  private func verifyParent(_ expected: stat) throws {
    var current = stat()
    guard lstat(parentPath, &current) == 0, Self.sameFile(current, expected),
          current.st_mode & S_IFMT == S_IFDIR, current.st_uid == getuid(), current.st_mode & 0o777 == 0o700 else {
      throw SocketError.unsafeDirectory
    }
  }

  private func verifiedEndpoint(in directory: Int32) throws -> stat {
    var relative = stat()
    var absolute = stat()
    guard fstatat(directory, socketName, &relative, AT_SYMLINK_NOFOLLOW) == 0,
          lstat(socketPath, &absolute) == 0, Self.isOwnedSocket(relative), Self.isOwnedSocket(absolute),
          Self.sameFile(relative, absolute) else {
      throw SocketError.unsafeEndpoint
    }
    return relative
  }

  private func removeStaleEndpoint(address: inout sockaddr_un, directory: Int32, parent: stat) throws {
    var original = stat()
    if fstatat(directory, socketName, &original, AT_SYMLINK_NOFOLLOW) != 0 {
      if errno == ENOENT { return }
      throw SocketError.systemCall("fstatat", errno)
    }
    guard Self.isOwnedSocket(original) else { throw SocketError.unsafeEndpoint }

    let probe = socket(AF_UNIX, SOCK_STREAM, 0)
    guard probe >= 0 else { throw SocketError.systemCall("socket", errno) }
    defer { close(probe) }
    guard Self.configure(probe) else { throw SocketError.systemCall("configure", errno) }
    try verifyParent(parent)
    guard Self.sameFile(try verifiedEndpoint(in: directory), original) else {
      throw SocketError.unsafeEndpoint
    }
    let result = withUnsafePointer(to: &address) {
      $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
        connect(probe, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
      }
    }
    guard result == -1, errno == ECONNREFUSED else { throw SocketError.endpointInUse }
    try verifyParent(parent)
    guard Self.sameFile(try verifiedEndpoint(in: directory), original) else {
      throw SocketError.unsafeEndpoint
    }
    guard unlinkat(directory, socketName, 0) == 0 else { throw SocketError.systemCall("unlinkat", errno) }
  }

  private func removeBoundEndpoint() {
    guard let boundEndpoint else { return }
    self.boundEndpoint = nil
    removeEndpoint(in: boundEndpoint.directory, matching: boundEndpoint.socket)
    _ = flock(boundEndpoint.directory, LOCK_UN)
    close(boundEndpoint.directory)
  }

  private func removeEndpoint(in directory: Int32, matching expected: stat) {
    var current = stat()
    if fstatat(directory, socketName, &current, AT_SYMLINK_NOFOLLOW) == 0,
       Self.isOwnedSocket(current), Self.sameFile(expected, current) {
      _ = unlinkat(directory, socketName, 0)
    }
  }

  private static func sameFile(_ first: stat, _ second: stat) -> Bool {
    first.st_dev == second.st_dev && first.st_ino == second.st_ino
  }

  private static func isOwnedSocket(_ info: stat) -> Bool {
    info.st_mode & S_IFMT == S_IFSOCK && info.st_uid == getuid()
  }

  private static func configure(_ fd: Int32) -> Bool {
    var noSignal: Int32 = 1
    return fcntl(fd, F_SETFL, O_NONBLOCK) == 0 && fcntl(fd, F_SETFD, FD_CLOEXEC) == 0
      && setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &noSignal, socklen_t(MemoryLayout<Int32>.size)) == 0
  }
}
