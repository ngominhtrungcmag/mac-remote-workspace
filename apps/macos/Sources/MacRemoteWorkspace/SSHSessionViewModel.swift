import AppCore
import Combine
import Foundation
import SwiftUI

/// View model managing an interactive native SSH session lifecycle, host trust review, and terminal I/O.
@MainActor
public final class SSHSessionViewModel: ObservableObject {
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

  @Published public private(set) var status: SessionStatus = .idle
  @Published public private(set) var terminalOutput: String = ""
  @Published public var inputBuffer: String = ""
  @Published public private(set) var localTunnels: [NativeSSHTunnelSummary] = []
  @Published public private(set) var tunnelError: String?

  public let host: HostRecord
  private var session: NativeSSHSession?

  private let sessionCoordinator = NativeSSHSessionCoordinator()

  // Track active pending trust challenge and target connection parameters
  private var activeChallenge: SSHHostTrustChallenge?
  private var pendingConnectionTarget: (username: String, port: Int, knownHostsURL: URL, agentSocketURL: URL?)?

  private var outputBuffer = SSHOutputBuffer(capacity: 102400) // 100 KB bounded buffer
  private final class DrainTimerHolder: @unchecked Sendable {
    private var timer: Timer?

    func setTimer(_ t: Timer) {
      timer?.invalidate()
      timer = t
    }

    func invalidate() {
      timer?.invalidate()
      timer = nil
    }
  }

  private let drainTimerHolder = DrainTimerHolder()
  private let maxTerminalCharacters: Int = 100_000

  private let ioQueue = DispatchQueue(label: "com.macremoteworkspace.ssh.io", qos: .userInitiated)

  public init(host: HostRecord) {
    self.host = host
    startDrainTimer()
  }

  deinit {
    drainTimerHolder.invalidate()
    let currentSession = session
    if let currentSession {
      DispatchQueue.global(qos: .utility).async {
        currentSession.close()
      }
    }
  }

  private func startDrainTimer() {
    let t = Timer.scheduledTimer(withTimeInterval: 0.05, repeats: true) { [weak self] _ in
      Task { @MainActor [weak self] in
        self?.drainOutput()
      }
    }
    drainTimerHolder.setTimer(t)
  }

  private func drainOutput() {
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
    agentSocketURL: URL? = nil
  ) {
    guard status == .idle || isTerminalState else { return }

    // Invalidate sessionID at START of connect before closing old session or any prerequisite validation.
    let thisSessionID = sessionCoordinator.reset()
    self.activeChallenge = nil
    self.pendingConnectionTarget = nil

    self.outputBuffer = SSHOutputBuffer(capacity: 102400)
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

    let hostsURL = knownHostsURL ?? NativeSSHHostTrustService.defaultKnownHostsURL
    let sockPath = agentSocketURL?.path ?? ProcessInfo.processInfo.environment["SSH_AUTH_SOCK"] ?? ""
    guard !sockPath.isEmpty, FileManager.default.fileExists(atPath: sockPath) else {
      status = .failed("No active SSH agent found (SSH_AUTH_SOCK is missing or invalid). Please start an agent or add your keys.")
      return
    }
    let agentURL = URL(fileURLWithPath: sockPath)

    self.pendingConnectionTarget = (
      username: username,
      port: port,
      knownHostsURL: hostsURL,
      agentSocketURL: agentURL
    )

    self.status = .verifyingHost(host: host.address, port: port)

    let trustService = NativeSSHHostTrustService(knownHostsFileURL: hostsURL)
    let targetHost = host.address

    let coordinator = self.sessionCoordinator
    let isCancelled: @Sendable () -> Bool = { !coordinator.isValid(thisSessionID) }
    // Run out-of-band host trust evaluation in background
    DispatchQueue.global(qos: .userInitiated).async { [weak self] in
      guard coordinator.isValid(thisSessionID) else { return }

      do {
        let trustStatus = try trustService.evaluateEndpoint(host: targetHost, port: port, isCancelled: isCancelled)
        DispatchQueue.main.async { [weak self] in
          guard let self = self, coordinator.isValid(thisSessionID) else { return }
          switch trustStatus {
          case .trusted:
            // Host is strictly known and verified. Proceed directly with OpenSSH connection.
            self.launchSSHSession(
              username: username,
              port: port,
              knownHostsURL: hostsURL,
              agentURL: agentURL,
              sessionID: thisSessionID
            )

          case .unknown(let challenge):
            // Unknown host key: require explicit out-of-band user approval.
            self.activeChallenge = challenge
            self.status = .hostTrustRequired(challenge: challenge)

          case .mismatch(let recorded, let presented):
            // Mismatch: hard block, no authentication attempt.
            self.activeChallenge = nil
            self.status = .hostKeyMismatch(recordedKeys: recorded, presentedKey: presented)
          }
        }
      } catch {
        DispatchQueue.main.async { [weak self] in
          guard let self = self, coordinator.isValid(thisSessionID) else { return }
          self.status = .failed("Host key verification failed: \(error.localizedDescription)")
        }
      }
    }
  }

