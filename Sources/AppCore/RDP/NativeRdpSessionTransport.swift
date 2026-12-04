import Foundation

/// Reasons for an RDP session disconnect.
public enum RdpDisconnectReason: Sendable, Equatable {
  case userInitiated
  case networkDrop
  case serverEnded
  case helperCrashed
  case authenticationFailed
  case certificateRejected
}

/// Errors raised by the RDP session transport.
public enum RdpSessionError: Error, Equatable, AppCoreLocalizedError {
  case unavailable
  case invalidEndpoint(String)
  case dnsResolutionFailed(String)
  case tcpConnectionFailed(String)
  case tlsHandshakeFailed(String)
  case certificateMismatch(details: String)
  case credentialUnavailable(String)
  case protocolViolation(String)
  case helperProcessFailed(String)

  public func displayDescription(locale: Locale?) -> String? {
    switch self {
    case .unavailable:
      return AppCoreLocalization.string("Embedded RDP is not available. Use an external RDP client.", locale: locale)
    case .invalidEndpoint(let msg):
      return AppCoreLocalization.format(
        "Invalid RDP endpoint: %1$@", AppCoreLocalization.string(msg, locale: locale), locale: locale)
    case .dnsResolutionFailed(let host):
      return AppCoreLocalization.format("DNS resolution failed for RDP host: %1$@", host, locale: locale)
    case .tcpConnectionFailed(let reason):
      return AppCoreLocalization.format("TCP connection to RDP port failed: %1$@", reason, locale: locale)
    case .tlsHandshakeFailed(let reason):
      return AppCoreLocalization.format("TLS handshake with Windows host failed: %1$@", reason, locale: locale)
    case .certificateMismatch(let details):
      return AppCoreLocalization.format("Strict RDP certificate verification failed: %1$@. Connection blocked.", details, locale: locale)
    case .credentialUnavailable(let reason):
      return AppCoreLocalization.format("RDP credentials unavailable: %1$@", reason, locale: locale)
    case .protocolViolation(let msg):
      return AppCoreLocalization.format(
        "RDP protocol violation: %1$@", AppCoreLocalization.string(msg, locale: locale), locale: locale)
    case .helperProcessFailed(let msg):
      return AppCoreLocalization.format("RDP helper process failure: %1$@", msg, locale: locale)
    }
  }
}

/// Observable lifecycle states of a native RDP session.
public enum NativeRdpSessionState: Sendable, Equatable {
  case idle
  case resolving
  case connecting
  case verifyingCertificate(challenge: RdpCertificateTrustChallenge)
  case authenticating
  case connected
  case interrupted
  case disconnecting
  case disconnected(reason: RdpDisconnectReason)
  case failed(error: RdpSessionError)
}

/// Input and clipboard policy for an RDP session (S1-03, AG-010, AG-012).
/// Reusable gate for both local user input and future supervised agent control.
public enum RdpInputPolicy: String, Codable, Sendable, Equatable, CaseIterable {
  case interactive
  case viewOnly

  public var isViewOnly: Bool { self == .viewOnly }
  public var allowsInput: Bool { self == .interactive }
  public var allowsClipboard: Bool { self == .interactive }
}

/// Configuration required to establish a native RDP session.
public struct RdpSessionConfiguration: Sendable, Equatable {
  public let id: UUID
  public let host: String
  public let port: Int
  public let transportHost: String?
  public let transportPort: Int?
  public let username: String
  public let credentialRefID: String?
  public let options: RdpConnectionOptions
  public let initialResolution: RdpDisplayResolution
  public var inputPolicy: RdpInputPolicy
  /// Mac folder shared with Windows as `\\tsclient\<name>`; nil = no device redirection.
  public var sharedFolderPath: String?

  static func isValidTransport(host: String?, port: Int?) -> Bool {
    guard let port else { return host == nil }
    return host == "127.0.0.1" && (1...65535).contains(port)
  }

  public init(
    id: UUID = UUID(),
    host: String,
    port: Int = 3389,
    username: String,
    credentialRefID: String?,
    initialResolution: RdpDisplayResolution = RdpDisplayResolution(width: 1920, height: 1080, scaleFactor: 100),
    sharedFolderPath: String? = nil,
    options: RdpConnectionOptions = RdpConnectionOptions(),
    inputPolicy: RdpInputPolicy = .interactive,
    transportHost: String? = nil,
    transportPort: Int? = nil
  ) {
    self.id = id
    self.host = host
    self.port = port
    self.transportHost = transportHost
    self.transportPort = transportPort
    self.username = username
    self.credentialRefID = credentialRefID
    self.options = options
    self.initialResolution = options.initialResolution(initialResolution)
    self.inputPolicy = inputPolicy
    self.sharedFolderPath = sharedFolderPath
  }
}

/// Protocol contract for the RDP session transport layer.
public protocol RdpSessionTransport: AnyObject, Sendable {
  var id: UUID { get }
  var state: NativeRdpSessionState { get }
  var inputPolicy: RdpInputPolicy { get }
  var isViewOnly: Bool { get }
  var onStateChange: (@Sendable (NativeRdpSessionState) -> Void)? { get set }
  var onInputPolicyChange: (@Sendable (RdpInputPolicy) -> Void)? { get set }
  var onFrameReady: (@Sendable (RdpFramebuffer) -> Void)? { get set }

