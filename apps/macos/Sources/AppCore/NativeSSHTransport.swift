import Darwin
import Foundation

/// Represents the authentication method used by NativeSSHTransport.
public enum NativeSSHAuthentication: Sendable, Equatable {
  /// Use an active ssh-agent specified by the socket URL.
  case agent(socketURL: URL)
  /// Use an identity file (private key).
  case identityFile(URL)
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
public enum NativeSSHError: Error, Equatable, LocalizedError {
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

  public var errorDescription: String? {
    switch self {
    case .invalidHost(let host):
      return "Invalid host '\(host)'. Host must be a valid DNS hostname or IPv4/IPv6 address and cannot start with '-'."
    case .invalidPort(let port):
      return "Invalid port '\(port)'. Port must be between 1 and 65535."
    case .invalidUsername(let user):
      return "Invalid username '\(user)'. Username cannot be empty, start with '-', or contain control characters."
    case .missingKnownHostsFile(let path):
      return "Known hosts file does not exist or is not readable: \(path)"
    case .missingIdentityFile(let path):
      return "Identity file does not exist or is not readable: \(path)"
    case .missingAgentSocket(let path):
      return "SSH agent socket does not exist: \(path)"
    case .hostVerificationFailed(let details):
      return "Strict host key verification failed: \(details)"
    case .authenticationFailed(let details):
      return "SSH authentication failed: \(details)"
    case .connectionFailed(let details):
      return "SSH connection failed: \(details)"
    case .systemCallFailed(let name, let errno):
      return "System call '\(name)' failed with errno \(errno)."
    case .sessionAlreadyRunning:
      return "Session is already active."
    case .sessionNotRunning:
      return "Session is not running."
    case .ptyClosed:
      return "PTY descriptor closed."
    case .operationTimedOut:
      return "Operation timed out."
    }
  }
}

/// Native OpenSSH transport session managing process lifecycle, PTY I/O, and strict host isolation.
public final class NativeSSHSession: @unchecked Sendable {
  public let id: UUID
  public let configuration: NativeSSHConfiguration

  private let lock = NSRecursiveLock()
  private var _state: NativeSSHSessionState = .idle
  private var process: Process?
  private var proxyJumpConfigurationFile: NativeSSHProxyJumpConfigurationFile?
  private var masterFD: Int32 = -1
  private var readSource: DispatchSourceRead?
  private var isClosed = false
  private var terminationStatus: Int32?

  public var onOutput: (@Sendable (Data) -> Void)?
  public var onStateChange: (@Sendable (NativeSSHSessionState) -> Void)?

  public var state: NativeSSHSessionState {
    lock.lock()
    defer { lock.unlock() }
    return _state
  }

  public init(id: UUID = UUID(), configuration: NativeSSHConfiguration) {
    self.id = id
    self.configuration = configuration
  }

  deinit {
    close()
  }

  // MARK: - Validation

