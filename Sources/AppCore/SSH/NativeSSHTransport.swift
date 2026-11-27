import Darwin
import Foundation

/// Represents the authentication method used by NativeSSHTransport.
public enum NativeSSHAuthentication: Sendable, Equatable {
  /// Use an active ssh-agent specified by the socket URL.
  case agent(socketURL: URL)
  /// Use an identity file (private key).
  case identityFile(URL)
  /// Fetch a password or key passphrase from the macOS Keychain through a
  /// short-lived askpass helper. `service` and `account` are opaque
  /// metadata references — no secret value travels in argv, environment, or
  /// the PTY. Authentication is still limited to one password attempt.
  case keychainAskpass(service: String, account: String, identityFile: URL?)
}

/// Represents the terminal dimensions for PTY allocation.
public struct NativeSSHTerminalSize: Sendable, Equatable {
  public var rows: UInt16
  public var columns: UInt16

  public init(rows: UInt16 = 24, columns: UInt16 = 80) {
    self.rows = max(1, rows)
    self.columns = max(1, columns)
  }
}

/// Target endpoint and configuration for an SSH session.
public struct NativeSSHConfiguration: Sendable, Equatable {
  public let host: String
  public let port: Int
  public let username: String
  public let knownHostsFileURL: URL
  public let authentication: NativeSSHAuthentication
  public let proxyJump: NativeSSHProxyJumpEndpoint?
  public let initialTerminalSize: NativeSSHTerminalSize
  public let termEnvironment: String

  public init(
    host: String,
    port: Int = 22,
    username: String,
    knownHostsFileURL: URL,
    authentication: NativeSSHAuthentication,
    proxyJump: NativeSSHProxyJumpEndpoint? = nil,
    initialTerminalSize: NativeSSHTerminalSize = NativeSSHTerminalSize(),
    termEnvironment: String = "xterm-256color"
  ) {
    self.host = host
    self.port = port
    self.username = username
    self.knownHostsFileURL = knownHostsFileURL
    self.authentication = authentication
    self.proxyJump = proxyJump
    self.initialTerminalSize = initialTerminalSize
    self.termEnvironment = termEnvironment
  }
}

/// A managed loopback TCP forward or SOCKS proxy owned by one SSH session.

/// High-level session lifecycle state.
public enum NativeSSHSessionState: Sendable, Equatable {
  case idle
  case connecting
  case running
  case disconnected(exitCode: Int32?)
  case failed(String)

  /// Backwards-compatible alias for running state.
  public static var connected: NativeSSHSessionState {
    .running
  }
}

/// Errors raised by the NativeSSH subsystem.
public enum NativeSSHError: Error, Equatable, AppCoreLocalizedError {
  case invalidHost(String)
  case invalidPort(Int)
  case invalidUsername(String)
  case missingKnownHostsFile(String)
  case missingIdentityFile(String)
  case missingAgentSocket(String)
  case hostVerificationFailed(details: String)
  case authenticationFailed(details: String)
  case connectionFailed(details: String)
  case systemCallFailed(String, Int32)
  case sessionAlreadyRunning
  case sessionNotRunning
  case ptyClosed
  case operationTimedOut
  case invalidTunnelHost
  case invalidDynamicTunnelPort(Int)
  case tunnelLimitReached
  case invalidAskpassReference
  case askpassUnavailable