  func connect() async throws
  func disconnect() async
  func setInputPolicy(_ policy: RdpInputPolicy)
  func setViewOnly(_ viewOnly: Bool)
  func sendKeyEvent(_ event: RdpKeyboardEvent)
  func sendPointerEvent(x: UInt16, y: UInt16, buttonFlags: UInt16)
  func updateResolution(_ resolution: RdpDisplayResolution)
}

/// Embedded RDP session backed by FreeRDP running in a separate `RdpSessionHelper` process,
/// so a FreeRDP crash surfaces as `.disconnected(.helperCrashed)` instead of killing the app.
///
/// State machine: idle -> resolving -> connecting -> [verifyingCertificate] -> authenticating
/// -> connected -> disconnected/failed. `connect()` returns once the session is connected, a
/// trust decision is pending (state `.verifyingCertificate`), or it failed (throws).
public final class NativeRdpSession: RdpSessionTransport, @unchecked Sendable {
  public let id: UUID
  public let transportID = UUID()
  public let configuration: RdpSessionConfiguration
  private let certificateVerifier: RdpHostCertificateVerifier
  private let credentialResolver: RdpCredentialResolving

  private let lock = NSLock()
  private var _state: NativeRdpSessionState = .idle
  private var _inputPolicy: RdpInputPolicy
  private var activeChallenge: RdpCertificateTrustChallenge?
  private let helperURL: URL?
  private var client: RdpHelperProcess?
  private var isClosed = false
  private var milestone: CheckedContinuation<Void, Error>?
  /// Set by the RDP thread before it rejects, so the end-of-session error is specific.
  private var pendingFailure: RdpSessionError?
  private let trustDecision = DispatchSemaphore(value: 0)
  private var trustAccepted = false
  private var _onStateChange: (@Sendable (NativeRdpSessionState) -> Void)?
  private var _onInputPolicyChange: (@Sendable (RdpInputPolicy) -> Void)?
  private var _onReleaseHeldInput: (@Sendable () -> Void)?
  private struct HeldKey: Hashable, Comparable {
    let scancode: UInt16
    let isExtended: Bool

    static func < (lhs: HeldKey, rhs: HeldKey) -> Bool {
      if lhs.scancode != rhs.scancode { return lhs.scancode < rhs.scancode }
      return !lhs.isExtended && rhs.isExtended
    }
  }

  private static let pointerButtonPairs: [(down: UInt16, up: UInt16)] = [
    (0x01, 0x02),
    (0x04, 0x08),
    (0x09, 0x0A),
  ]

  private var heldKeys: Set<HeldKey> = []
  private var heldUnicodeCodeUnits: Set<UInt16> = []
  private var _localInputGeneration: UInt64 = 0
  private var _onMCPInputPreempted: (@Sendable (UInt64) -> Void)?
  private var activeMCPFenceGeneration: UInt64?
  private var dispatchingMCPFenceGeneration: UInt64?
  private var controlCleanupLocked = false
  private var pendingInputCleanups = 0
  private var heldButtons: Set<UInt16> = []
  private var lastPointerPosition: (x: UInt16, y: UInt16) = (0, 0)
  private var clipboardFocused = false
  private var effectiveClipboardFocused = false
  private var _onClipboardStatus: (@Sendable (String, Bool) -> Void)?
  private var frameObservers: [UUID: @Sendable (RdpFramebuffer) -> Void] = [:]
  private var latestFrame: RdpFramebuffer?
  private var lastScaleFactor: UInt32
  private var nextResizeRequestID: UInt64 = 0
  private struct FrameSize: Hashable {
    let width: Int
    let height: Int
  }

  private var pendingResize: (
    requestID: UInt64, priorSizes: Set<FrameSize>, target: FrameSize, deadlineNs: UInt64?, fallbackFrame: RdpFramebuffer?
  )?
  private var geometryGeneration: UInt64 = 0
  private var contentGeneration: UInt64 = 0
  private var _onFrameReady: (@Sendable (RdpFramebuffer) -> Void)?

  public var onStateChange: (@Sendable (NativeRdpSessionState) -> Void)? {
    get { lock.withLock { _onStateChange } }
    set { lock.withLock { _onStateChange = newValue } }
  }
  public var onInputPolicyChange: (@Sendable (RdpInputPolicy) -> Void)? {
    get { lock.withLock { _onInputPolicyChange } }
    set { lock.withLock { _onInputPolicyChange = newValue } }
  }
  /// Invoked synchronously right before transitioning to `.viewOnly` so the active input source
  /// can flush any held key/button release events through the transport before the input gate closes.
  public var onReleaseHeldInput: (@Sendable () -> Void)? {
    get { lock.withLock { _onReleaseHeldInput } }
    set { lock.withLock { _onReleaseHeldInput = newValue } }
  }
  public func addFrameObserver(_ observer: @escaping @Sendable (RdpFramebuffer) -> Void) -> UUID {
    let id = UUID()
    lock.withLock { frameObservers[id] = observer }
    return id
  }

  public func removeFrameObserver(_ id: UUID) {
    lock.withLock { _ = frameObservers.removeValue(forKey: id) }
  }

  public func latestFrameSnapshot() -> (frame: RdpFramebuffer, geometryGeneration: UInt64, contentGeneration: UInt64)? {
    lock.withLock {
      resolveExpiredResizeLocked()
      guard let latestFrame else { return nil }
      return (latestFrame, geometryGeneration, contentGeneration)
    }
  }