  // MARK: - Trust Decision Handling

  /// User accepts and trusts the presented host key.
  /// Persists into known_hosts and proceeds with connection under strict checking.
  public func approveTrustChallenge() {
    guard case .hostTrustRequired(let challenge) = status,
          let active = self.activeChallenge,
          active.id == challenge.id,
          let target = self.pendingConnectionTarget else {
      return
    }

    guard challenge.host == host.address, challenge.port == target.port else {
      self.activeChallenge = nil
      self.pendingConnectionTarget = nil
      self.status = .failed("Host trust challenge no longer matches the active connection.")
      return
    }

    let thisSessionID = sessionCoordinator.reset()
    let trustService = NativeSSHHostTrustService(knownHostsFileURL: target.knownHostsURL)
    let coordinator = self.sessionCoordinator
    let targetHost = host.address
    let isCancelled: @Sendable () -> Bool = { !coordinator.isValid(thisSessionID) }

    self.status = .connecting
    self.activeChallenge = nil

    DispatchQueue.global(qos: .userInitiated).async { [weak self] in
      guard coordinator.isValid(thisSessionID) else { return }

      do {
        try trustService.approveChallenge(
          challenge,
          expectedHost: targetHost,
          expectedPort: target.port,
          isCancelled: isCancelled,
          authorizePersistence: { persist in
            try coordinator.performIfValid(thisSessionID, operation: persist)
          }
        )

        guard coordinator.isValid(thisSessionID) else { return }

        DispatchQueue.main.async { [weak self] in
          guard let self = self, coordinator.isValid(thisSessionID) else { return }

          self.launchSSHSession(
            username: target.username,
            port: target.port,
            knownHostsURL: target.knownHostsURL,
            agentURL: target.agentSocketURL,
            sessionID: thisSessionID
          )
        }
      } catch {
        DispatchQueue.main.async { [weak self] in
          guard let self = self, coordinator.isValid(thisSessionID) else { return }
          self.status = .failed("Failed to persist host trust: \(error.localizedDescription)")
        }
      }
    }
  }

  /// User rejects the trust challenge or cancels. No authentication attempt is made.
  public func rejectTrustChallenge() {
    sessionCoordinator.invalidate()
    self.activeChallenge = nil
    self.pendingConnectionTarget = nil
    self.status = .disconnected(exitCode: nil)
  }

  // MARK: - Internal Session Launch

  private func launchSSHSession(
    username: String,
    port: Int,
    knownHostsURL: URL,
    agentURL: URL?,
    sessionID: UUID
  ) {
    let authMethod: NativeSSHAuthentication
    if let agentURL = agentURL {
      authMethod = .agent(socketURL: agentURL)
    } else {
      status = .failed("SSH agent socket unavailable.")
      return
    }

    let config = NativeSSHConfiguration(
      host: host.address,
      port: port,
      username: username,
      knownHostsFileURL: knownHostsURL,
      authentication: authMethod,
      initialTerminalSize: NativeSSHTerminalSize(rows: 24, columns: 80),
      termEnvironment: "xterm-256color"
    )

    do {
      try NativeSSHSession.validate(configuration: config)
    } catch {
      status = .failed(error.localizedDescription)
      return
    }

    let newSession = NativeSSHSession(configuration: config)
    self.session = newSession
    self.status = .connecting

    let buf = self.outputBuffer
    newSession.onOutput = { data in
      buf.append(data)
    }

    newSession.onStateChange = { [weak self, weak newSession] state in
      DispatchQueue.main.async { [weak self] in
        guard let self = self, self.sessionCoordinator.isValid(sessionID) else { return }
        let currentState = newSession?.state ?? state
        switch currentState {
        case .idle:
          self.status = .idle
        case .connecting:
          self.status = .connecting
        case .running:
          self.status = .running
        case .disconnected(let code):
          self.drainOutput()
          self.localTunnels = []
          self.status = .disconnected(exitCode: code)
        case .failed(let msg):
          self.drainOutput()
          self.status = .failed(msg)
        }
      }
    }

    let coordinator = self.sessionCoordinator
    DispatchQueue.global(qos: .userInitiated).async { [weak self] in
      do {
        try newSession.start()
      } catch {
        DispatchQueue.main.async { [weak self] in
          guard let self = self, coordinator.isValid(sessionID) else { return }
          self.status = .failed(error.localizedDescription)
        }
      }
    }
  }

