import AppCore
import Foundation
import Observation
import SwiftUI

/// View model managing an interactive native SSH session lifecycle, host trust review, and terminal I/O.
@MainActor
@Observable
public final class SSHSessionViewModel {
  enum TrustEndpointRole: Equatable, Sendable {
    case jumpHost
    case targetHost
  }

  public enum SessionStatus: Equatable {
    case idle
    case verifyingHost(host: String, port: Int)
    case hostTrustRequired(challenge: SSHHostTrustChallenge)
    case hostKeyMismatch(recordedKeys: [SSHHostKeyRecord], presentedKey: SSHHostKeyRecord)
    case connecting
    case running
    case disconnected(exitCode: Int32?)
    case failed(String)
  }

  /// Explicit user authentication choice for one connection attempt.
  public enum AuthenticationChoice: Equatable, Sendable {
    /// Use the active ssh-agent (SSH_AUTH_SOCK).
    case sshAgent
    /// Use a Keychain-backed credential for password or key-passphrase auth.
    case keychainCredential(reference: CredentialRefRecord, identityFileURL: URL?)
    /// Enter password directly: optionally saved to Keychain with a label, or session-scoped.
    case password(secret: ProtectedSecret, saveToKeychain: Bool, label: String?)
  }

  public private(set) var status: SessionStatus = .idle {
    didSet {
      isAuthenticated = status == .running && session?.isAuthenticated == true
      switch status {
      case .idle, .disconnected, .failed, .hostKeyMismatch:
        mcpRegistration.updateState(.disconnected)
        resetPendingTypedInput()
      case .running:
        mcpRegistration.updateState(isAuthenticated ? .connected : .connecting)
      case .connecting, .verifyingHost, .hostTrustRequired:
        mcpRegistration.updateState(.connecting)
      }
    }
  }
  private(set) var isAuthenticated = false
  let mcpRegistration: MCPLiveSessionRegistration
  private(set) var trustEndpointRole: TrustEndpointRole?
  @ObservationIgnored public private(set) var terminalOutput: String = ""
  public var inputBuffer: String = ""
  public private(set) var localTunnels: [NativeSSHTunnelSummary] = []
  public private(set) var tunnelError: String?
  public private(set) var newlySavedCredential: CredentialRefRecord?

  public let host: HostRecord
  var hasProxyJump: Bool { pendingConnectionTarget?.proxyJump != nil }
  @ObservationIgnored private var session: NativeSSHSession? {
    didSet {
      if oldValue !== session { resetPendingTypedInput() }
    }
  }
  /// True while an SSH session (or connection attempt) is live; used by the quit confirmation (FR-028).
  var hasLiveSession: Bool { session != nil || status == .connecting }

  private let sessionCoordinator = NativeSSHSessionCoordinator()
  @ObservationIgnored private var reconnectBackoff = SSHReconnectBackoff(jitter: 0.5)
  private let passwordAuthService: SSHPasswordAuthenticationServiceProtocol
  private final class EphemeralHolder: @unchecked Sendable {
    private let lock = NSLock()
    private var reference: KeychainCredentialReference?

    func set(_ ref: KeychainCredentialReference?) {
      lock.lock()
      defer { lock.unlock() }
      reference = ref
    }

    func take() -> KeychainCredentialReference? {
      lock.lock()
      defer { lock.unlock() }
      let ref = reference
      reference = nil
      return ref
    }
  }
  private let ephemeralHolder = EphemeralHolder()

  // Track active pending trust challenge and target connection parameters
  @ObservationIgnored private var activeChallenge: SSHHostTrustChallenge?
  @ObservationIgnored private var activeChallengeRole: TrustEndpointRole?
  @ObservationIgnored private var pendingConnectionTarget: PendingConnectionTarget?

  private struct PendingConnectionTarget: Sendable {
    let username: String
    let port: Int
    let knownHostsURL: URL
    let authenticationChoice: AuthenticationChoice
    let proxyJump: NativeSSHProxyJumpEndpoint?
  }

  @ObservationIgnored private var outputBuffer = SSHOutputBuffer(capacity: 102400) // 100 KB bounded buffer
  /// Raw bytes for the VT emulator; bounded (1 MiB) while no terminal view is attached.
  @ObservationIgnored private var rawBuffer = SSHOutputBuffer(capacity: 1_048_576)
  /// Set by the terminal view; receives raw PTY bytes on the main actor.
  @ObservationIgnored var terminalFeed: (([UInt8]) -> Void)?
  /// Set by the terminal view; clears the emulator on (re)connect.
  @ObservationIgnored var terminalReset: (() -> Void)?
  @ObservationIgnored var terminalBufferText: (() -> String)?
  @ObservationIgnored var terminalScrollToPosition: ((Double) -> Void)?
  var isSearchPresented = false
  var searchQuery = ""
  private(set) var searchMatches: [TerminalSearchMatch] = []
  private(set) var currentSearchMatchIndex: Int?
  private(set) var searchTotalLines = 0

  func openSearch() {
    isSearchPresented = true
    updateSearchQuery(searchQuery)
  }

  func closeSearch() { isSearchPresented = false }

  func updateSearchQuery(_ query: String) {
    searchQuery = query
    let result = TerminalBufferSearch.findMatches(in: terminalBufferText?() ?? "", query: query)
    searchMatches = result.matches
    searchTotalLines = result.totalLines
    currentSearchMatchIndex = nil
    findNextMatch()
  }