  func withConnectedFrame(matchingGeometryGeneration expectedGeometry: UInt64? = nil, _ write: () -> Int?) -> Int? {
    lock.withLock {
      resolveExpiredResizeLocked()
      guard !isClosed, _state == .connected, latestFrame != nil,
            expectedGeometry == nil || geometryGeneration == expectedGeometry else { return nil }
      return write()
    }
  }

  public var onFrameReady: (@Sendable (RdpFramebuffer) -> Void)? {
    get { lock.withLock { _onFrameReady } }
    set { lock.withLock { _onFrameReady = newValue } }
  }

  public var onClipboardStatus: (@Sendable (String, Bool) -> Void)? {
    get { lock.withLock { _onClipboardStatus } }
    set { lock.withLock { _onClipboardStatus = newValue } }
  }

  public var inputPolicy: RdpInputPolicy {
    lock.withLock { _inputPolicy }
  }

  public var isViewOnly: Bool {
    inputPolicy.isViewOnly
  }

  public func setViewOnly(_ viewOnly: Bool) {
    setInputPolicy(viewOnly ? .viewOnly : .interactive)
  }

  public func setInputPolicy(_ policy: RdpInputPolicy) {
    let transitionResult = lock.withLock { () -> (
      changed: Bool,
      releaseCallback: (@Sendable () -> Void)?,
      policyCallback: (@Sendable (RdpInputPolicy) -> Void)?
    ) in
      guard !isClosed, _inputPolicy != policy else {
        return (false, nil, nil)
      }
      if policy.isViewOnly { _ = preemptMCPInputLocked() }
      _inputPolicy = policy
      let newEffectiveFocus = clipboardFocused && policy.allowsClipboard
      let focusChanged = effectiveClipboardFocused != newEffectiveFocus
      effectiveClipboardFocused = newEffectiveFocus
      if focusChanged {
        client?.setClipboardFocused(newEffectiveFocus)
      }
      if !policy.allowsClipboard {
        client?.cancelClipboardFiles()
      }
      return (
        true,
        policy.isViewOnly ? _onReleaseHeldInput : nil,
        _onInputPolicyChange
      )
    }
    guard transitionResult.changed else { return }
    transitionResult.releaseCallback?()
    transitionResult.policyCallback?(policy)
  }

  public var isControlCleanupLocked: Bool {
    lock.withLock { controlCleanupLocked || pendingInputCleanups > 0 }
  }

  public var localInputGeneration: UInt64 { lock.withLock { _localInputGeneration } }

  public var onMCPInputPreempted: (@Sendable (UInt64) -> Void)? {
    get { lock.withLock { _onMCPInputPreempted } }
    set { lock.withLock { _onMCPInputPreempted = newValue } }
  }

  public func acquireMCPInputFence(expectedLocalInputGeneration: UInt64? = nil) -> UInt64? {
    lock.withLock {
      guard !isClosed, _state == .connected, _inputPolicy.allowsInput,
        !controlCleanupLocked, pendingInputCleanups == 0, activeMCPFenceGeneration == nil,
        heldKeys.isEmpty, heldUnicodeCodeUnits.isEmpty, heldButtons.isEmpty,
        expectedLocalInputGeneration == nil || _localInputGeneration == expectedLocalInputGeneration,
        let client else { return nil }
      let fence = client.issueMCPFenceGeneration()
      activeMCPFenceGeneration = fence
      return fence
    }
  }

  @discardableResult
  public func preemptMCPInputAndReleaseHeld() -> Bool {
    preemptMCPInputAndReleaseHeldWithStatus().cleanupAccepted
  }

  public func preemptMCPInputAndReleaseHeldWithStatus() -> (preempted: Bool, cleanupAccepted: Bool, preemptedFence: UInt64?) {
    lock.withLock {
      _localInputGeneration &+= 1
      guard let fence = activeMCPFenceGeneration else { return (false, true, nil) }
      return (true, preemptMCPInputLocked(), fence)
    }
  }

  private func preemptMCPInputLocked() -> Bool {
    let hadFence = activeMCPFenceGeneration != nil
    activeMCPFenceGeneration = nil
    dispatchingMCPFenceGeneration = nil
    let cleanup = collectHeldInputLocked()
    guard hadFence || !cleanup.isEmpty else { return true }
    if !cleanup.isEmpty { pendingInputCleanups += 1 }
    let accepted = client?.preemptMCPInput(cleanup: cleanup) { [weak self] outcome in
      Task { self?.finishInputCleanup(outcome) }
    } ?? false
    if !accepted {
      if !cleanup.isEmpty { pendingInputCleanups -= 1 }
      controlCleanupLocked = true
    }
    return accepted
  }

  private func localReleaseRetryMessageLocked(_ message: RdpHelperMessage) -> RdpHelperMessage? {
    switch message {
    case .key(let scancode, let isExtended, isKeyUp: true):
      return heldKeys.contains(HeldKey(scancode: scancode, isExtended: isExtended)) ? nil : message
    case .unicodeKey(let codeUnit, isKeyUp: true):
      return heldUnicodeCodeUnits.contains(codeUnit) ? nil : message
    case .pointer(_, _, let flags):
      guard let pair = Self.pointerButtonPairs.first(where: { $0.up == flags }),
            !heldButtons.contains(pair.down) else { return nil }
      return .pointer(x: lastPointerPosition.x, y: lastPointerPosition.y, buttonFlags: flags)
    default:
      return nil
    }
  }