  /// Disconnect and terminate the underlying session process safely off main thread.
  public func disconnect() {
    sessionCoordinator.invalidate()
    self.activeChallenge = nil
    self.pendingConnectionTarget = nil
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
    sessionCoordinator.invalidate()
    self.activeChallenge = nil
    self.pendingConnectionTarget = nil
    localTunnels = []
    tunnelError = nil
    drainTimerHolder.invalidate()
    let currentSession = session
    session = nil
    currentSession?.close()
    drainOutput()
    status = .disconnected(exitCode: nil)
  }

  /// Start a strictly authenticated local forward from the active SSH session.
  public func startLocalTunnel(localPort: Int, remoteHost: String, remotePort: Int) {
    guard status == .running, let session else {
      tunnelError = "Connect to the SSH host before starting a tunnel."
      return
    }

    tunnelError = nil
    let tunnelConfiguration = NativeSSHLocalTunnelConfiguration(
      localPort: localPort,
      remoteHost: remoteHost,
      remotePort: remotePort
    )
    let currentSession = session
    ioQueue.async { [weak self, currentSession] in
      do {
        _ = try currentSession.startLocalTunnel(configuration: tunnelConfiguration) { [weak self, currentSession] _ in
          DispatchQueue.main.async { [weak self, currentSession] in
            guard let self, self.session === currentSession else { return }
            self.localTunnels = currentSession.localTunnelSummaries
          }
        }
        DispatchQueue.main.async { [weak self, currentSession] in
          guard let self, self.session === currentSession else { return }
          self.localTunnels = currentSession.localTunnelSummaries
        }
      } catch {
        DispatchQueue.main.async { [weak self, currentSession] in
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
      DispatchQueue.main.async { [weak self, currentSession] in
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

  /// Send raw string to the PTY serially with error handling.
  public func send(_ text: String) {
    guard let session = session else { return }
    ioQueue.async { [weak self, weak session] in
      guard let session = session else { return }
      do {
        try session.write(string: text)
      } catch {
        DispatchQueue.main.async { [weak self] in
          guard let self = self, self.session === session else { return }
          self.appendOutput("\n[I/O error: \(error.localizedDescription)]\n")
        }
      }
    }
  }

  /// Send common control characters serially with error handling.
  public func sendControlCharacter(_ char: Character) {
    guard let ascii = char.asciiValue else { return }
    let ctrlCode = ascii & 0x1F
    let data = Data([ctrlCode])
    guard let session = session else { return }
    ioQueue.async { [weak self, weak session] in
      guard let session = session else { return }
      do {
        try session.write(data: data)
      } catch {
        DispatchQueue.main.async { [weak self] in
          guard let self = self, self.session === session else { return }
          self.appendOutput("\n[I/O error: \(error.localizedDescription)]\n")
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
        DispatchQueue.main.async { [weak self] in
          guard let self = self, self.session === session else { return }
          self.appendOutput("\n[Resize error: \(error.localizedDescription)]\n")
        }
      }
    }
  }

  private func appendOutput(_ newText: String) {
    terminalOutput.append(newText)
    if terminalOutput.count > maxTerminalCharacters {
      let excess = terminalOutput.count - maxTerminalCharacters
      terminalOutput.removeFirst(excess)
    }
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