  func findNextMatch() { navigateSearch(forward: true) }
  func findPreviousMatch() { navigateSearch(forward: false) }

  private func navigateSearch(forward: Bool) {
    currentSearchMatchIndex = TerminalBufferSearch.nextIndex(current: currentSearchMatchIndex, count: searchMatches.count, forward: forward)
    guard let index = currentSearchMatchIndex else { return }
    terminalScrollToPosition?(TerminalBufferSearch.scrollPosition(forLine: searchMatches[index].lineIndex, totalLines: searchTotalLines))
  }
  @ObservationIgnored private var drainTask: Task<Void, Never>?
  private let maxTerminalCharacters: Int = 100_000
  // Blocking libssh/socket calls use GCD to avoid starving Swift's cooperative pool.
  @ObservationIgnored private let ioQueue = DispatchQueue(label: "com.macremoteworkspace.ssh.io", qos: .userInitiated)
  // All reads and writes are serialized with PTY input on ioQueue.
  @ObservationIgnored nonisolated(unsafe) private var typedInput = SSHShellInput()
  private nonisolated var hasPendingTypedInput: Bool { typedInput.isPending }

  private func resetPendingTypedInput() {
    ioQueue.async { [weak self] in self?.typedInput = SSHShellInput() }
  }


  public convenience init(
    host: HostRecord,
    passwordAuthService: SSHPasswordAuthenticationServiceProtocol = SSHPasswordAuthenticationService()
  ) {
    self.init(host: host, passwordAuthService: passwordAuthService,
              mcpRegistry: AppLifecycle.shared.mcpAgentService.registry)
  }

  init(
    host: HostRecord,
    passwordAuthService: SSHPasswordAuthenticationServiceProtocol = SSHPasswordAuthenticationService(),
    mcpRegistry: MCPLiveSessionRegistry
  ) {
    self.host = host
    mcpRegistration = MCPLiveSessionRegistration(
      registry: mcpRegistry, protocolKind: .ssh, environment: host.environment
    )
    self.passwordAuthService = passwordAuthService
    startDrainTask()
    AppLifecycle.shared.register(self)
  }

  deinit {
    drainTask?.cancel()
    let currentSession = session
    cleanupEphemeralCredential()
    if let currentSession {
      DispatchQueue.global(qos: .utility).async {
        currentSession.close()
      }
    }
  }

  nonisolated private func cleanupEphemeralCredential() {
    guard let ref = ephemeralHolder.take() else { return }
    passwordAuthService.cleanupEphemeralCredential(ref)
  }

  private func startDrainTask() {
    drainTask?.cancel()
    drainTask = Task { @MainActor [weak self] in
      while !Task.isCancelled {
        do {
          try await Task.sleep(for: .milliseconds(50))
        } catch {
          return
        }
        guard let self else { return }
        self.drainOutput()
      }
    }
  }

  private func drainOutput() {
    if let feed = terminalFeed {
      let raw = rawBuffer.drainBytes()
      if !raw.isEmpty { feed([UInt8](raw)) }
    }
    let drained = outputBuffer.drainDecodableString()
    guard !drained.isEmpty else { return }
    appendOutput(drained)
  }

  // MARK: - Safe Connection Workflow (Host Trust First)

  /// Initiates connection by verifying host trust out-of-band before SSH authentication starts.
  public func connect(
    username: String = NSUserName(),
    port: Int = 22,
    knownHostsURL: URL? = nil,
    authentication: AuthenticationChoice = .sshAgent,
    proxyJump: NativeSSHProxyJumpEndpoint? = nil
  ) {
    guard status == .idle || isTerminalState else { return }
    let wait = reconnectBackoff.remaining()
    if wait > 0 {
      status = .failed(AppLocalization.format(
        "Too many failed attempts. Retry in %1$@ seconds.",
        String(Int(wait.rounded(.up)))
      ))
      return
    }

    // Invalidate sessionID at START of connect before closing old session or any prerequisite validation.
    let thisSessionID = sessionCoordinator.reset()
    startDrainTask()
    self.activeChallenge = nil
    self.activeChallengeRole = nil
    self.trustEndpointRole = nil
    self.pendingConnectionTarget = nil
    self.cleanupEphemeralCredential()

    self.outputBuffer = SSHOutputBuffer(capacity: 102400)
    self.rawBuffer = SSHOutputBuffer(capacity: 1_048_576)
    terminalReset?()
    terminalOutput = ""
    inputBuffer = ""
    localTunnels = []
    tunnelError = nil

    // Close any previous session safely off main thread
    if let oldSession = self.session {
      self.session = nil
      DispatchQueue.global(qos: .utility).async {
        oldSession.close()
      }
    }

    if proxyJump != nil {
      guard case .sshAgent = authentication else {
        status = .failed(AppLocalization.string("ProxyJump requires SSH agent authentication."))
        return
      }
    }

    let hostsURL = knownHostsURL ?? NativeSSHHostTrustService.defaultKnownHostsURL

    // Validate authentication prerequisites before network activity
    switch authentication {
    case .sshAgent:
      let sockPath = ProcessInfo.processInfo.environment["SSH_AUTH_SOCK"] ?? ""
      guard !sockPath.isEmpty, FileManager.default.fileExists(atPath: sockPath) else {
        status = .failed(AppLocalization.string("No active SSH agent found (SSH_AUTH_SOCK is missing or invalid). Please start an agent or add your keys."))
        return
      }
    case .keychainCredential(let record, _):
      guard KeychainCredentialReference.decode(record.keychainItemID) != nil else {
        status = .failed(AppLocalization.string("The saved credential reference is damaged. Recreate the credential in Security → Credentials."))
        return
      }
    case .password:
      break
    }

    self.pendingConnectionTarget = PendingConnectionTarget(
      username: username,
      port: port,
      knownHostsURL: hostsURL,
      authenticationChoice: authentication,
      proxyJump: proxyJump
    )

    if let proxyJump {
      beginHostTrustEvaluation(
        host: proxyJump.host,
        port: proxyJump.port,
        role: .jumpHost,
        sessionID: thisSessionID
      )
    } else {
      beginTargetTrustEvaluation(sessionID: thisSessionID)
    }
  }