  public static func validate(configuration: NativeSSHConfiguration) throws {
    // Validate host: disallow untrimmed whitespace, empty, leading '-', control chars (incl NUL), '@', or shell metacharacters
    let rawHost = configuration.host
    guard !rawHost.isEmpty,
          rawHost == rawHost.trimmingCharacters(in: .whitespacesAndNewlines),
          !rawHost.hasPrefix("-") else {
      throw NativeSSHError.invalidHost(rawHost)
    }
    let disallowedHostCharacters = CharacterSet.whitespacesAndNewlines
      .union(.controlCharacters)
      .union(CharacterSet(charactersIn: "\0@\";'`$|&<>{}()[]"))
    guard rawHost.rangeOfCharacter(from: disallowedHostCharacters) == nil else {
      throw NativeSSHError.invalidHost(rawHost)
    }

    // Validate port
    guard configuration.port >= 1 && configuration.port <= 65535 else {
      throw NativeSSHError.invalidPort(configuration.port)
    }

    // Validate username: disallow untrimmed whitespace, empty, leading '-', control chars (incl NUL), '@', or dangerous metacharacters
    let rawUser = configuration.username
    guard !rawUser.isEmpty,
          rawUser == rawUser.trimmingCharacters(in: .whitespacesAndNewlines),
          !rawUser.hasPrefix("-") else {
      throw NativeSSHError.invalidUsername(rawUser)
    }
    let disallowedUserCharacters = CharacterSet.whitespacesAndNewlines
      .union(.controlCharacters)
      .union(CharacterSet(charactersIn: "\0@\";'`$|&<>{}()[]:"))
    guard rawUser.rangeOfCharacter(from: disallowedUserCharacters) == nil else {
      throw NativeSSHError.invalidUsername(rawUser)
    }

    if let proxyJump = configuration.proxyJump {
      try validateProxyJump(proxyJump)
    }

    // Validate known_hosts file
    let knownHostsPath = configuration.knownHostsFileURL.path
    var isDir: ObjCBool = false
    guard FileManager.default.fileExists(atPath: knownHostsPath, isDirectory: &isDir), !isDir.boolValue else {
      throw NativeSSHError.missingKnownHostsFile(knownHostsPath)
    }

    // Validate authentication prerequisites
    switch configuration.authentication {
    case .agent(let socketURL):
      let socketPath = socketURL.path
      guard FileManager.default.fileExists(atPath: socketPath) else {
        throw NativeSSHError.missingAgentSocket(socketPath)
      }
    case .identityFile(let fileURL):
      let filePath = fileURL.path
      var isFileDir: ObjCBool = false
      guard FileManager.default.fileExists(atPath: filePath, isDirectory: &isFileDir), !isFileDir.boolValue else {
        throw NativeSSHError.missingIdentityFile(filePath)
      }
    }
  }

