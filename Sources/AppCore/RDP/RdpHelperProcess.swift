import AppKit
import Darwin
import Foundation

public enum RdpInputDispatchOutcome: Equatable, Sendable {
  case notDispatched
  case dispatched
  case timedOut
  case uncertain
  case staleObservation
  case unauthorized
}

/// App-side handle of one `RdpSessionHelper` child process (replaces the in-process FreeRDP client).
/// Watchdog: when the socket hits EOF without an `ended` message the helper crashed -> `onCrash`.
final class RdpHelperProcess: @unchecked Sendable {
  struct Callbacks {
    /// Runs on the reader thread: must not block. Answer with `sendTrust`.
    var onCertificate: @Sendable (RdpCertificateRecord, _ changed: Bool) -> Void
    var onConnected: @Sendable () -> Void
    var onFrame: @Sendable (RdpFramebuffer) -> Void
    var onEnded: @Sendable (_ lastErrorCode: UInt32, _ message: String, _ connected: Bool) -> Void
    /// Helper vanished without reporting an end (crash, kill, bad protocol).
    var onCrash: @Sendable (_ wasConnected: Bool) -> Void
    var onClipboardStatus: (@Sendable (String, Bool) -> Void)? = nil
    var onInputSendFailed: @Sendable (RdpHelperMessage, UInt64?) -> Void = { _, _ in }
  }

  /// Helper binary lives next to the app executable (Contents/MacOS). Under `swift test` the
  /// executable is Xcode's xctest tool, so also look beside the loaded .xctest bundle.
  static func defaultHelperURL() -> URL? {
    guard let dir = Bundle.main.executableURL?.deletingLastPathComponent() else { return nil }
    let testDirs = Bundle.allBundles.filter { $0.bundleURL.pathExtension == "xctest" }
      .map { $0.bundleURL.deletingLastPathComponent() }
    return ([dir] + testDirs).map { $0.appendingPathComponent("RdpSessionHelper") }
      .first { FileManager.default.isExecutableFile(atPath: $0.path) }
  }

  private let helperURL: URL
  private let startMessage: RdpHelperMessage
  private let callbacks: Callbacks
  private let process = Process()
  let clipboardDirectory = FileManager.default.temporaryDirectory.appendingPathComponent("mrw-rdp-session-" + UUID().uuidString, isDirectory: true)
  private var clipboardFocused = false
  private var appActive = false
  private let finished = DispatchSemaphore(value: 0)
  private let lock = NSLock()
  private var channel: RdpHelperChannel?
  private let writer = DispatchQueue(label: "mrw.rdp.writer")
  static let maxPendingMessages = 256
  private static let maxCleanupHeadroom = 16
  typealias DeadlineCheck = @Sendable () -> RdpInputDispatchOutcome?
  typealias WriteCommit = @Sendable (DeadlineCheck) -> RdpInputDispatchOutcome
  typealias WriteFence = @Sendable (RdpHelperMessage, WriteCommit) -> RdpInputDispatchOutcome?
  private typealias OutcomeCallback = @Sendable (RdpInputDispatchOutcome) -> Void
  private typealias PendingMessage = (
    message: RdpHelperMessage, mcpFence: UInt64?, batch: DispatchBatch?, onSent: (@Sendable () -> Void)?
  )
  private var pendingMessages: [PendingMessage] = []
  private var pendingCleanupCount = 0
  private var normalPendingCountLocked: Int { pendingMessages.count - pendingCleanupCount }
  private var nextCleanupID: UInt64 = 0
  private var inputCleanupCallbacks: [UInt64: OutcomeCallback] = [:]
  private let awaitsInputAck: Bool
  private var nextMCPBatchID: UInt64 = 0
  private var nextMCPInputID: UInt64 = 0
  private typealias MCPInputCallback = (fence: UInt64, batch: DispatchBatch)
  private var mcpInputCallbacks: [UInt64: MCPInputCallback] = [:]
  private var mcpFenceGeneration: UInt64 = 0
  private var inFlightMCPFence: UInt64?
  private let testSend: (@Sendable (RdpHelperMessage) -> Bool)?
  #if DEBUG
  private var _beforeInFlightCommitForTesting: (@Sendable () -> Void)?
  var beforeInFlightCommitForTesting: (@Sendable () -> Void)? {
    get { lock.withLock { _beforeInFlightCommitForTesting } }
    set { lock.withLock { _beforeInFlightCommitForTesting = newValue } }
  }
  var pendingMCPMessageCountForTesting: Int {
    lock.withLock { pendingMessages.count { $0.mcpFence != nil } }
  }
  #endif
  private var writing = false
  private var outgoingClosed = false
  private var terminationArmed = false
  private var connected = false
  private var ended = false
  private var observers: [NSObjectProtocol] = []