  public func displayDescription(locale: Locale?) -> String? {
    switch self {
    case .invalidHost(let host):
      return AppCoreLocalization.format(
        "Invalid host '%1$@'. Host must be a valid DNS hostname or IPv4/IPv6 address and cannot start with '-'.",
        host, locale: locale)
    case .invalidPort(let port):
      return AppCoreLocalization.format("Invalid port '%1$@'. Port must be between 1 and 65535.", String(port), locale: locale)
    case .invalidUsername(let user):
      return AppCoreLocalization.format(
        "Invalid username '%1$@'. Username cannot be empty, start with '-', or contain control characters.",
        user, locale: locale)
    case .missingKnownHostsFile(let path):
      return AppCoreLocalization.format("Known hosts file does not exist or is not readable: %1$@", path, locale: locale)
    case .missingIdentityFile(let path):
      return AppCoreLocalization.format("Identity file does not exist or is not readable: %1$@", path, locale: locale)
    case .missingAgentSocket(let path):
      return AppCoreLocalization.format("SSH agent socket does not exist: %1$@", path, locale: locale)
    case .hostVerificationFailed(let details):
      return AppCoreLocalization.format("Strict host key verification failed: %1$@", details, locale: locale)
    case .authenticationFailed(let details):
      return AppCoreLocalization.format("SSH authentication failed: %1$@", details, locale: locale)
    case .connectionFailed(let details):
      return AppCoreLocalization.format("SSH connection failed: %1$@", details, locale: locale)
    case .systemCallFailed(let name, let errno):
      return AppCoreLocalization.format("System call '%1$@' failed with errno %2$@.", name, String(errno), locale: locale)
    case .sessionAlreadyRunning:
      return AppCoreLocalization.string("Session is already active.", locale: locale)
    case .sessionNotRunning:
      return AppCoreLocalization.string("Session is not running.", locale: locale)
    case .ptyClosed:
      return AppCoreLocalization.string("PTY descriptor closed.", locale: locale)
    case .operationTimedOut:
      return AppCoreLocalization.string("Operation timed out.", locale: locale)
    case .invalidDynamicTunnelPort(let port):
      return AppCoreLocalization.format("Invalid SOCKS port '%1$@'. Port must be between 1024 and 65535.", String(port), locale: locale)
    case .invalidTunnelHost:
      return AppCoreLocalization.string("Invalid remote tunnel target host.", locale: locale)
    case .tunnelLimitReached:
      return AppCoreLocalization.string("This SSH session already has the maximum number of local tunnels.", locale: locale)
    case .invalidAskpassReference:
      return AppCoreLocalization.string("The Keychain credential reference is invalid.", locale: locale)
    case .askpassUnavailable:
      return AppCoreLocalization.string("The Keychain askpass helper could not be prepared.", locale: locale)
    }
  }
}

/// Native OpenSSH transport session managing process lifecycle, PTY I/O, and strict host isolation.
public final class NativeSSHSession: @unchecked Sendable {
  public let id: UUID
  public let configuration: NativeSSHConfiguration

  private let lock = NSLock()
  private var _state: NativeSSHSessionState = .idle
  private var process: Process?
  private var proxyJumpConfigurationFile: NativeSSHProxyJumpConfigurationFile?
  private var askpassHelper: KeychainAskpassHelper?
  private var masterFD: Int32 = -1
  private var readSource: DispatchSourceRead?
  private var diagnosticSource: DispatchSourceRead?
  private var diagnosticBootstrapFD: Int32 = -1
  private var diagnosticLine = [UInt8]()
  private var discardingDiagnosticLine = false
  private var authenticated = false
  private var authenticatedCallback: (@Sendable () -> Void)?
  private var tunnelController = SSHTunnelController()
  private var isClosed = false
  private var terminationStatus: Int32?

  public static let maximumLocalTunnels = 4

  public var onOutput: (@Sendable (Data) -> Void)?
  public var onStateChange: (@Sendable (NativeSSHSessionState) -> Void)?

  public var onAuthenticated: (@Sendable () -> Void)? {
    get { lock.withLock { authenticatedCallback } }
    set { lock.withLock { authenticatedCallback = newValue } }
  }

  public var isAuthenticated: Bool {
    lock.withLock { authenticated }
  }

  public var state: NativeSSHSessionState {
    lock.lock()
    defer { lock.unlock() }
    return _state
  }

  public var localTunnelSummaries: [NativeSSHTunnelSummary] {
    lock.lock()
    defer { lock.unlock() }
    return tunnelController.summaries
  }