  private func beginHostTrustEvaluation(
    host endpointHost: String,
    port endpointPort: Int,
    role: TrustEndpointRole,
    sessionID: UUID
  ) {
    guard let pending = pendingConnectionTarget else { return }
    status = .verifyingHost(host: endpointHost, port: endpointPort)
    trustEndpointRole = role

    let trustService = NativeSSHHostTrustService(knownHostsFileURL: pending.knownHostsURL, audit: NativeSSHHostTrustService.appAuditSink)
    let coordinator = sessionCoordinator
    let isCancelled: @Sendable () -> Bool = { !coordinator.isValid(sessionID) }
    DispatchQueue.global(qos: .userInitiated).async { [weak self] in
      guard coordinator.isValid(sessionID) else { return }
      do {
        let trustStatus = try trustService.evaluateEndpoint(
          host: endpointHost,
          port: endpointPort,
          isCancelled: isCancelled
        )
        Task { @MainActor [weak self] in
          self?.consumeTrustStatus(trustStatus, role: role, sessionID: sessionID)
        }
      } catch {
        Task { @MainActor [weak self] in
          guard let self, coordinator.isValid(sessionID) else { return }
          self.status = .failed(AppLocalization.format("Host key verification failed: %1$@", error.localizedDescription))
        }
      }
    }
  }

  private func beginTargetTrustEvaluation(sessionID: UUID) {
    guard let pending = pendingConnectionTarget else { return }
    status = .verifyingHost(host: host.address, port: pending.port)
    trustEndpointRole = .targetHost

    let trustService = NativeSSHHostTrustService(knownHostsFileURL: pending.knownHostsURL, audit: NativeSSHHostTrustService.appAuditSink)
    let targetHost = host.address
    let coordinator = sessionCoordinator
    let isCancelled: @Sendable () -> Bool = { !coordinator.isValid(sessionID) }
    DispatchQueue.global(qos: .userInitiated).async { [weak self] in
      guard coordinator.isValid(sessionID) else { return }
      do {
        let trustStatus: SSHHostTrustStatus
        if let jump = pending.proxyJump {
          let resolvedAuth = try self?.resolveAuthentication(
            pending.authenticationChoice,
            username: pending.username
          )
          guard let resolvedAuth else { return }
          let configuration = NativeSSHConfiguration(
            host: targetHost,
            port: pending.port,
            username: pending.username,
            knownHostsFileURL: pending.knownHostsURL,
            authentication: resolvedAuth,
            proxyJump: jump
          )
          trustStatus = try NativeSSHProxyJumpProbe.evaluateTargetHost(
            configuration: configuration,
            trustService: trustService,
            isCancelled: isCancelled
          )
        } else {
          trustStatus = try trustService.evaluateEndpoint(
            host: targetHost,
            port: pending.port,
            isCancelled: isCancelled
          )
        }
        Task { @MainActor [weak self] in
          self?.consumeTrustStatus(trustStatus, role: .targetHost, sessionID: sessionID)
        }
      } catch {
        Task { @MainActor [weak self] in
          guard let self, coordinator.isValid(sessionID) else { return }
          self.status = .failed(AppLocalization.format("Host key verification failed: %1$@", error.localizedDescription))
        }
      }
    }
  }

  private func consumeTrustStatus(_ trustStatus: SSHHostTrustStatus, role: TrustEndpointRole, sessionID: UUID) {
    guard sessionCoordinator.isValid(sessionID), let pending = pendingConnectionTarget else { return }
    switch trustStatus {
    case .trusted:
      activeChallenge = nil
      activeChallengeRole = nil
      if role == .jumpHost {
        // Only after the jump key is already trusted may its credentials be used to probe the target.
        beginTargetTrustEvaluation(sessionID: sessionID)
      } else {
        launchSSHSession(
          username: pending.username,
          port: pending.port,
          knownHostsURL: pending.knownHostsURL,
          authenticationChoice: pending.authenticationChoice,
          proxyJump: pending.proxyJump,
          sessionID: sessionID
        )
      }
    case .unknown(let challenge):
      activeChallenge = challenge
      activeChallengeRole = role
      trustEndpointRole = role
      status = .hostTrustRequired(challenge: challenge)
    case .mismatch(let recorded, let presented):
      activeChallenge = nil
      activeChallengeRole = role
      trustEndpointRole = role
      cleanupEphemeralCredential()
      status = .hostKeyMismatch(recordedKeys: recorded, presentedKey: presented)
    }
  }