  var processIdentifier: Int32? { lock.withLock { process.isRunning ? process.processIdentifier : nil } }

  convenience init(
    helperURL: URL, host: String, port: Int, resolution: RdpDisplayResolution, sharedFolder: String? = nil,
    options: RdpConnectionOptions = RdpConnectionOptions(), transportHost: String? = nil, transportPort: Int? = nil,
    callbacks: Callbacks
  ) {
    self.init(helperURL: helperURL, host: host, port: port, resolution: resolution, sharedFolder: sharedFolder,
              options: options, transportHost: transportHost, transportPort: transportPort, callbacks: callbacks,
              channel: nil, testSend: nil, awaitsInputAck: true)
  }

  #if DEBUG
  convenience init(
    helperURL: URL, host: String, port: Int, resolution: RdpDisplayResolution, sharedFolder: String? = nil,
    options: RdpConnectionOptions = RdpConnectionOptions(), transportHost: String? = nil, transportPort: Int? = nil,
    callbacks: Callbacks, testChannel: RdpHelperChannel, testSend: (@Sendable (RdpHelperMessage) -> Bool)? = nil,
    awaitsInputAck: Bool = false
  ) {
    self.init(helperURL: helperURL, host: host, port: port, resolution: resolution, sharedFolder: sharedFolder,
              options: options, transportHost: transportHost, transportPort: transportPort, callbacks: callbacks,
              channel: testChannel, testSend: testSend, awaitsInputAck: awaitsInputAck)
  }
  #endif

  private init(
    helperURL: URL, host: String, port: Int, resolution: RdpDisplayResolution, sharedFolder: String?,
    options: RdpConnectionOptions, transportHost: String?, transportPort: Int?, callbacks: Callbacks,
    channel: RdpHelperChannel?, testSend: (@Sendable (RdpHelperMessage) -> Bool)?, awaitsInputAck: Bool
  ) {
    self.helperURL = helperURL
    self.callbacks = callbacks
    self.channel = channel
    self.awaitsInputAck = awaitsInputAck
    self.testSend = testSend
    startMessage = .start(
      host: host, port: port, width: resolution.width, height: resolution.height,
      scaleFactor: resolution.scaleFactor, clipboardDirectory: clipboardDirectory.path,
      sharedFolder: sharedFolder, options: options, transportHost: transportHost, transportPort: transportPort)
  }

  deinit {
    observers.forEach(NotificationCenter.default.removeObserver)
    try? FileManager.default.removeItem(at: clipboardDirectory)
  }