  /// Start a local forward or dynamic SOCKS proxy using a strict child tied to this session.
  public func startLocalTunnel(
    configuration tunnelConfiguration: NativeSSHLocalTunnelConfiguration,
    onStateChange: (@Sendable (NativeSSHTunnelState) -> Void)? = nil
  ) throws -> NativeSSHTunnel {
    try Self.validate(localTunnel: tunnelConfiguration)

    lock.lock()
    guard _state == .running, !isClosed else {
      lock.unlock()
      throw NativeSSHError.sessionNotRunning
    }
    let tunnel: NativeSSHTunnel
    do {
      tunnel = try tunnelController.register(
        configuration: configuration,
        proxyJumpConfigurationFile: proxyJumpConfigurationFile,
        tunnelConfiguration: tunnelConfiguration,
        onStateChange: onStateChange
      )
    } catch {
      lock.unlock()
      throw error
    }
    lock.unlock()

    do {
      try tunnel.start()
      return tunnel
    } catch {
      lock.lock()
      tunnelController.remove(id: tunnel.id)
      lock.unlock()
      throw error
    }
  }

  /// Stop and forget one tunnel. Returns false when the tunnel is already absent.
  @discardableResult
  public func stopLocalTunnel(id: UUID) -> Bool {
    lock.lock()
    let tunnel = tunnelController.remove(id: id)
    lock.unlock()

    guard let tunnel else { return false }
    tunnel.stop()
    return true
  }

  #if DEBUG
  package convenience init(testWriteFD: Int32) {
    self.init(configuration: .init(host: "localhost", port: 22, username: "test",
                                  knownHostsFileURL: URL(fileURLWithPath: "/dev/null"),
                                  authentication: .agent(socketURL: URL(fileURLWithPath: "/dev/null"))))
    masterFD = testWriteFD
    _state = .running
    authenticated = true
  }
  #endif

  public init(id: UUID = UUID(), configuration: NativeSSHConfiguration) {
    self.id = id
    self.configuration = configuration
  }

  deinit {
    close()
  }

  // MARK: - Lifecycle