  // MARK: - Trust Decision Handling

  /// User accepts and trusts the presented host key.
  /// Persists into known_hosts and proceeds with connection under strict checking.
  public func approveTrustChallenge() {
    guard case .hostTrustRequired(let challenge) = status,
          let active = self.activeChallenge,
          active.id == challenge.id,
          let challengeRole = self.activeChallengeRole,
          let target = self.pendingConnectionTarget else {
      return
    }

    let expectedEndpoint: (host: String, port: Int)
    switch challengeRole {
    case .jumpHost:
      guard let jump = target.proxyJump else {
        failStaleTrustChallenge()
        return
      }
      expectedEndpoint = (jump.host, jump.port)
    case .targetHost:
      expectedEndpoint = (host.address, target.port)
    }

    guard challenge.host == expectedEndpoint.host, challenge.port == expectedEndpoint.port else {
      self.activeChallenge = nil
      self.activeChallengeRole = nil
      self.pendingConnectionTarget = nil
      self.cleanupEphemeralCredential()
      self.status = .failed(AppLocalization.string("Host trust challenge no longer matches the active connection."))
      return
    }

    let thisSessionID = sessionCoordinator.reset()
    let trustService = NativeSSHHostTrustService(knownHostsFileURL: target.knownHostsURL, audit: NativeSSHHostTrustService.appAuditSink)
    let coordinator = self.sessionCoordinator
    let isCancelled: @Sendable () -> Bool = { !coordinator.isValid(thisSessionID) }

    self.status = .connecting
    self.activeChallenge = nil

    DispatchQueue.global(qos: .userInitiated).async { [weak self] in
      guard coordinator.isValid(thisSessionID) else { return }

      do {
        try trustService.approveChallenge(
          challenge,
          expectedHost: expectedEndpoint.host,
          expectedPort: expectedEndpoint.port,
          isCancelled: isCancelled,
          authorizePersistence: { persist in
            try coordinator.performIfValid(thisSessionID, operation: persist)
          }
        )

        guard coordinator.isValid(thisSessionID) else { return }

        Task { @MainActor [weak self] in
          guard let self = self, coordinator.isValid(thisSessionID) else { return }
          self.activeChallengeRole = nil
          if challengeRole == .jumpHost {
            self.beginTargetTrustEvaluation(sessionID: thisSessionID)
          } else {
            self.launchSSHSession(
              username: target.username,
              port: target.port,
              knownHostsURL: target.knownHostsURL,
              authenticationChoice: target.authenticationChoice,
              proxyJump: target.proxyJump,
              sessionID: thisSessionID
            )
          }
        }
      } catch {
        Task { @MainActor [weak self] in
          guard let self = self, coordinator.isValid(thisSessionID) else { return }
          self.status = .failed(AppLocalization.format("Failed to persist host trust: %1$@", error.localizedDescription))
        }
      }
    }
  }

  /// Explicit, user-confirmed replacement of the recorded key for the endpoint that mismatched
  /// (target or jump host). Audited as ssh.hostkey.rotated; then continues like `approveTrustChallenge`.
  public func rotateMismatchedHostKey() {
    guard case .hostKeyMismatch(_, let presented) = status,
          let role = activeChallengeRole,
          let target = pendingConnectionTarget else { return }
    let endpoint: (host: String, port: Int)
    switch role {
    case .jumpHost:
      guard let jump = target.proxyJump else { failStaleTrustChallenge(); return }
      endpoint = (jump.host, jump.port)
    case .targetHost:
      endpoint = (host.address, target.port)
    }
    let challenge = SSHHostTrustChallenge(host: endpoint.host, port: endpoint.port, presentedKey: presented)
    let sessionID = sessionCoordinator.reset()
    let trustService = NativeSSHHostTrustService(knownHostsFileURL: target.knownHostsURL, audit: NativeSSHHostTrustService.appAuditSink)
    let coordinator = sessionCoordinator
    let isCancelled: @Sendable () -> Bool = { !coordinator.isValid(sessionID) }
    status = .connecting

    DispatchQueue.global(qos: .userInitiated).async { [weak self] in
      do {
        try trustService.rotateKnownHostKey(
          challenge, expectedHost: endpoint.host, expectedPort: endpoint.port, isCancelled: isCancelled)
        Task { @MainActor [weak self] in
          guard let self, coordinator.isValid(sessionID) else { return }
          self.activeChallengeRole = nil
          if role == .jumpHost {
            self.beginTargetTrustEvaluation(sessionID: sessionID)
          } else {
            self.launchSSHSession(
              username: target.username, port: target.port, knownHostsURL: target.knownHostsURL,
              authenticationChoice: target.authenticationChoice, proxyJump: target.proxyJump, sessionID: sessionID)
          }
        }
      } catch {
        Task { @MainActor [weak self] in
          guard let self, coordinator.isValid(sessionID) else { return }
          self.status = .failed(AppLocalization.format("Failed to rotate host key: %1$@", error.localizedDescription))
        }
      }
    }
  }

  /// User rejects the trust challenge or cancels. No authentication attempt is made.
  public func rejectTrustChallenge() {
    sessionCoordinator.invalidate()
    self.activeChallenge = nil
    self.activeChallengeRole = nil
    self.trustEndpointRole = nil
    self.pendingConnectionTarget = nil
    self.cleanupEphemeralCredential()
    self.status = .disconnected(exitCode: nil)
  }