  func handleInputSendFailure(_ message: RdpHelperMessage, mcpFence: UInt64? = nil) {
    let preempted: ((@Sendable (UInt64) -> Void)?, UInt64?) = lock.withLock {
      guard !isClosed else { return (nil, nil) }
      controlCleanupLocked = true
      if let mcpFence, activeMCPFenceGeneration != mcpFence { return (nil, nil) }
      guard let fence = activeMCPFenceGeneration else {
        if let retry = localReleaseRetryMessageLocked(message) {
          pendingInputCleanups += 1
          let accepted = client?.preemptMCPInput(cleanup: [retry]) { [weak self] outcome in
            Task { self?.finishInputCleanup(outcome) }
          } ?? false
          if !accepted { pendingInputCleanups -= 1 }
        }
        return (nil, nil)
      }
      switch message {
      case .key(let scancode, let isExtended, isKeyUp: true):
        heldKeys.insert(HeldKey(scancode: scancode, isExtended: isExtended))
      case .unicodeKey(let codeUnit, isKeyUp: true):
        heldUnicodeCodeUnits.insert(codeUnit)
      case .pointer(_, _, let flags):
        if let pair = Self.pointerButtonPairs.first(where: { $0.up == flags }) {
          heldButtons.insert(pair.down)
        }
      default:
        break
      }
      _ = preemptMCPInputLocked()
      return (_onMCPInputPreempted, fence)
    }
    if let fence = preempted.1 { preempted.0?(fence) }
  }

  private func finishInputCleanup(_ outcome: RdpInputDispatchOutcome) {
    lock.withLock {
      guard !isClosed else { return }
      pendingInputCleanups -= 1
      if outcome != .dispatched { controlCleanupLocked = true }
    }
  }

  private func collectHeldInputLocked() -> [RdpHelperMessage] {
    var cleanup = heldKeys.sorted().map {
      RdpHelperMessage.key(scancode: $0.scancode, isExtended: $0.isExtended, isKeyUp: true)
    }
    cleanup += heldUnicodeCodeUnits.sorted().map { .unicodeKey(codeUnit: $0, isKeyUp: true) }
    let pos = lastPointerPosition
    for pair in Self.pointerButtonPairs where heldButtons.contains(pair.down) {
      cleanup.append(.pointer(x: pos.x, y: pos.y, buttonFlags: pair.up))
    }
    heldKeys.removeAll()
    heldUnicodeCodeUnits.removeAll()
    heldButtons.removeAll()
    return cleanup
  }

  public func cancelClipboardFiles() { lock.withLock { client }?.cancelClipboardFiles() }

  public func setClipboardFocused(_ focused: Bool) {
    lock.withLock {
      clipboardFocused = focused
      let newEffectiveFocus = focused && _inputPolicy.allowsClipboard
      guard effectiveClipboardFocused != newEffectiveFocus else { return }
      effectiveClipboardFocused = newEffectiveFocus
      client?.setClipboardFocused(newEffectiveFocus)
    }
  }

  /// Test hook: pid of the running helper.
  var helperProcessIdentifier: Int32? { lock.withLock { client }?.processIdentifier }

  public var state: NativeRdpSessionState {
    lock.lock()
    defer { lock.unlock() }
    return _state
  }

  public init(
    configuration: RdpSessionConfiguration,
    certificateVerifier: RdpHostCertificateVerifier,
    credentialResolver: RdpCredentialResolving,
    helperURL: URL? = nil
  ) {
    self.helperURL = helperURL
    self.id = configuration.id
    self.configuration = configuration
    lastScaleFactor = configuration.initialResolution.scaleFactor
    self._inputPolicy = configuration.inputPolicy
    self.certificateVerifier = certificateVerifier
    self.credentialResolver = credentialResolver
  }

  deinit {
    disconnectSync()
  }

  /// Applies a state unless the session was already closed by the user.
  private func transition(to newState: NativeRdpSessionState, force: Bool = false) {
    lock.lock()
    if isClosed && !force { lock.unlock(); return }
    if !isClosed, newState != _state, newState == .connected || _state == .connected {
      latestFrame = nil
      pendingResize = nil
      geometryGeneration &+= 1
    }
    _state = newState
    let callback = _onStateChange
    lock.unlock()
    switch newState {
    case .connected: RedactedLogger.shared.info("rdp", "session connected \(configuration.host):\(configuration.port)")
    case .failed: RedactedLogger.shared.error("rdp", "session failed \(configuration.host):\(configuration.port)")
    case .disconnected: RedactedLogger.shared.info("rdp", "session closed \(configuration.host):\(configuration.port)")
    default: break
    }
    callback?(newState)
  }

  private func resumeMilestone(_ result: Result<Void, Error>) {
    lock.lock()
    let continuation = milestone
    milestone = nil
    lock.unlock()
    continuation?.resume(with: result)
  }

  private func awaitMilestone(starting body: () -> Void) async throws {
    try await withCheckedThrowingContinuation { (c: CheckedContinuation<Void, Error>) in
      lock.lock()
      let terminal: Result<Void, Error>?
      if isClosed {
        terminal = .failure(CancellationError())
      } else {
        switch _state {
        case .failed(let error): terminal = .failure(error)
        case .disconnected: terminal = .failure(CancellationError())
        case .connected: terminal = .success(())
        default: terminal = nil
        }
      }
      if terminal == nil { milestone = c }
      lock.unlock()
      if let terminal { c.resume(with: terminal) } else { body() }
    }
  }

  // MARK: - Connection Lifecycle