  /// Launch the SSH session using local PTY and system `/usr/bin/ssh`.
  public func start() throws {
    try Self.validate(configuration: configuration)
    let proxyConfigFile = try configuration.proxyJump.map { _ in
      try NativeSSHProxyJumpConfigurationFile.create(for: configuration)
    }

    lock.lock()
    guard _state == .idle, !isClosed else {
      lock.unlock()
      throw NativeSSHError.sessionAlreadyRunning
    }
    _state = .connecting
    lock.unlock()

    var master: Int32 = -1
    var slave: Int32 = -1
    var size = winsize(
      ws_row: configuration.initialTerminalSize.rows,
      ws_col: configuration.initialTerminalSize.columns,
      ws_xpixel: 0,
      ws_ypixel: 0
    )

    guard openpty(&master, &slave, nil, nil, &size) == 0 else {
      let code = errno
      lock.lock()
      _state = .idle
      lock.unlock()
      throw NativeSSHError.systemCallFailed("openpty", code)
    }

    let flags = fcntl(master, F_GETFL)
    guard flags >= 0, fcntl(master, F_SETFL, flags | O_NONBLOCK) == 0 else {
      let code = errno
      Darwin.close(master)
      Darwin.close(slave)
      lock.lock()
      _state = .idle
      lock.unlock()
      throw NativeSSHError.systemCallFailed("fcntl(O_NONBLOCK)", code)
    }

    let slaveHandle = FileHandle(fileDescriptor: slave, closeOnDealloc: false)
    let proc = Process()
    proc.executableURL = URL(fileURLWithPath: "/usr/bin/ssh")
    var env: [String: String] = [
      "PATH": "/usr/bin:/bin",
      "LC_ALL": "C",
      "TERM": configuration.termEnvironment,
      "HOME": NSHomeDirectory(),
    ]

    switch configuration.authentication {
    case .agent(let socketURL):
      env["SSH_AUTH_SOCK"] = socketURL.path
    case .identityFile:
      env["SSH_AUTH_SOCK"] = ""
    case .keychainAskpass:
      env["SSH_AUTH_SOCK"] = ""
    }

    // Install the short-lived askpass helper before launching when using a
    // Keychain credential. The helper file contains no secret values.
    var askpassHelper: KeychainAskpassHelper?
      if case .keychainAskpass = configuration.authentication {
      do {
        let helper = try KeychainAskpassHelper.install(for: configuration, isCancelled: { [weak self] in
          guard let self else { return true }
          self.lock.lock()
          defer { self.lock.unlock() }
          return self.isClosed
        })
        askpassHelper = helper
        env.merge(helper.childEnvironment(for: configuration.authentication)) { _, new in new }
      } catch {
        Darwin.close(master)
        Darwin.close(slave)
        lock.lock()
        _state = .idle
        lock.unlock()
        throw NativeSSHError.askpassUnavailable
      }
    }

    proc.environment = env
    proc.standardInput = slaveHandle
    proc.standardOutput = slaveHandle
    proc.standardError = slaveHandle

    proc.terminationHandler = { [weak self] p in
      self?.handleTermination(status: p.terminationStatus)
    }

    // Check if session was closed while configuring
    lock.lock()
    if isClosed {
      lock.unlock()
      Darwin.close(master)
      Darwin.close(slave)
      throw NativeSSHError.sessionNotRunning
    }
    self.process = proc
    self.proxyJumpConfigurationFile = proxyConfigFile
    self.askpassHelper = askpassHelper
    self.masterFD = master
    // Keep launch and reader registration atomic with close().

    do {
      let diagnosticPath = try setupAuthenticationReaderLocked()
      proc.arguments = Self.buildSSHArguments(
        for: configuration,
        proxyJumpConfigURL: proxyConfigFile?.fileURL,
        jumpAlias: proxyConfigFile?.jumpAlias,
        diagnosticLogPath: diagnosticPath
      )
      try proc.run()
    } catch {
      stopAuthenticationReaderLocked()
      Darwin.close(master)
      Darwin.close(slave)
      self.process = nil
      self.proxyJumpConfigurationFile = nil
      if let installedHelper = self.askpassHelper{
        self.askpassHelper = nil
        installedHelper.cleanup()
      }
      self.masterFD = -1
      self._state = .idle
      lock.unlock()
      RedactedLogger.shared.error("ssh", "connect failed \(configuration.host):\(configuration.port)")
      throw NativeSSHError.connectionFailed(details: error.localizedDescription)
    }

    // Close slave handle in parent process; child owns its duplicated descriptor
    Darwin.close(slave)

    var notifyRunning = false
    var stateCallback: (@Sendable (NativeSSHSessionState) -> Void)?
    var killedProcess: Process?
    if isClosed {
      killedProcess = self.process
      self.process = nil
      let fdToClose = self.masterFD
      self.masterFD = -1
      if fdToClose >= 0 {
        Darwin.close(fdToClose)
      }
    } else {
      self._state = .running
      notifyRunning = true
      stateCallback = self.onStateChange
      setupReadSourceLocked(for: master)
    }
    lock.unlock()

    if let procToKill = killedProcess {
      Self.terminateProcess(procToKill)
    }

    if notifyRunning {
      RedactedLogger.shared.info("ssh", "connected \(configuration.host):\(configuration.port)")
      stateCallback?(.running)
    }
  }