  /// Spawns the helper. Throws if it cannot be launched.
  func start() throws {
    guard mkdir(clipboardDirectory.path, 0o700) == 0 else { throw RdpClipboardFileError.io }
    var fds: [Int32] = [0, 0]
    guard socketpair(AF_UNIX, SOCK_STREAM, 0, &fds) == 0 else {
      throw RdpSessionError.helperProcessFailed("socketpair failed (errno \(errno))")
    }
    // Parent end must not leak into the child, or the child would never see EOF when we die.
    _ = fcntl(fds[0], F_SETFD, FD_CLOEXEC)
    let childEnd = FileHandle(fileDescriptor: fds[1], closeOnDealloc: false)
    process.executableURL = helperURL
    process.arguments = []  // never secrets in argv
    // Pass only safe OS/runtime variables; never leak parent credentials or custom env.
    process.environment = [
      "HOME": NSHomeDirectory(),
      "TMPDIR": NSTemporaryDirectory(),
      "USER": NSUserName(),
      "PATH": "/usr/bin:/bin:/usr/sbin:/sbin",
    ]
    process.standardInput = childEnd
    process.standardOutput = childEnd
    process.standardError = FileHandle.nullDevice
    do {
      try process.run()
    } catch {
      Darwin.close(fds[0])
      Darwin.close(fds[1])
      throw RdpSessionError.helperProcessFailed(error.localizedDescription)
    }
    Darwin.close(fds[1])  // so the child's death is EOF for us
    // Bound socket stalls; a timed-out partial message must close the stream.
    var writeTimeout = timeval(tv_sec: 1, tv_usec: 0)
    _ = setsockopt(fds[0], SOL_SOCKET, SO_SNDTIMEO, &writeTimeout, socklen_t(MemoryLayout<timeval>.size))
    let channel = RdpHelperChannel(fd: fds[0])
    let initialActive = lock.withLock { () -> Bool in
      self.channel = channel
      return appActive && clipboardFocused
    }
    send(startMessage)
    send(.clipboardActive(initialActive))
    if !initialActive {
      send(.cancelClipboardFiles)
    }
    observeAppActivity()

    let thread = Thread { [self] in readLoop(channel) }
    thread.name = "mrw.rdp.helper"
    thread.start()
  }