  public func connect() async throws {
    transition(to: .resolving)
    guard !configuration.host.isEmpty, (1...65535).contains(configuration.port),
          RdpSessionConfiguration.isValidTransport(host: configuration.transportHost, port: configuration.transportPort) else {
      let error = RdpSessionError.invalidEndpoint("Host or port is invalid.")
      transition(to: .failed(error: error))
      throw error
    }
    let sharedFolder: URL?
    do {
      sharedFolder = try configuration.sharedFolderPath.map(RdpSharedFolder.validate)
    } catch {
      let error = RdpSessionError.invalidEndpoint("Shared folder is not an accessible folder.")
      transition(to: .failed(error: error))
      throw error
    }
    let alreadyStarted = lock.withLock { client != nil || isClosed }
    guard !alreadyStarted else {
      throw RdpSessionError.protocolViolation("Session already started; create a new session to reconnect.")
    }
    transition(to: .connecting)

    guard let url = helperURL ?? RdpHelperProcess.defaultHelperURL() else {
      let error = RdpSessionError.helperProcessFailed("RdpSessionHelper executable not found next to the app.")
      transition(to: .failed(error: error))
      throw error
    }
    let client = RdpHelperProcess(
      helperURL: url, host: configuration.host, port: configuration.port,
      resolution: configuration.initialResolution, sharedFolder: sharedFolder?.path, options: configuration.options,
      transportHost: configuration.transportHost, transportPort: configuration.transportPort,
      callbacks: .init(
        onCertificate: { [weak self] cert, changed in
          // verification may wait for the user; keep the helper reader thread free for the watchdog
          guard let session = self else { return }
          let thread = Thread { session.verifyAndAnswer(cert, changed: changed) }
          thread.name = "mrw.rdp.trust"
          thread.start()
        },
        onConnected: { [weak self] in
          self?.transition(to: .connected)
          self?.resumeMilestone(.success(()))
        },
        onFrame: { [weak self] frame in self?.forwardFrame(frame) },
        onEnded: { [weak self] code, message, wasConnected in
          self?.handleEnded(code: code, message: message, wasConnected: wasConnected)
        },
        onCrash: { [weak self] wasConnected in self?.handleHelperCrash(wasConnected: wasConnected) },
        onClipboardStatus: { [weak self] message, busy in
          self?.lock.withLock { self?._onClipboardStatus }?(message, busy)
        },
        onInputSendFailed: { [weak self] message, fence in self?.handleInputSendFailure(message, mcpFence: fence) }
      ))
    lock.withLock {
      self.client = client
      let effective = clipboardFocused && _inputPolicy.allowsClipboard
      effectiveClipboardFocused = effective
      client.setClipboardFocused(effective)
    }
    do {
      // start inside the body so no helper message can arrive before the milestone is armed
      try await awaitMilestone {
        // closeAndAbort may have run before `client` was visible to it; never start a helper then.
        if lock.withLock({ isClosed }) {
          resumeMilestone(.failure(RdpSessionError.helperProcessFailed("Session closed before start.")))
          return
        }
        do {
          try client.start()
          lock.withLock {
            let effective = clipboardFocused && _inputPolicy.allowsClipboard
            effectiveClipboardFocused = effective
            client.setClipboardFocused(effective)
            if !_inputPolicy.allowsClipboard {
              client.cancelClipboardFiles()
            }
          }
        } catch {
          resumeMilestone(.failure(error))
        }
      }
    } catch {
      if let rdp = error as? RdpSessionError { transition(to: .failed(error: rdp)) }
      throw error
    }
  }

  /// Decides trust on its own thread and answers the helper; credentials leave the app only on acceptance.
  private func verifyAndAnswer(_ cert: RdpCertificateRecord, changed: Bool) {
    let decision = verifyOnRdpThread(cert, changed: changed)
    lock.withLock { client }?.sendTrust(decision?.credentials)
  }

  /// Blocks until trust is decided (explicit user decision for unknown certificates).
  private func verifyOnRdpThread(_ cert: RdpCertificateRecord, changed: Bool) -> RdpTrustDecision? {
    if changed {
      return fail(.certificateMismatch(details: "Server certificate changed (\(cert.sha256Fingerprint))"))
    }
    let verifier = certificateVerifier
    let status: RdpHostTrustStatus
    do {
      status = try Self.blocking { try await verifier.evaluateTrust(host: cert.host, port: cert.port, presented: cert) }
    } catch {
      return fail(.certificateMismatch(details: error.localizedDescription))
    }
    switch status {
    case .trusted:
      return resolveCredentialsAfterTrust()
    case .mismatch(let recorded, let presented):
      return fail(.certificateMismatch(
        details: "Expected SHA-256 \(recorded.sha256Fingerprint), presented \(presented.sha256Fingerprint)"))
    case .unknown(let challenge):
      lock.lock()
      activeChallenge = challenge
      trustAccepted = false
      lock.unlock()
      transition(to: .verifyingCertificate(challenge: challenge))
      resumeMilestone(.success(()))
      trustDecision.wait()  // blocks the RDP thread until explicit user decision (or abort)
      lock.lock()
      let accepted = trustAccepted && !isClosed
      lock.unlock()
      return accepted ? resolveCredentialsAfterTrust() : nil
    }
  }

  private func resolveCredentialsAfterTrust() -> RdpTrustDecision? {
    transition(to: .authenticating)
    do {
      let creds = try credentialResolver.resolveCredentials(
        rawUsername: configuration.username, credentialRefID: configuration.credentialRefID)
      return RdpTrustDecision(credentials: creds)
    } catch {
      return fail(.credentialUnavailable(error.localizedDescription))
    }
  }