  private func failStaleTrustChallenge() {
    activeChallenge = nil
    activeChallengeRole = nil
    pendingConnectionTarget = nil
    trustEndpointRole = nil
    cleanupEphemeralCredential()
    status = .failed(AppLocalization.string("Host trust challenge no longer matches the active connection."))
  }

  // MARK: - Internal Session Launch

  nonisolated private func resolveAuthentication(
    _ choice: AuthenticationChoice,
    username: String
  ) throws -> NativeSSHAuthentication {
    switch choice {
    case .sshAgent:
      let sockPath = ProcessInfo.processInfo.environment["SSH_AUTH_SOCK"] ?? ""
      guard !sockPath.isEmpty, FileManager.default.fileExists(atPath: sockPath) else {
        throw NativeSSHError.connectionFailed(details: AppLocalization.string("No active SSH agent found (SSH_AUTH_SOCK is missing or invalid)."))
      }
      return .agent(socketURL: URL(fileURLWithPath: sockPath))

    case .keychainCredential(let record, let identityFileURL):
      guard let reference = KeychainCredentialReference.decode(record.keychainItemID) else {
        throw NativeSSHError.connectionFailed(details: AppLocalization.string("The saved credential reference is damaged."))
      }
      return .keychainAskpass(
        service: reference.service,
        account: reference.account,
        identityFile: identityFileURL
      )

    case .password(let secret, let saveToKeychain, let label):
      let defaultLabel = "\(host.displayName) (\(username))"
      let prepared = try passwordAuthService.preparePasswordAuthentication(
        secret: secret,
        saveToKeychain: saveToKeychain,
        label: label,
        defaultLabel: defaultLabel
      )
      if let ephemeral = prepared.ephemeralReference {
        self.ephemeralHolder.set(ephemeral)
      }
      if let saved = prepared.savedRecord {
        Task { @MainActor [weak self] in
          self?.newlySavedCredential = saved
        }
      }
      return prepared.authentication
    }
  }

  private func launchSSHSession(
    username: String,
    port: Int,
    knownHostsURL: URL,
    authenticationChoice: AuthenticationChoice,
    proxyJump: NativeSSHProxyJumpEndpoint?,
    sessionID: UUID
  ) {
    let resolvedAuth: NativeSSHAuthentication
    do {
      resolvedAuth = try resolveAuthentication(authenticationChoice, username: username)
    } catch let error as CredentialStoreError {
      cleanupEphemeralCredential()
      status = .failed(error.localizedDescription)
      return
    } catch {
      cleanupEphemeralCredential()
      status = .failed(AppLocalization.format("Authentication setup failed: %1$@", error.localizedDescription))
      return
    }

    let config = NativeSSHConfiguration(
      host: host.address,
      port: port,
      username: username,
      knownHostsFileURL: knownHostsURL,
      authentication: resolvedAuth,
      proxyJump: proxyJump,
      initialTerminalSize: NativeSSHTerminalSize(rows: 24, columns: 80),
      termEnvironment: "xterm-256color"
    )

    do {
      try NativeSSHSession.validate(configuration: config)
    } catch {
      cleanupEphemeralCredential()
      status = .failed(error.localizedDescription)
      return
    }

    startSSHSession(configuration: config, sessionID: sessionID)
  }

  func startSSHSession(configuration: NativeSSHConfiguration, sessionID: UUID? = nil) {
    let sessionID = sessionID ?? sessionCoordinator.reset()
    let newSession = NativeSSHSession(configuration: configuration)
    self.session = newSession
    self.status = .connecting

    let buf = self.outputBuffer
    let raw = self.rawBuffer
    newSession.onOutput = { data in
      buf.append(data)
      raw.append(data)
    }

    newSession.onAuthenticated = { [weak self, weak newSession] in
      Task { @MainActor in
        guard let self, let newSession, self.session === newSession, self.status == .running,
              newSession.isAuthenticated else { return }
        self.isAuthenticated = true
        self.mcpRegistration.updateState(.connected)
      }
    }

    newSession.onStateChange = { [weak self, weak newSession] state in
      Task { @MainActor [weak self] in
        guard let self = self, self.sessionCoordinator.isValid(sessionID) else { return }
        let currentState = newSession?.state ?? state
        switch currentState {
        case .idle:
          self.status = .idle
        case .connecting:
          self.status = .connecting
        case .running:
          // Launch is not proof of a connection (auth may still fail); backoff is settled on termination.
          self.status = .running
        case .disconnected(let code):
          self.drainOutput()
          self.localTunnels = []
          self.cleanupEphemeralCredential()
          self.reconnectBackoff.recordTermination(exitCode: code)
          if let code {
            let result = SSHPasswordAuthenticationService.evaluateTermination(
              exitCode: code, terminalOutput: self.terminalOutput)
            if result.isAuthFailure {
              self.status = .failed(result.userFacingMessage)
              return
            }
          }
          self.status = .disconnected(exitCode: code)
        case .failed(let msg):
          self.drainOutput()
          self.cleanupEphemeralCredential()
          self.reconnectBackoff.recordFailure()
          self.status = .failed(msg)
        }
      }
    }

    let coordinator = self.sessionCoordinator
    DispatchQueue.global(qos: .userInitiated).async { [weak self] in
      do {
        try newSession.start()
      } catch {
        Task { @MainActor [weak self] in
          guard let self = self, coordinator.isValid(sessionID) else { return }
          self.cleanupEphemeralCredential()
          self.reconnectBackoff.recordFailure()
          self.status = .failed(error.localizedDescription)
        }
      }
    }
  }