  private func readLoop(_ channel: RdpHelperChannel, waitForProcess: Bool = true) {
    defer {
      DispatchQueue.main.async { [clipboardDirectory] in
      let urls = NSPasteboard.general.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL] ?? []
      if !urls.isEmpty, urls.allSatisfy({ $0.resolvingSymlinksInPath().path.hasPrefix(clipboardDirectory.resolvingSymlinksInPath().path + "/") }) {
        NSPasteboard.general.clearContents()
      }
      }
      try? FileManager.default.removeItem(at: clipboardDirectory)
      finished.signal()
    }
    while let message = try? channel.receive() {
      switch message {
      case .certificate(let host, let port, let sha, let subject, let issuer, let changed):
        callbacks.onCertificate(
          RdpCertificateRecord(host: host, port: port, sha256Fingerprint: sha, subjectCN: subject, issuerCN: issuer),
          changed)
      case .connected:
        lock.withLock { connected = true }
        callbacks.onConnected()
        pushClipboardActive()
      case .clipboardStatus(let message, let busy):
        callbacks.onClipboardStatus?(message, busy)
      case .frame(let w, let h, let bpr, let data):
        callbacks.onFrame(RdpFramebuffer(width: w, height: h, bytesPerRow: bpr, pixelFormat: .bgra8Unorm, data: data))
      case .inputSendFailed(let message, let mcpFence):
        callbacks.onInputSendFailed(message, mcpFence)
      case .mcpInputResult(let id, let succeeded):
        resolveMCPInput(id: id, succeeded: succeeded)
      case .cleanupInputResult(let id, let succeeded):
        resolveInputCleanup(id: id, succeeded: succeeded)
      case .ended(let code, let text, let wasConnected):
        finishOutgoing()
        callbacks.onEnded(code, text, wasConnected)
        channel.close()
        armTermination(after: 5)
        if waitForProcess { process.waitUntilExit() }
        return
      default:
        break  // app->helper messages are never valid here
      }
    }
    // EOF or protocol violation without `ended`: treat as crash.
    finishOutgoing()
    channel.close()
    armTermination(after: 0)
    if waitForProcess { process.waitUntilExit() }
    let wasConnected = lock.withLock { connected }
    callbacks.onCrash(wasConnected)
  }

  private func observeAppActivity() {
    let nc = NotificationCenter.default
    observers = [
      nc.addObserver(forName: NSApplication.didBecomeActiveNotification, object: nil, queue: nil) { [weak self] _ in
        self?.setAppActive(true)
      },
      nc.addObserver(forName: NSApplication.didResignActiveNotification, object: nil, queue: nil) { [weak self] _ in
        self?.setAppActive(false)
      },
    ]
    DispatchQueue.main.async { [weak self] in self?.setAppActive(NSApp?.isActive ?? false) }
  }

  private func setAppActive(_ active: Bool) {
    lock.withLock { appActive = active }
    pushClipboardActive()
  }

  private func pushClipboardActive() {
    send(.clipboardActive(lock.withLock { appActive && clipboardFocused }))
  }

  func setClipboardFocused(_ focused: Bool) {
    lock.withLock { clipboardFocused = focused }
    pushClipboardActive()
  }

  func cancelClipboardFiles() { send(.cancelClipboardFiles) }

  private static func isPointerMove(_ message: RdpHelperMessage) -> Bool {
    guard case .pointer(_, _, let flags) = message else { return false }
    return RdpPointerFlags.rdpFlags(forButtonFlags: flags) == 0x0800
  }

  private func send(_ message: RdpHelperMessage, onSent: (@Sendable () -> Void)? = nil) {
    lock.lock()
    guard channel != nil, !ended, !outgoingClosed else { lock.unlock(); return }
    if Self.isPointerMove(message), onSent == nil,
      let last = pendingMessages.last, last.mcpFence == nil, last.batch == nil, last.onSent == nil,
      Self.isPointerMove(last.message) {
      pendingMessages[pendingMessages.count - 1] = (message, nil, nil, nil)
      lock.unlock()
      return
    }
    guard normalPendingCountLocked < Self.maxPendingMessages else {
      if Self.isPointerMove(message) { lock.unlock(); return }
      outgoingClosed = true
      lock.unlock()
      finishOutgoing()
      // Losing key/button transitions could leave remote input held: end the session instead.
      armTermination(after: 0)
      return
    }
    pendingMessages.append((message, nil, nil, onSent))
    scheduleWriterLocked()
    lock.unlock()
  }

  func issueMCPFenceGeneration() -> UInt64 {
    lock.withLock {
      mcpFenceGeneration &+= 1
      return mcpFenceGeneration
    }
  }

  func sendMCPInput(
    _ messages: [RdpHelperMessage], fenceGeneration: UInt64, beforeWrite: WriteFence? = nil,
    onOutcome: @escaping @Sendable (RdpInputDispatchOutcome) -> Void
  ) {
    let accepted = lock.withLock {
      guard channel != nil, !ended, !outgoingClosed, fenceGeneration == mcpFenceGeneration,
        !messages.isEmpty,
        messages.count <= Self.maxPendingMessages - normalPendingCountLocked - mcpInputCallbacks.count else { return false }
      nextMCPBatchID &+= 1
      let batch = DispatchBatch(batchID: nextMCPBatchID, count: messages.count, beforeWrite: beforeWrite, onOutcome: onOutcome)
      pendingMessages.append(contentsOf: messages.map { ($0, fenceGeneration, batch, nil) })
      scheduleWriterLocked()
      return true
    }
    if !accepted { onOutcome(.notDispatched) }
  }

  func preemptMCPInput(
    cleanup: [RdpHelperMessage],
    onCleanupOutcome: (@Sendable (RdpInputDispatchOutcome) -> Void)? = nil
  ) -> Bool {
    let (dropped, cleanups, inputs, accepted, terminate) = lock.withLock {
      () -> ([PendingMessage], [UInt64: OutcomeCallback], [UInt64: MCPInputCallback], Bool, Bool) in
      mcpFenceGeneration &+= 1
      let dropped = pendingMessages.filter { $0.mcpFence != nil }
      pendingMessages.removeAll { $0.mcpFence != nil }
      let inputs = takeMCPInputCallbacksLocked()
      guard channel != nil, !ended, !outgoingClosed else { return (dropped, [:], inputs, false, false) }
      if !cleanup.isEmpty {
        guard pendingCleanupCount < Self.maxCleanupHeadroom,
          inputCleanupCallbacks.count < Self.maxPendingMessages else {
          outgoingClosed = true
          let (pending, cleanups, _) = finishOutgoingLocked()
          return (dropped + pending, cleanups, inputs, false, true)
        }
        nextCleanupID &+= 1
        inputCleanupCallbacks[nextCleanupID] = onCleanupOutcome
        pendingMessages.append((.cleanupInput(id: nextCleanupID, messages: cleanup), nil, nil, nil))
        pendingCleanupCount += 1
        scheduleWriterLocked()
      }
      return (dropped, [:], inputs, true, false)
    }
    resolveDropped(dropped)
    for callback in cleanups.values { callback(.uncertain) }
    resolveUnconfirmedInputs(inputs)
    if terminate { armTermination(after: 0) }
    return accepted
  }

  private func scheduleWriterLocked() {
    guard !writing else { return }
    writing = true
    writer.async { [self] in drainMessages() }
  }

  private func takePendingMessagesLocked() -> [PendingMessage] {
    let dropped = pendingMessages
    pendingMessages.removeAll()
    pendingCleanupCount = 0
    return dropped
  }

  private func resolveDropped(_ dropped: [PendingMessage]) {
    for entry in dropped { entry.batch?.record(.notDispatched) }
  }

  private func resolveInputCleanup(id: UInt64, succeeded: Bool) {
    let callback = lock.withLock { inputCleanupCallbacks.removeValue(forKey: id) }
    callback?(succeeded ? .dispatched : .uncertain)
  }

  private func takeMCPInputCallbacksLocked() -> [UInt64: MCPInputCallback] {
    let inputs = mcpInputCallbacks
    mcpInputCallbacks.removeAll()
    return inputs
  }

  private func resolveUnconfirmedInputs(_ inputs: [UInt64: MCPInputCallback]) {
    for entry in inputs.values {
      entry.batch.abort(reason: .uncertain)
      entry.batch.record(.uncertain)
    }
  }

  private func resolveMCPInput(id: UInt64, succeeded: Bool) {
    let resolved: (DispatchBatch, RdpInputDispatchOutcome)? = lock.withLock {
      guard let entry = mcpInputCallbacks.removeValue(forKey: id) else { return nil }
      let outcome: RdpInputDispatchOutcome = succeeded && entry.fence == mcpFenceGeneration ? .dispatched : .uncertain
      return (entry.batch, outcome)
    }
    if let (batch, outcome) = resolved {
      if outcome != .dispatched { batch.abort(reason: outcome) }
      batch.record(outcome)
    }
  }

  private func commitMCPInputLocked(fence: UInt64, batch: DispatchBatch) -> Bool {
    guard mcpInputCallbacks.count < Self.maxPendingMessages else { return false }
    inFlightMCPFence = fence
    batch.markCommitted()
    if awaitsInputAck {
      nextMCPInputID &+= 1
      mcpInputCallbacks[nextMCPInputID] = (fence, batch)
    }
    return true
  }

  #if DEBUG
  var outgoingClosedForTesting: Bool { lock.withLock { outgoingClosed } }

  func finishTestOutgoing() { finishOutgoing() }

  func readTestChannelToEnd(_ channel: RdpHelperChannel) {
    readLoop(channel, waitForProcess: false)
  }

  func deliverTestMessage(_ message: RdpHelperMessage) {
    switch message {
    case .inputSendFailed(let message, let mcpFence):
      callbacks.onInputSendFailed(message, mcpFence)
    case .mcpInputResult(let id, let succeeded):
      resolveMCPInput(id: id, succeeded: succeeded)
    case .cleanupInputResult(let id, let succeeded):
      resolveInputCleanup(id: id, succeeded: succeeded)
    default:
      break
    }
  }
  #endif

  private func finishOutgoing() {
    let (dropped, cleanups, inputs) = lock.withLock { finishOutgoingLocked() }
    resolveDropped(dropped)
    for callback in cleanups.values { callback(.uncertain) }
    resolveUnconfirmedInputs(inputs)
  }

  private func finishOutgoingLocked() -> ([PendingMessage], [UInt64: OutcomeCallback], [UInt64: MCPInputCallback]) {
    ended = true
    let cleanups = inputCleanupCallbacks
    inputCleanupCallbacks.removeAll()
    return (takePendingMessagesLocked(), cleanups, takeMCPInputCallbacksLocked())
  }

  private func drainMessages() {
    while true {
      lock.lock()
      guard let channel, !pendingMessages.isEmpty, !ended, !outgoingClosed else {
        let dropped = takePendingMessagesLocked()
        writing = false
        lock.unlock()
        resolveDropped(dropped)
        return
      }
      let entry = pendingMessages.removeFirst()
      if case .cleanupInput = entry.message { pendingCleanupCount -= 1 }
      if let fence = entry.mcpFence, fence != mcpFenceGeneration {
        lock.unlock()
        entry.batch?.record(.notDispatched)
        continue
      }
      let beforeWrite = entry.batch?.beforeWrite
      if entry.batch?.isAborted == true {
        lock.unlock()
        entry.batch?.record(.notDispatched)
        continue
      }
      if beforeWrite == nil, let fence = entry.mcpFence, let batch = entry.batch,
         !commitMCPInputLocked(fence: fence, batch: batch) {
        lock.unlock()
        batch.abort(reason: .notDispatched)
        batch.record(.notDispatched)
        continue
      }
      lock.unlock()
      if let fence = entry.mcpFence, let batch = entry.batch, let beforeWrite {
        // Authorization and session locks must precede the helper lock.
        let decision = beforeWrite(entry.message) { recheckDeadlines in
          #if DEBUG
          self.beforeInFlightCommitForTesting?()
          #endif
          return self.lock.withLock {
            guard !self.ended, !self.outgoingClosed, fence == self.mcpFenceGeneration else { return .notDispatched }
            if let rejection = recheckDeadlines() { return rejection }
            guard !batch.isAborted else { return .notDispatched }
            return self.commitMCPInputLocked(fence: fence, batch: batch) ? .dispatched : .notDispatched
          }
        } ?? .unauthorized
        if decision != .dispatched {
          entry.batch?.abort(reason: decision)
          entry.batch?.record(decision)
          continue
        }
      }

      // Only the serial writer advances the input ID, at the in-flight commit above.
      let inputID = awaitsInputAck && entry.batch != nil ? lock.withLock { nextMCPInputID } : nil
      let message = if let inputID, let batch = entry.batch, let fence = entry.mcpFence {
        RdpHelperMessage.mcpInput(id: inputID, batchID: batch.batchID, fence: fence, message: entry.message)
      } else {
        entry.message
      }
      let sent = testSend?(message) ?? channel.send(message)
      let (outcome, dropped) = lock.withLock { () -> (RdpInputDispatchOutcome, [PendingMessage]) in
        let preempted = inFlightMCPFence.map { $0 != mcpFenceGeneration } ?? false
        inFlightMCPFence = nil
        if !sent {
          writing = false
          outgoingClosed = true
          return (.uncertain, takePendingMessagesLocked())
        }
        return (preempted ? .uncertain : .dispatched, [])
      }
      if sent { entry.onSent?() }
      if let inputID {
        if outcome == .uncertain { resolveMCPInput(id: inputID, succeeded: false) }
      } else {
        entry.batch?.record(outcome)
      }
      resolveDropped(dropped)
      if !sent {
        finishOutgoing()
        armTermination(after: 0)
        channel.close()
        return
      }
    }
  }

  private final class DispatchBatch: @unchecked Sendable {
    private let lock = NSLock()
    private let onOutcome: OutcomeCallback
    private let count: Int
    private var remaining: Int
    private var committed = 0
    private var dispatched = 0
    private var uncertain = false

    let batchID: UInt64
    let beforeWrite: WriteFence?
    private var aborted = false
    private var firstRejection: RdpInputDispatchOutcome?

    var isAborted: Bool { lock.withLock { aborted } }

    func markCommitted() { lock.withLock { committed += 1 } }

    func abort(reason: RdpInputDispatchOutcome) {
      lock.withLock {
        aborted = true
        preserveRejection(reason)
      }
    }

    private func preserveRejection(_ outcome: RdpInputDispatchOutcome) {
      if firstRejection == nil, outcome == .unauthorized || outcome == .staleObservation || outcome == .timedOut {
        firstRejection = outcome
      }
    }

    init(batchID: UInt64, count: Int, beforeWrite: WriteFence?, onOutcome: @escaping OutcomeCallback) {
      self.batchID = batchID
      self.count = count
      self.beforeWrite = beforeWrite
      remaining = count
      self.onOutcome = onOutcome
    }

    func record(_ outcome: RdpInputDispatchOutcome) {
      let final = lock.withLock { () -> RdpInputDispatchOutcome? in
        preserveRejection(outcome)
        if outcome == .dispatched { dispatched += 1 }
        if outcome == .uncertain { uncertain = true }
        remaining -= 1
        guard remaining == 0 else { return nil }
        if uncertain || (committed > 0 && dispatched < count) { return .uncertain }
        return dispatched == count ? .dispatched : (firstRejection ?? .notDispatched)
      }
      if let final { onOutcome(final) }
    }
  }

  /// Credentials are sent only on acceptance, i.e. after the app's own trust decision.
  func sendTrust(_ credentials: RdpResolvedCredentials?) {
    if let c = credentials {
      send(.trustDecision(accepted: true, username: c.username, domain: c.domain, password: c.password))
    } else {
      send(.trustDecision(accepted: false, username: nil, domain: nil, password: nil))
    }
  }

  func sendKey(_ e: RdpKeyboardEvent) {
    send(.key(scancode: e.scancode, isExtended: e.isExtended, isKeyUp: e.isKeyUp))
  }

  func sendUnicodeKey(codeUnit: UInt16, isKeyUp: Bool) {
    send(.unicodeKey(codeUnit: codeUnit, isKeyUp: isKeyUp))
  }

  func sendPointer(x: UInt16, y: UInt16, buttonFlags: UInt16) {
    send(.pointer(x: x, y: y, buttonFlags: buttonFlags))
  }

  func resize(_ resolution: RdpDisplayResolution, onSent: (@Sendable () -> Void)? = nil) {
    send(.resize(width: resolution.width, height: resolution.height, scaleFactor: resolution.scaleFactor), onSent: onSent)
  }

  /// Asks the helper to stop, then sends TERM at 5 s and KILL after a 0.5 s grace.
  func abort() {
    armTermination(after: 5)
    send(.abort)
  }

  private func armTermination(after delay: TimeInterval) {
    let arm = lock.withLock { () -> Bool in
      guard !terminationArmed else { return false }
      terminationArmed = true
      return true
    }
    guard arm else { return }
    let process = process
    let channel = lock.withLock { channel }
    DispatchQueue.global().asyncAfter(deadline: .now() + delay) {
      if process.isRunning { process.terminate() }
      DispatchQueue.global().asyncAfter(deadline: .now() + 0.5) {
        if process.isRunning { kill(process.processIdentifier, SIGKILL) }
        // A descendant may inherit the socket; release the reader even if it still holds it.
        channel?.close()
      }
    }
  }

  /// Returns false on timeout.
  func waitUntilFinished(timeout: TimeInterval) -> Bool {
    if finished.wait(timeout: .now() + timeout) == .success {
      finished.signal()
      return true
    }
    return false
  }
}