  static func isAuthenticatedLogLine(_ line: String, expectedHost: String) -> Bool {
    let host = expectedHost.lowercased()
    let prefix = "Authenticated to \(host) ("
    let line = line.trimmingCharacters(in: CharacterSet(charactersIn: "\r\n"))
    guard line.hasPrefix(prefix), line.hasSuffix("\".") else { return false }
    let fields = line.dropFirst(prefix.count).dropLast(2).components(separatedBy: ") using \"")
    guard fields.count == 2, !fields[1].isEmpty,
          fields[1].rangeOfCharacter(from: .controlCharacters) == nil,
          !fields[1].contains("\"") else { return false }
    if fields[0] == "via proxy" { return true }
    let endpoint = fields[0].components(separatedBy: "]:")
    guard endpoint.count == 2, endpoint[0].hasPrefix("["),
          !endpoint[1].isEmpty, endpoint[1].utf8.allSatisfy({ (48...57).contains($0) }) else { return false }
    let address = String(endpoint[0].dropFirst())
    var ipv4 = in_addr()
    var ipv6 = in6_addr()
    return !address.contains("\0")
      && (inet_pton(AF_INET, address, &ipv4) == 1
        || inet_pton(AF_INET6, String(address.prefix(while: { $0 != "%" })), &ipv6) == 1)
  }

  func setupAuthenticationReaderLocked() throws -> String {
    let directory = FileManager.default.temporaryDirectory
      .appendingPathComponent("mrw-ssh-log-\(UUID().uuidString)", isDirectory: true).path
    guard mkdir(directory, 0o700) == 0 else { throw NativeSSHError.systemCallFailed("mkdir", errno) }
    let path = directory + "/diagnostics"
    do {
      guard mkfifo(path, 0o600) == 0 else { throw NativeSSHError.systemCallFailed("mkfifo", errno) }
      let fd = open(path, O_RDONLY | O_NONBLOCK | O_CLOEXEC | O_NOFOLLOW)
      guard fd >= 0 else { throw NativeSSHError.systemCallFailed("open SSH diagnostic FIFO", errno) }
      // Keep the reader alive until OpenSSH opens its writer.
      let writerFD = open(path, O_WRONLY | O_NONBLOCK | O_CLOEXEC | O_NOFOLLOW)
      guard writerFD >= 0 else {
        let code = errno
        Darwin.close(fd)
        throw NativeSSHError.systemCallFailed("open SSH diagnostic FIFO writer", code)
      }
      diagnosticBootstrapFD = writerFD
      let source = DispatchSource.makeReadSource(fileDescriptor: fd, queue: .global(qos: .utility))
      source.setEventHandler { [weak self] in
        self?.readAuthenticationDiagnostics(fd: fd)
      }
      source.setCancelHandler {
        Darwin.close(fd)
        _ = unlink(path)
        _ = rmdir(directory)
      }
      diagnosticSource = source
      source.resume()
      return path
    } catch {
      _ = unlink(path)
      _ = rmdir(directory)
      throw error
    }
  }

  private static let verboseDiagnosticPrefixes = [
    "debug1:", "debug2:", "debug3:", "OpenSSH_", "Connecting to ", "Connection established.",
    "identity file ", "Executing proxy command:", "Executing implicit proxy command:",
    "Local version string ", "Remote protocol version ", "Authenticating to ", "Authenticated to ",
    "Transferred:", "Bytes per second:", "Exit status ",
  ]