  /// Disconnect and terminate the underlying session process safely off main thread.
  public func disconnect() {
    mcpRegistration.updateState(.disconnected)
    drainTask?.cancel()
    sessionCoordinator.invalidate()
    reconnectBackoff.reset()  // explicit cancel clears throttle
    self.activeChallenge = nil
    self.activeChallengeRole = nil
    self.trustEndpointRole = nil
    self.pendingConnectionTarget = nil
    self.cleanupEphemeralCredential()
    localTunnels = []
    tunnelError = nil
    let currentSession = session
    session = nil
    if let currentSession {
      DispatchQueue.global(qos: .utility).async {
        currentSession.close()
      }
    }
    drainOutput()
    status = .disconnected(exitCode: nil)
  }

  /// Synchronous bounded close for application termination ONLY (caller is NSApplication.willTerminateNotification).
  public func terminateSync() {
    mcpRegistration.updateState(.disconnected)
    sessionCoordinator.invalidate()
    self.activeChallenge = nil
    self.activeChallengeRole = nil
    self.trustEndpointRole = nil
    self.pendingConnectionTarget = nil
    self.cleanupEphemeralCredential()
    localTunnels = []
    tunnelError = nil
    drainTask?.cancel()
    let currentSession = session
    session = nil
    currentSession?.close()
    drainOutput()
    status = .disconnected(exitCode: nil)
  }

  /// Start a strictly authenticated local forward from the active SSH session.
  public func startLocalTunnel(localPort: Int, remoteHost: String, remotePort: Int) {
    startTunnel(configuration: .init(localPort: localPort, remoteHost: remoteHost, remotePort: remotePort))
  }

  static func dynamicTunnelConfiguration(localPort: String) throws -> NativeSSHLocalTunnelConfiguration {
    guard let port = Int(localPort), (1024...65535).contains(port) else {
      throw NSError(domain: "SSHTunnelForm", code: 1, userInfo: [NSLocalizedDescriptionKey:
        AppLocalization.string("SOCKS port must be between 1024 and 65535.")])
    }
    return .dynamic(localPort: port)
  }

  static func tunnelSummary(_ configuration: NativeSSHLocalTunnelConfiguration) -> String {
    if configuration.kind == .dynamic { return "SOCKS 127.0.0.1:\(configuration.localPort)" }
    return "127.0.0.1:\(configuration.localPort) → \(configuration.remoteHost):\(configuration.remotePort)"
  }

  func clearTunnelError() { tunnelError = nil }

  func startDynamicTunnel(localPort: String) {
    do {
      startTunnel(configuration: try Self.dynamicTunnelConfiguration(localPort: localPort))
    } catch {
      tunnelError = error.localizedDescription
    }
  }

  private func startTunnel(configuration tunnelConfiguration: NativeSSHLocalTunnelConfiguration) {
    guard status == .running, let session else {
      tunnelError = AppLocalization.string("Connect to the SSH host before starting a tunnel.")
      return
    }
    tunnelError = nil
    let currentSession = session
    ioQueue.async { [weak self, currentSession] in
      do {
        _ = try currentSession.startLocalTunnel(configuration: tunnelConfiguration) { [weak self, currentSession] _ in
          Task { @MainActor [weak self, currentSession] in
            guard let self, self.session === currentSession else { return }
            self.localTunnels = currentSession.localTunnelSummaries
          }
        }
        Task { @MainActor [weak self, currentSession] in
          guard let self, self.session === currentSession else { return }
          self.localTunnels = currentSession.localTunnelSummaries
        }
      } catch {
        Task { @MainActor [weak self, currentSession] in
          guard let self, self.session === currentSession else { return }
          self.tunnelError = error.localizedDescription
          self.localTunnels = currentSession.localTunnelSummaries
        }
      }
    }
  }

  /// Explicitly stop a tunnel while keeping its owner SSH session alive.
  public func stopLocalTunnel(id: UUID) {
    guard let session else { return }
    let currentSession = session
    ioQueue.async { [weak self, currentSession] in
      _ = currentSession.stopLocalTunnel(id: id)
      Task { @MainActor [weak self, currentSession] in
        guard let self, self.session === currentSession else { return }
        self.localTunnels = currentSession.localTunnelSummaries
      }
    }
  }

  /// Send terminal input string over PTY.
  public func sendInput() {
    guard !inputBuffer.isEmpty else { return }
    let toSend = inputBuffer
    inputBuffer = ""
    send(toSend)
  }