  private func fail(_ error: RdpSessionError) -> RdpTrustDecision? {
    lock.lock()
    pendingFailure = error
    lock.unlock()
    return nil
  }

  private func handleEnded(code: UInt32, message: String, wasConnected: Bool) {
    lock.lock()
    let closed = isClosed
    let specific = pendingFailure
    lock.unlock()
    if closed {
      resumeMilestone(.failure(CancellationError()))
      return
    }
    if wasConnected {
      // ERRCONNECT_CONNECT_FAILED / CONNECT_TRANSPORT_FAILED; all ERRINFO endings fail closed.
      let reason: RdpDisconnectReason = [UInt32(0x20006), 0x2000D].contains(code) ? .networkDrop : .serverEnded
      transition(to: .disconnected(reason: reason))
      return
    }
    let error = specific ?? mapFreeRdpError(code: code, message: message).0
    transition(to: .failed(error: error))
    resumeMilestone(.failure(error))
  }

  private func forwardFrame(_ frame: RdpFramebuffer) {
    let (callback, observers) = lock.withLock {
      () -> ((@Sendable (RdpFramebuffer) -> Void)?, [UUID: @Sendable (RdpFramebuffer) -> Void]) in
      guard !isClosed, _state == .connected else { return (nil, [:]) }
      if var pending = pendingResize {
        let receivedSize = FrameSize(width: frame.width, height: frame.height)
        let matchesTarget = !pending.priorSizes.contains(pending.target)
          && pending.deadlineNs != nil
          && receivedSize == pending.target
        let timedOut = pending.deadlineNs.map { currentMonotonicNanosecondsLocked() >= $0 } ?? false
        if !matchesTarget && !timedOut {
          pending.priorSizes.insert(receivedSize)
          pending.fallbackFrame = frame
          pendingResize = pending
          return (_onFrameReady, [:])
        }
        pendingResize = nil
        if !matchesTarget {
          geometryGeneration &+= 1
        }
      } else if latestFrame?.width != frame.width || latestFrame?.height != frame.height
        || latestFrame?.bytesPerRow != frame.bytesPerRow {
        geometryGeneration &+= 1
      }
      contentGeneration &+= 1
      latestFrame = frame
      return (_onFrameReady, frameObservers)
    }
    callback?(frame)
    for observer in observers.values { observer(frame) }
  }

  private func resolveExpiredResizeLocked() {
    guard let pending = pendingResize, let deadline = pending.deadlineNs,
          currentMonotonicNanosecondsLocked() >= deadline else { return }
    pendingResize = nil
    geometryGeneration &+= 1
    latestFrame = pending.fallbackFrame
  }

  private func currentMonotonicNanosecondsLocked() -> UInt64 {
    #if DEBUG
    if let clock = _resizeClockForTesting { return clock() }
    #endif
    return DispatchTime.now().uptimeNanoseconds
  }

  #if DEBUG
  private var _resizeClockForTesting: (@Sendable () -> UInt64)?
  var resizeClockForTesting: (@Sendable () -> UInt64)? {
    get { lock.withLock { _resizeClockForTesting } }
    set { lock.withLock { _resizeClockForTesting = newValue } }
  }

  var activeMCPFenceForTesting: UInt64? { lock.withLock { activeMCPFenceGeneration } }

  var pendingInputCleanupsForTesting: Int { lock.withLock { pendingInputCleanups } }

  var beforeMCPInputAuthorizationForTesting: (@Sendable () -> Void)? {
    get { lock.withLock { _beforeMCPInputAuthorizationForTesting } }
    set { lock.withLock { _beforeMCPInputAuthorizationForTesting = newValue } }
  }

  private var _beforeMCPInputAuthorizationForTesting: (@Sendable () -> Void)?

  var beforeMCPInputEnqueueForTesting: (@Sendable () -> Void)? {
    get { lock.withLock { _beforeMCPInputEnqueueForTesting } }
    set { lock.withLock { _beforeMCPInputEnqueueForTesting = newValue } }
  }

  private var _beforeMCPInputEnqueueForTesting: (@Sendable () -> Void)?

  func attachTestHelper(_ helper: RdpHelperProcess) {
    lock.withLock { client = helper }
  }

  func deliverTestFrame(_ frame: RdpFramebuffer) {
    if state == .idle { transition(to: .connected) }
    forwardFrame(frame)
  }
  #endif

  /// Helper died without reporting an end: surface it and release anything waiting on it.
  private func handleHelperCrash(wasConnected: Bool) {
    lock.lock()
    let closed = isClosed
    activeChallenge = nil
    lock.unlock()
    decideTrust(false)
    if closed {
      resumeMilestone(.failure(CancellationError()))
      return
    }
    if wasConnected {
      transition(to: .disconnected(reason: .helperCrashed))
      return
    }
    let error = RdpSessionError.helperProcessFailed("RDP helper exited unexpectedly.")
    transition(to: .failed(error: error))
    resumeMilestone(.failure(error))
  }

  /// Called after user explicitly confirms trust on first connect.
  public func confirmTrustAndAuthenticate() async throws {
    let challenge = lock.withLock { () -> RdpCertificateTrustChallenge? in
      defer { activeChallenge = nil }
      return activeChallenge
    }
    guard let challenge else {
      throw RdpSessionError.protocolViolation("No active certificate challenge to confirm.")
    }
    do {
      try await certificateVerifier.approveChallenge(challenge)
    } catch {
      decideTrust(false)
      throw error
    }
    try await awaitMilestone { decideTrust(true) }
  }