  private func readAuthenticationDiagnostics(fd: Int32) {
    lock.lock()
    guard diagnosticSource != nil, !isClosed else {
      lock.unlock()
      return
    }

    var bytes = [UInt8](repeating: 0, count: 4096)
    let count = Darwin.read(fd, &bytes, bytes.count)
    guard count > 0 else {
      if count == 0 || (errno != EINTR && errno != EAGAIN) {
        stopAuthenticationReaderLocked()
      }
      lock.unlock()
      return
    }
    closeDiagnosticBootstrapWriterLocked()
    var callback: (@Sendable () -> Void)?
    var terminalDiagnostics = Data()
    for byte in bytes.prefix(count) {
      if byte == 10 {
        if !discardingDiagnosticLine {
          let line = String(decoding: diagnosticLine, as: UTF8.self)
          if Self.isAuthenticatedLogLine(line, expectedHost: configuration.host) {
            if !authenticated {
              authenticated = true
              callback = authenticatedCallback
            }
          } else if !line.isEmpty,
                    !Self.verboseDiagnosticPrefixes.contains(where: { line.hasPrefix($0) }),
                    !(line.hasPrefix("Identity file ") && line.contains(" type ")) {
            // Preserve local SSH errors and warnings redirected away from the PTY.
            terminalDiagnostics.append(contentsOf: diagnosticLine)
            terminalDiagnostics.append(contentsOf: [13, 10])
          }
        }
        diagnosticLine.removeAll(keepingCapacity: true)
        discardingDiagnosticLine = false
      } else if !discardingDiagnosticLine {
        if diagnosticLine.count == 4096 {
          discardingDiagnosticLine = true
        } else {
          diagnosticLine.append(byte)
        }
      }
    }
    let outputCallback = onOutput
    lock.unlock()

    if !terminalDiagnostics.isEmpty { outputCallback?(terminalDiagnostics) }
    callback?()
  }

  private func closeDiagnosticBootstrapWriterLocked() {
    if diagnosticBootstrapFD >= 0 {
      Darwin.close(diagnosticBootstrapFD)
      diagnosticBootstrapFD = -1
    }
  }

  private func stopAuthenticationReaderLocked() {
    closeDiagnosticBootstrapWriterLocked()
    diagnosticSource?.cancel()
    diagnosticSource = nil
    diagnosticLine.removeAll()
    discardingDiagnosticLine = false
  }

  private func setupReadSourceLocked(for fd: Int32) {
    // Called while holding `lock`
    let source = DispatchSource.makeReadSource(fileDescriptor: fd, queue: DispatchQueue.global(qos: .userInitiated))
    self.readSource = source

    source.setEventHandler { [weak self] in
      guard let self = self else { return }

      self.lock.lock()
      guard !self.isClosed, self.masterFD == fd else {
        self.lock.unlock()
        return
      }
      self.lock.unlock()

      var shouldCancel = false
      var buffer = [UInt8](repeating: 0, count: 8192)
      let bytesRead = Darwin.read(fd, &buffer, buffer.count)
      if bytesRead > 0 {
        let chunk = Data(buffer.prefix(bytesRead))
        let outputCallback = self.onOutput
        outputCallback?(chunk)
      } else if bytesRead == 0 || errno == EIO {
        self.lock.lock()
        if self.masterFD == fd {
          self.masterFD = -1
        }
        self.lock.unlock()
        shouldCancel = true
      }

      if shouldCancel {
        source.cancel()
      }
    }

    source.setCancelHandler {
      Darwin.close(fd)
    }

    source.resume()
  }

  // MARK: - Interactive I/O

  public typealias FirstWriteFence = (_ write: () -> Int?) -> Int?

  public func writeApprovedProposal(
    _ payload: String, withFirstWriteFence: @escaping FirstWriteFence
  ) -> MCPSSHProposalSendResult {
    writeApprovedProposal(Data(payload.utf8), timeout: 5, withFirstWriteFence: withFirstWriteFence)
  }

  func writeApprovedProposal(
    _ data: Data, timeout: TimeInterval, withFirstWriteFence: @escaping FirstWriteFence
  ) -> MCPSSHProposalSendResult {
    var offset = 0
    do {
      let sent = try write(data: data, timeout: timeout, offset: &offset, withFirstWriteFence: withFirstWriteFence)
      return sent ? .sent : .cancelled
    } catch {
      guard offset > 0 else { return .failed }
      close()
      return .partialWriteDisconnected
    }
  }

  /// Write interactive bytes into the PTY master descriptor with bounded retry and deadline.
  public func write(data: Data, timeout: TimeInterval = 5.0) throws {
    var offset = 0
    _ = try write(data: data, timeout: timeout, offset: &offset, withFirstWriteFence: nil)
  }