  /// Capture only the authenticated PTY that belongs to the reviewed epoch.
  func prepareApprovedProposalSend(
    sessionID: UUID, expectedEpoch: UUID
  ) -> (@Sendable (String, MCPSSHProposalAuthorization) async -> MCPSSHProposalSendResult)? {
    guard status == .running, let session, session.isAuthenticated,
          mcpRegistration.id == sessionID, mcpRegistration.currentEpoch == expectedEpoch,
          let epochIsLive = mcpRegistration.epochIsLive else { return nil }
    return { [ioQueue, weak self] payload, authorize in
      let result: MCPSSHProposalSendResult = await withCheckedContinuation { continuation in
        ioQueue.async { [weak self] in
          guard let self else {
            continuation.resume(returning: .cancelled)
            return
          }
          guard !self.hasPendingTypedInput else {
            continuation.resume(returning: .unfinishedLine)
            return
          }
          let result = session.writeApprovedProposal(payload) { write in
            authorize.withFirstWriteFence(epochIsLive: epochIsLive, write)
          }
          continuation.resume(returning: result)
        }
      }
      if result == .partialWriteDisconnected {
        await self?.finishPartialProposalDisconnect(session: session)
      }
      return result
    }
  }

  private func finishPartialProposalDisconnect(session: NativeSSHSession) {
    guard self.session === session else { return }
    disconnect()
  }

  #if DEBUG
  func installTestSSHSession(_ session: NativeSSHSession) {
    self.session = session
    status = .running
  }

  func enqueueTestIO(_ work: @escaping @Sendable () -> Void) {
    ioQueue.async(execute: work)
  }
  #endif

  /// Send raw string to the PTY serially with error handling.
  public func send(_ text: String) {
    enqueueTerminalInput(Data(text.utf8))
  }

  /// Send raw emulator-generated bytes (keystrokes, escape replies) to the PTY.
  func sendRaw(_ bytes: ArraySlice<UInt8>) {
    enqueueTerminalInput(Data(bytes), mayContainDeviceReplies: true)
  }

  /// Send common control characters serially with error handling.
  public func sendControlCharacter(_ char: Character) {
    guard let ascii = char.asciiValue else { return }
    enqueueTerminalInput(Data([ascii & 0x1F]))
  }

  private func enqueueTerminalInput(_ data: Data, mayContainDeviceReplies: Bool = false) {
    guard let session, !data.isEmpty else { return }
    ioQueue.async { [weak self, weak session] in
      guard let self, let session else { return }
      let isDeviceReply = mayContainDeviceReplies && data.first == 0x1B &&
        String(decoding: data, as: UTF8.self).wholeMatch(
          of: #/(?:\x1B\[(?:[?>][0-9;]*c|[0-9]+;[0-9]+R)|\x1B\][^\x00-\x1F\x7F]*(?:\x07|\x1B\\))+/#
        ) != nil
      do {
        try session.write(data: data)
        if !isDeviceReply { self.typedInput.consume(data) }
      } catch {
        if !isDeviceReply { self.typedInput.markOpaque() }
        Task { @MainActor [weak self] in
          guard let self, self.session === session else { return }
          self.appendOutput("\n[I/O error: \(terminalDiagnostic(error))]\n")
        }
      }
    }
  }

  /// Resize remote terminal dimensions.
  public func resize(rows: UInt16, columns: UInt16) {
    guard let session = session else { return }
    ioQueue.async { [weak self, weak session] in
      guard let session = session else { return }
      do {
        try session.resize(rows: rows, columns: columns)
      } catch {
        Task { @MainActor [weak self] in
          guard let self = self, self.session === session else { return }
          self.appendOutput("\n[Resize error: \(terminalDiagnostic(error))]\n")
        }
      }
    }
  }

  func appendOutput(_ newText: String) {
    terminalOutput.append(newText)
    if terminalOutput.count > maxTerminalCharacters {
      let excess = terminalOutput.count - maxTerminalCharacters
      terminalOutput.removeFirst(excess)
    }
  }

  private func terminalDiagnostic(_ error: Error) -> String {
    (error as? AppCoreLocalizedError)?.displayDescription(locale: Locale(identifier: "en"))
      ?? error.localizedDescription
  }

  private var isTerminalState: Bool {
    switch status {
    case .disconnected, .failed:
      return true
    default:
      return false
    }
  }
}

// shortcut: recognize common POSIX shell continuations, require an interrupt after ambiguous input.
private struct SSHShellInput {
  private static let limit = 8 * 1024
  private var line: [UInt8] = []
  private var quote: UInt8?
  private var resumeDoubleQuote = false
  private var groups: [(closer: UInt8, resumeQuote: UInt8?)] = []
  private var compounds: [String] = []
  private var heredocs: [(delimiter: String, stripTabs: Bool)] = []
  private var readingHeredoc = false
  private var trailingEscape = false
  private var trailingOperator = false
  private var commandPosition = true
  private var expectingFunctionName = false
  private var awaitingFunctionBody = false
  private var opaque = false
  private var previousWasCR = false
  private var continuationBytes = 0

  var isPending: Bool {
    opaque || !line.isEmpty || quote != nil || !groups.isEmpty || !compounds.isEmpty ||
      !heredocs.isEmpty || trailingEscape || trailingOperator || expectingFunctionName || awaitingFunctionBody
  }

  mutating func markOpaque() {
    self = Self()
    opaque = true
  }