  /// Called if user rejects an unknown certificate.
  public func rejectCertificate() {
    lock.lock()
    activeChallenge = nil
    lock.unlock()
    closeAndAbort()
    transition(to: .disconnected(reason: .certificateRejected), force: true)
  }

  private func decideTrust(_ accepted: Bool) {
    lock.lock()
    trustAccepted = accepted
    lock.unlock()
    trustDecision.signal()
  }

  /// Bridges an async call to the dedicated RDP thread (never the cooperative pool).
  private static func blocking<T: Sendable>(_ work: @escaping @Sendable () async throws -> T) throws -> T {
    let box = ResultBox<T>()
    let done = DispatchSemaphore(value: 0)
    Task {
      box.result = await Result { try await work() }
      done.signal()
    }
    done.wait()
    return try box.result!.get()
  }

  // MARK: - Input & Display Forwarding

  public func dispatchMCPInput(
    _ messages: [RdpHelperMessage], fenceGeneration: UInt64,
    expectedGeometryGeneration: UInt64, expectedContentGeneration: UInt64,
    withAuthorizationFence: @escaping @Sendable ((@escaping @Sendable () -> RdpInputDispatchOutcome?) -> RdpInputDispatchOutcome?) -> RdpInputDispatchOutcome?
  ) async -> RdpInputDispatchOutcome {
    guard !messages.isEmpty, messages.allSatisfy({ message in
      switch message {
      case .key, .unicodeKey, .pointer: return true
      default: return false
      }
    }) else { return .notDispatched }

    let beforeWrite: RdpHelperProcess.WriteFence = { [weak self] message, commit in
      withAuthorizationFence { checkDeadlines in
        guard let self else { return .notDispatched }
        return self.lock.withLock {
          self.resolveExpiredResizeLocked()
          guard self.canDispatchMCPInputLocked(fenceGeneration) else { return .notDispatched }
          guard self.latestFrame != nil, self.geometryGeneration == expectedGeometryGeneration,
                self.contentGeneration == expectedContentGeneration else { return .staleObservation }
          let decision = commit(checkDeadlines)
          if decision == .dispatched {
            // A queued release may fail or be suppressed by the helper.
            self.trackInputLocked(message, deferRelease: true)
          }
          return decision
        }
      }
    }

    var ownsDispatch = false
    defer {
      lock.withLock {
        if ownsDispatch, dispatchingMCPFenceGeneration == fenceGeneration { dispatchingMCPFenceGeneration = nil }
      }
    }
    return await withTaskCancellationHandler {
      // Even chunks keep adjacent Unicode down/up pairs together and leave room for cleanup.
      let chunkSize = RdpHelperProcess.maxPendingMessages / 2
      for start in stride(from: 0, to: messages.count, by: chunkSize) {
        let chunk = Array(messages[start..<min(start + chunkSize, messages.count)])
        #if DEBUG
        beforeMCPInputAuthorizationForTesting?()
        #endif
        let outcome: RdpInputDispatchOutcome = await withCheckedContinuation { continuation in
          let immediateOutcome = withAuthorizationFence { checkDeadlines in
            lock.withLock {
              resolveExpiredResizeLocked()
              guard !Task.isCancelled, canDispatchMCPInputLocked(fenceGeneration), let client else {
                return .notDispatched
              }
              guard latestFrame != nil, geometryGeneration == expectedGeometryGeneration,
                    contentGeneration == expectedContentGeneration else {
                if start == 0 { return .staleObservation }
                _ = preemptMCPInputLocked()
                return .uncertain
              }
              if let rejection = checkDeadlines() { return rejection }
              if start == 0 {
                guard dispatchingMCPFenceGeneration == nil else { return .notDispatched }
                dispatchingMCPFenceGeneration = fenceGeneration
                ownsDispatch = true
              }
              #if DEBUG
              _beforeMCPInputEnqueueForTesting?()
              #endif
              client.sendMCPInput(chunk, fenceGeneration: fenceGeneration, beforeWrite: beforeWrite) { continuation.resume(returning: $0) }
              return .dispatched
            }
          }
          if immediateOutcome != .dispatched {
            continuation.resume(returning: immediateOutcome ?? .unauthorized)
          }
        }
        lock.withLock {
          guard ownsDispatch, activeMCPFenceGeneration == fenceGeneration else { return }
          switch outcome {
          case .dispatched:
            for message in chunk { trackInputLocked(message) }
          case .notDispatched, .staleObservation, .unauthorized, .timedOut:
            if start > 0 { _ = preemptMCPInputLocked() }
          case .uncertain:
            _ = preemptMCPInputLocked()
          }
        }
        if outcome != .dispatched { return start == 0 ? outcome : .uncertain }
      }
      return .dispatched
    } onCancel: {
      lock.withLock {
        if activeMCPFenceGeneration == fenceGeneration { _ = preemptMCPInputLocked() }
      }
    }
  }

  private func canDispatchMCPInputLocked(_ fence: UInt64) -> Bool {
    !isClosed && _state == .connected && _inputPolicy.allowsInput
      && !controlCleanupLocked && activeMCPFenceGeneration == fence
  }