  private func write(
    data: Data, timeout: TimeInterval, offset: inout Int, withFirstWriteFence: FirstWriteFence?
  ) throws -> Bool {
    lock.lock()
    guard (_state == .running || _state == .connecting), masterFD >= 0, !isClosed else {
      lock.unlock()
      throw NativeSSHError.sessionNotRunning
    }
    // Duplicate master descriptor under lock so descriptor lifetime is independent of close().
    let writeFD = Darwin.dup(masterFD)
    lock.unlock()

    guard writeFD >= 0 else {
      throw NativeSSHError.systemCallFailed("dup", errno)
    }
    defer {
      Darwin.close(writeFD)
    }

    let deadline = ContinuousClock.now + .seconds(timeout)

    return try data.withUnsafeBytes { rawBuffer in
      guard let base = rawBuffer.baseAddress else { return true }
      while offset < rawBuffer.count {
        if withFirstWriteFence != nil, ContinuousClock.now >= deadline {
          throw NativeSSHError.operationTimedOut
        }
        let address = base.advanced(by: offset)
        let remaining = rawBuffer.count - offset
        let count: Int
        var writeError: Int32 = 0
        if offset == 0, let withFirstWriteFence {
          let result = lock.withLock {
            withFirstWriteFence {
              guard self.authenticated, !self.isClosed, self._state == .running else { return nil }
              let count = Darwin.write(writeFD, address, remaining)
              if count < 0 { writeError = errno }
              return count
            }
          }
          guard let firstCount = result else { return false }
          count = firstCount
        } else {
          let isStillRunning = lock.withLock { (_state == .running || _state == .connecting) && !isClosed }
          guard isStillRunning else { throw NativeSSHError.sessionNotRunning }
          count = Darwin.write(writeFD, address, remaining)
          if count < 0 { writeError = errno }
        }
        if count > 0 {
          offset += count
        } else if writeError == EINTR {
          continue
        } else if count == 0 || writeError == EAGAIN || writeError == EWOULDBLOCK {
          guard ContinuousClock.now < deadline else { throw NativeSSHError.operationTimedOut }
          usleep(1000)
        } else {
          throw NativeSSHError.systemCallFailed("write", writeError)
        }
      }
      return true
    }
  }

  /// Write UTF-8 string to the terminal.
  public func write(string: String, timeout: TimeInterval = 5.0) throws {
    guard let data = string.data(using: .utf8) else { return }
    try write(data: data, timeout: timeout)
  }

  /// Resize the PTY window and notify the remote terminal via SIGWINCH.
  public func resize(rows: UInt16, columns: UInt16) throws {
    lock.lock()
    guard masterFD >= 0, let proc = process, proc.isRunning, !isClosed else {
      lock.unlock()
      throw NativeSSHError.sessionNotRunning
    }
    let resizeFD = Darwin.dup(masterFD)
    let pid = proc.processIdentifier
    lock.unlock()

    guard resizeFD >= 0 else {
      throw NativeSSHError.systemCallFailed("dup", errno)
    }
    defer {
      Darwin.close(resizeFD)
    }

    lock.lock()
    let valid = !isClosed
    lock.unlock()
    guard valid else {
      throw NativeSSHError.sessionNotRunning
    }

    try Self.resizePTY(resizeFD, rows: rows, columns: columns)
    guard kill(pid, SIGWINCH) == 0 else {
      throw NativeSSHError.systemCallFailed("kill(SIGWINCH)", errno)
    }
  }

  static func resizePTY(_ fd: Int32, rows: UInt16, columns: UInt16) throws {
    var size = winsize(ws_row: max(1, rows), ws_col: max(1, columns), ws_xpixel: 0, ws_ypixel: 0)
    guard ioctl(fd, TIOCSWINSZ, &size) == 0 else {
      throw NativeSSHError.systemCallFailed("ioctl(TIOCSWINSZ)", errno)
    }
  }