  mutating func consume(_ data: Data) {
    for byte in data {
      if byte == 3 {
        self = Self()
        continue
      }
      guard !opaque else { continue }
      let isCRLF = byte == 10 && previousWasCR
      previousWasCR = byte == 13
      if isCRLF { continue }
      if byte == 10 || byte == 13 {
        let beforeLine = self
        finishLine()
        if trailingEscape && !opaque {
          self = beforeLine
          line.removeLast()
          trailingEscape = true
        }
        if !isPending { continuationBytes = 0 }
      } else if (byte < 32 && !(byte == 9 && readingHeredoc)) || byte == 127 || continuationBytes == Self.limit {
        markOpaque()
      } else {
        continuationBytes += 1
        line.append(byte)
      }
    }
  }

  private mutating func finishLine() {
    defer { line.removeAll(keepingCapacity: true) }
    if readingHeredoc {
      let heredoc = heredocs[0]
      let text = String(decoding: line, as: UTF8.self)
      let candidate = heredoc.stripTabs ? text.drop(while: { $0 == "\t" }) : text[...]
      if candidate.utf8.elementsEqual(heredoc.delimiter.utf8) {
        heredocs.removeFirst()
        readingHeredoc = !heredocs.isEmpty
      }
      return
    }

    trailingEscape = false
    var index = 0
    var wordStart = 0
    var plainWord = true
    var lastWordInCommandPosition = false
    while index < line.count {
      let byte = line[index]
      if let activeQuote = quote {
        if byte == activeQuote {
          quote = activeQuote == 96 && resumeDoubleQuote ? 34 : nil
          if activeQuote == 96 { resumeDoubleQuote = false }
        } else if byte == 92 && activeQuote != 39 {
          index += 1
          trailingEscape = index == line.count
        } else if activeQuote == 34 && byte == 36 && line.dropFirst(index + 1).first == 40 {
          groups.append((41, activeQuote))
          quote = nil
          commandPosition = true
          index += 2
          wordStart = index
          plainWord = true
          continue
        } else if activeQuote == 34 && byte == 96 {
          quote = 96
          resumeDoubleQuote = true
        }
        index += 1
        continue
      }

      switch byte {
      case 34, 39, 96:
        quote = byte
        plainWord = false
      case 92:
        plainWord = false
        index += 1
        trailingEscape = index == line.count
      case 35 where index == wordStart:
        wordStart = line.count
        index = line.count
        continue
      case 9, 32, 38, 40, 41, 59, 60, 62, 124:
        if wordStart < index {
          lastWordInCommandPosition = finishWord(wordStart..<index, plain: plainWord)
        }
        let next = line.dropFirst(index + 1).first
        switch byte {
        case 38, 124, 59:
          trailingOperator = byte == 124 || (byte == 38 && next == 38)
          commandPosition = true
          if (next == byte && byte != 59) || (byte == 124 && next == 38) { index += 1 }
        case 40:
          if lastWordInCommandPosition,
             let closing = line[(index + 1)...].firstIndex(where: { $0 != 32 && $0 != 9 }),
             line[closing] == 41 {
            awaitingFunctionBody = true
            index = closing
          } else {
            awaitingFunctionBody = false
            groups.append((41, nil))
          }
          commandPosition = true
          trailingOperator = false
        case 41:
          if groups.last?.closer == 41 && compounds.last != "esac" {
            quote = groups.removeLast().resumeQuote
          }
          trailingOperator = false
          commandPosition = true
        case 60 where next == 60:
          index += 2
          if line.dropFirst(index).first == 60 {
            trailingOperator = true
          } else {
            let suffix = String(decoding: line[index...], as: UTF8.self)
            guard let match = suffix.prefixMatch(
              of: #/(-?)[ \t]*(?:'([^']*)'|"([^"\\]*)"|\\?([a-zA-Z0-9_./-]+))(?=$|[ \t;&|<>()])/#
            ) else { markOpaque(); return }
            let delimiter = match.2 ?? match.3 ?? match.4 ?? ""
            heredocs.append((String(delimiter), match.1 == "-"))
            index += match.0.utf8.count - 1
            trailingOperator = false
          }
        case 60, 62:
          if next == byte { index += 1 }
          trailingOperator = true
        default: break
        }
        if byte != 9 && byte != 32 { lastWordInCommandPosition = false }
        wordStart = index + 1
        plainWord = true
      default: break
      }
      index += 1
    }
    if quote == nil && !trailingEscape {
      finishWord(wordStart..<index, plain: plainWord)
      readingHeredoc = !heredocs.isEmpty && !trailingOperator
      if !trailingOperator { commandPosition = true }
    }
  }

  @discardableResult
  private mutating func finishWord(_ range: Range<Int>, plain: Bool) -> Bool {
    guard !range.isEmpty else { return false }
    let word = plain ? String(decoding: line[range], as: UTF8.self) : ""
    trailingOperator = false
    guard commandPosition else { return false }
    if expectingFunctionName {
      guard plain else { return false }
      expectingFunctionName = false
      awaitingFunctionBody = true
      return true
    }
    awaitingFunctionBody = false
    switch word {
    case "function":
      expectingFunctionName = true
      return false
    case "if": compounds.append("fi")
    case "for", "while", "until", "select": compounds.append("done")
    case "case": compounds.append("esac")
    case "fi", "done", "esac":
      if compounds.last == word { compounds.removeLast() }
    case "{":
      groups.append((125, nil))
      return false
    case "}":
      if groups.last?.closer == 125 { groups.removeLast() }
    case "then", "do", "else", "elif", "!":
      return false
    default:
      commandPosition = false
      return plain
    }
    commandPosition = false
    return false
  }
}