  private func trackInputLocked(_ message: RdpHelperMessage, deferRelease: Bool = false) {
    switch message {
    case .key(let scancode, let isExtended, let isKeyUp):
      let key = HeldKey(scancode: scancode, isExtended: isExtended)
      if !isKeyUp { heldKeys.insert(key) }
      else if !deferRelease { heldKeys.remove(key) }
    case .unicodeKey(let codeUnit, let isKeyUp):
      if !isKeyUp { heldUnicodeCodeUnits.insert(codeUnit) }
      else if !deferRelease { heldUnicodeCodeUnits.remove(codeUnit) }
    case .pointer(let x, let y, let flags):
      lastPointerPosition = (x, y)
      if let pair = Self.pointerButtonPairs.first(where: { $0.down == flags }) {
        heldButtons.insert(pair.down)
      } else if !deferRelease, let pair = Self.pointerButtonPairs.first(where: { $0.up == flags }) {
        heldButtons.remove(pair.down)
      }
    default:
      break
    }
  }

  public func sendKeyEvent(_ event: RdpKeyboardEvent) {
    let preemption: ((@Sendable (UInt64) -> Void), UInt64)? = lock.withLock {
      guard !isClosed, _state == .connected, _inputPolicy.allowsInput, let client else { return nil }
      _localInputGeneration &+= 1
      let preemptedFence = activeMCPFenceGeneration
      if preemptedFence != nil { _ = preemptMCPInputLocked() }
      trackInputLocked(.key(scancode: event.scancode, isExtended: event.isExtended, isKeyUp: event.isKeyUp))
      client.sendKey(event)
      if let preemptedFence, let callback = _onMCPInputPreempted { return (callback, preemptedFence) }
      return nil
    }
    if let (callback, fence) = preemption { callback(fence) }
  }

  public func sendPointerEvent(x: UInt16, y: UInt16, buttonFlags: UInt16) {
    let preemption: ((@Sendable (UInt64) -> Void), UInt64)? = lock.withLock {
      guard !isClosed, _state == .connected, _inputPolicy.allowsInput, let client else { return nil }
      _localInputGeneration &+= 1
      let preemptedFence = activeMCPFenceGeneration
      if preemptedFence != nil { _ = preemptMCPInputLocked() }
      trackInputLocked(.pointer(x: x, y: y, buttonFlags: buttonFlags))
      client.sendPointer(x: x, y: y, buttonFlags: buttonFlags)
      if let preemptedFence, let callback = _onMCPInputPreempted { return (callback, preemptedFence) }
      return nil
    }
    if let (callback, fence) = preemption { callback(fence) }
  }

  public func updateResolution(_ resolution: RdpDisplayResolution) {
    lock.withLock {
      guard !isClosed, _state == .connected, configuration.options.displayMode == .window, let client else { return }
      let width = Int(resolution.width & ~1)
      let height = Int(resolution.height)
      let target = FrameSize(width: width, height: height)
      let scaleFactor = resolution.scaleFactor
      let scaleChanged = lastScaleFactor != scaleFactor
      var onSent: (@Sendable () -> Void)?
      if latestFrame?.width != width || latestFrame?.height != height || scaleChanged {
        if pendingResize?.target != target || scaleChanged {
          let fallbackFrame = pendingResize?.fallbackFrame ?? latestFrame
          var priorSizes = pendingResize?.priorSizes ?? []
          if let existing = pendingResize {
            priorSizes.insert(existing.target)
          } else if let frame = latestFrame {
            priorSizes.insert(FrameSize(width: frame.width, height: frame.height))
          }
          nextResizeRequestID &+= 1
          let requestID = nextResizeRequestID
          pendingResize = (requestID, priorSizes, target, nil, fallbackFrame)
          onSent = { [weak self] in self?.markResizeSent(requestID: requestID) }
          lastScaleFactor = scaleFactor
          geometryGeneration &+= 1
          latestFrame = nil
        }
      }
      client.resize(resolution, onSent: onSent)
    }
  }

  private func markResizeSent(requestID: UInt64) {
    lock.withLock {
      guard var pending = pendingResize, pending.requestID == requestID, pending.deadlineNs == nil else { return }
      pending.deadlineNs = currentMonotonicNanosecondsLocked() &+ 2_000_000_000
      pendingResize = pending
    }
  }

  // MARK: - Disconnect

  public func disconnect() async {
    let client = closeAndAbort()
    if let client {
      await Task.detached { _ = client.waitUntilFinished(timeout: 5) }.value
    }
    let wasClosedByReject = lock.withLock { _state == .disconnected(reason: .certificateRejected) }
    if !wasClosedByReject { transition(to: .disconnected(reason: .userInitiated), force: true) }
  }

  private func disconnectSync() {
    closeAndAbort()
  }

  /// Marks closed, unblocks any pending trust wait, aborts FreeRDP. Returns the client if first close.
  @discardableResult
  private func closeAndAbort() -> RdpHelperProcess? {
    lock.lock()
    let first = !isClosed
    isClosed = true
    if first {
      latestFrame = nil
      pendingResize = nil
      geometryGeneration &+= 1
    }
    let client = self.client
    if first { _ = preemptMCPInputLocked() }
    controlCleanupLocked = false
    pendingInputCleanups = 0
    activeChallenge = nil
    _onFrameReady = nil
    _onInputPolicyChange = nil
    _onReleaseHeldInput = nil
    lock.unlock()
    guard first else { return nil }
    decideTrust(false)
    client?.abort()
    resumeMilestone(.failure(CancellationError()))
    return client
  }
}

private final class ResultBox<T>: @unchecked Sendable {
  var result: Result<T, Error>?
}