  /// Close and cleanup the session gracefully and terminate process if active.
  public func close() {
    lock.lock()
    guard !isClosed else {
      lock.unlock()
      return
    }
    isClosed = true
    authenticated = false
    let proc = process
    process = nil
    let proxyConfigFile = proxyJumpConfigurationFile
    proxyJumpConfigurationFile = nil
    let askpassCleanup = askpassHelper
    askpassHelper = nil

    let activeTunnels = tunnelController.drain()

    let readSrc = readSource
    readSource = nil

    let fdToCloseDirectly: Int32
    if readSrc == nil && masterFD >= 0 {
      fdToCloseDirectly = masterFD
    } else {
      fdToCloseDirectly = -1
    }
    masterFD = -1

    let priorState = _state
    let termStatus = terminationStatus
    _state = .disconnected(exitCode: termStatus)
    let stateCallback = self.onStateChange
    lock.unlock()

    if let readSrc = readSrc {
      readSrc.cancel() // readSrc cancelHandler will close fd exactly once
    } else if fdToCloseDirectly >= 0 {
      Darwin.close(fdToCloseDirectly)
    }

    activeTunnels.forEach { $0.stop() }

    if let proc = proc {
      Self.terminateProcess(proc)
    }
    lock.withLock { stopAuthenticationReaderLocked() }
    if let askpassCleanup { askpassCleanup.cleanup() }
    withExtendedLifetime(proxyConfigFile) {}

    if case .disconnected = priorState {
      // already informed if prior state was disconnected
    } else {
      let finalExitCode = termStatus ?? proc?.terminationStatus
      stateCallback?(.disconnected(exitCode: finalExitCode))
    }
  }

  private func handleTermination(status: Int32) {
    lock.lock()
    self.terminationStatus = status
    closeDiagnosticBootstrapWriterLocked()
    let hasReader = readSource != nil || diagnosticSource != nil
    lock.unlock()

    // Drain both readers to EOF (bounded) so final ssh output and diagnostics are delivered.
    if hasReader {
      let deadline = Date().addingTimeInterval(0.5)
      while Date() < deadline {
        lock.lock()
        let drained = (masterFD < 0 && diagnosticSource == nil) || isClosed
        lock.unlock()
        if drained { break }
        usleep(10_000)
      }
    }

    lock.lock()
    guard !isClosed else {
      lock.unlock()
      return
    }
    authenticated = false
    stopAuthenticationReaderLocked()
    _state = .disconnected(exitCode: status)
    RedactedLogger.shared.info("ssh", "closed \(configuration.host):\(configuration.port) exit=\(status)")
    let callback = self.onStateChange
    let proxyConfigFile = proxyJumpConfigurationFile
    proxyJumpConfigurationFile = nil
    let askpassCleanup = askpassHelper
    askpassHelper = nil

    let activeTunnels = tunnelController.drain()

    let readSrc = readSource
    readSource = nil

    let fdToCloseDirectly: Int32
    if readSrc == nil && masterFD >= 0 {
      fdToCloseDirectly = masterFD
    } else {
      fdToCloseDirectly = -1
    }
    masterFD = -1
    lock.unlock()

    if let readSrc = readSrc {
      readSrc.cancel()
    } else if fdToCloseDirectly >= 0 {
      Darwin.close(fdToCloseDirectly)
    }

    activeTunnels.forEach { $0.stop() }

    callback?(.disconnected(exitCode: status))
    if let askpassCleanup { askpassCleanup.cleanup() }
    withExtendedLifetime(proxyConfigFile) {}
  }

  static func terminateProcess(_ proc: Process) {
    guard proc.isRunning else {
      proc.waitUntilExit()
      return
    }
    proc.terminate()
    let deadline = Date().addingTimeInterval(0.5)
    while proc.isRunning && Date() < deadline {
      usleep(10000) // 10ms
    }
    if proc.isRunning {
      _ = kill(proc.processIdentifier, SIGKILL)
    }
    proc.waitUntilExit()
  }
}