  static func validateProxyJump(_ endpoint: NativeSSHProxyJumpEndpoint) throws {
    do {
      try NativeSSHHostTrustService.validateEndpoint(host: endpoint.host, port: endpoint.port)
    } catch SSHHostTrustError.invalidPort(let port) {
      throw NativeSSHError.invalidPort(port)
    } catch {
      throw NativeSSHError.invalidHost(endpoint.host)
    }
    let rawUser = endpoint.username
    guard !rawUser.isEmpty,
          rawUser == rawUser.trimmingCharacters(in: .whitespacesAndNewlines),
          !rawUser.hasPrefix("-") else {
      throw NativeSSHError.invalidUsername(rawUser)
    }
    let disallowedUserCharacters = CharacterSet.whitespacesAndNewlines
      .union(.controlCharacters)
      .union(CharacterSet(charactersIn: "\0@\";'`$|&<>{}()[]:"))
    guard rawUser.rangeOfCharacter(from: disallowedUserCharacters) == nil else {
      throw NativeSSHError.invalidUsername(rawUser)
    }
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
    proc.arguments = Self.buildSSHArguments(
      for: configuration,
      proxyJumpConfigURL: proxyConfigFile?.fileURL,
      jumpAlias: proxyConfigFile?.jumpAlias
    )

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
    self.masterFD = master
    // Keep launch and reader registration atomic with close().

    do {
      try proc.run()
    } catch {
      Darwin.close(master)
      Darwin.close(slave)
      self.process = nil
      self.proxyJumpConfigurationFile = nil
      self.masterFD = -1
      self._state = .idle
      lock.unlock()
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
      stateCallback?(.running)
    }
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

  /// Write interactive bytes into the PTY master descriptor with bounded retry and deadline.
  public func write(data: Data, timeout: TimeInterval = 5.0) throws {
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

    let deadline = Date().addingTimeInterval(timeout)

    try data.withUnsafeBytes { rawBuffer in
      guard let base = rawBuffer.baseAddress else { return }
      var offset = 0
      while offset < rawBuffer.count {
        self.lock.lock()
        let isStillRunning = (self._state == .running || self._state == .connecting) && !self.isClosed
        self.lock.unlock()
        guard isStillRunning else {
          throw NativeSSHError.sessionNotRunning
        }

        let count = Darwin.write(writeFD, base.advanced(by: offset), rawBuffer.count - offset)
        if count > 0 {
          offset += count
        } else if errno == EINTR {
          continue
        } else if errno == EAGAIN || errno == EWOULDBLOCK {
          guard Date() < deadline else {
            throw NativeSSHError.operationTimedOut
          }
          usleep(1000) // 1ms
        } else {
          throw NativeSSHError.systemCallFailed("write", errno)
        }
      }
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

    var size = winsize(ws_row: rows, ws_col: columns, ws_xpixel: 0, ws_ypixel: 0)
    guard ioctl(resizeFD, TIOCSWINSZ, &size) == 0 else {
      throw NativeSSHError.systemCallFailed("ioctl(TIOCSWINSZ)", errno)
    }
    guard kill(pid, SIGWINCH) == 0 else {
      throw NativeSSHError.systemCallFailed("kill(SIGWINCH)", errno)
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
    let proc = process
    process = nil
    let proxyConfigFile = proxyJumpConfigurationFile
    proxyJumpConfigurationFile = nil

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

    if let proc = proc {
      Self.terminateProcess(proc)
    }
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
    guard !isClosed else {
      lock.unlock()
      return
    }
    _state = .disconnected(exitCode: status)
    let callback = self.onStateChange
    let proxyConfigFile = proxyJumpConfigurationFile
    proxyJumpConfigurationFile = nil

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

    callback?(.disconnected(exitCode: status))
    withExtendedLifetime(proxyConfigFile) {}
  }

  private static func terminateProcess(_ proc: Process) {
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

  // MARK: - Command Line Argument Construction (Strict Security)

  /// Builds command line options enforcing strict security:
  /// - StrictHostKeyChecking=yes
  /// - GlobalKnownHostsFile=/dev/null
  /// - UserKnownHostsFile=<explicit known_hosts>
  /// - UpdateHostKeys=no
  /// - CheckHostIP=no
  /// - BatchMode=yes
  /// - No password / keyboard-interactive fallback
  /// - Explicit host / port
  public static func buildSSHArguments(for config: NativeSSHConfiguration) -> [String] {
    buildSSHArguments(for: config, proxyJumpConfigURL: nil, jumpAlias: nil)
  }

  static func buildSSHArguments(
    for config: NativeSSHConfiguration,
    proxyJumpConfigURL: URL?,
    jumpAlias: String?
  ) -> [String] {
    var args = ["-tt"]
    if let proxyJumpConfigURL, let jumpAlias {
      args.append(contentsOf: ["-F", proxyJumpConfigURL.path, "-J", jumpAlias])
    } else {
      args.append(contentsOf: ["-F", "/dev/null"])
    }

    args.append(contentsOf: [
      "-p", String(config.port),
      "-o", "BatchMode=yes",
      "-o", "StrictHostKeyChecking=yes",
      "-o", "UserKnownHostsFile=\(config.knownHostsFileURL.path)",
      "-o", "GlobalKnownHostsFile=/dev/null",
      "-o", "UpdateHostKeys=no",
      "-o", "CheckHostIP=no",
      "-o", "PasswordAuthentication=no",
      "-o", "KbdInteractiveAuthentication=no",
      "-o", "PreferredAuthentications=publickey",
      "-o", "ConnectTimeout=10",
      "-o", "EscapeChar=none",
      "-o", "ClearAllForwardings=yes",
      "-o", "ForwardAgent=no",
      "-o", "ForwardX11=no",
    ])

    switch config.authentication {
    case .agent(let socketURL):
      args.append(contentsOf: [
        "-o", "IdentityFile=none",
        "-o", "IdentitiesOnly=no",
        "-o", "IdentityAgent=\(socketURL.path)",
      ])
    case .identityFile(let fileURL):
      args.append(contentsOf: [
        "-i", fileURL.path,
        "-o", "IdentitiesOnly=yes",
        "-o", "IdentityAgent=none",
      ])
    }

    // Target host operand
    args.append("\(config.username)@\(config.host)")
    return args
  }
}
