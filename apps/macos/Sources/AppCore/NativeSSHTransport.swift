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
  public let initialTerminalSize: NativeSSHTerminalSize
  public let termEnvironment: String

  public init(
    host: String,
    port: Int = 22,
    username: String,
    knownHostsFileURL: URL,
    authentication: NativeSSHAuthentication,
    initialTerminalSize: NativeSSHTerminalSize = NativeSSHTerminalSize(),
    termEnvironment: String = "xterm-256color"
  ) {
    self.host = host
    self.port = port
    self.username = username
    self.knownHostsFileURL = knownHostsFileURL
    self.authentication = authentication
    self.initialTerminalSize = initialTerminalSize
    self.termEnvironment = termEnvironment
  }
}

/// A managed local TCP forward owned by one SSH session.
public struct NativeSSHLocalTunnelConfiguration: Sendable, Equatable {
  public let localPort: Int
  public let remoteHost: String
  public let remotePort: Int

  public init(localPort: Int, remoteHost: String, remotePort: Int) {
    self.localPort = localPort
    self.remoteHost = remoteHost
    self.remotePort = remotePort
  }
}

public enum NativeSSHTunnelState: Sendable, Equatable {
  case starting
  case running
  case failed(exitCode: Int32)
  case stopped
}

public struct NativeSSHTunnelSummary: Sendable, Equatable, Identifiable {
  public let id: UUID
  public let configuration: NativeSSHLocalTunnelConfiguration
  public let state: NativeSSHTunnelState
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
  case invalidTunnelHost
  case tunnelLimitReached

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
    case .invalidTunnelHost:
      return "Invalid remote tunnel target host."
    case .tunnelLimitReached:
      return "This SSH session already has the maximum number of local tunnels."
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
  private var masterFD: Int32 = -1
  private var readSource: DispatchSourceRead?
  private var tunnels: [UUID: NativeSSHTunnel] = [:]
  private var isClosed = false
  private var terminationStatus: Int32?

  public static let maximumLocalTunnels = 4

  public var onOutput: (@Sendable (Data) -> Void)?
  public var onStateChange: (@Sendable (NativeSSHSessionState) -> Void)?

  public var state: NativeSSHSessionState {
    lock.lock()
    defer { lock.unlock() }
    return _state
  }

  public var localTunnelSummaries: [NativeSSHTunnelSummary] {
    lock.lock()
    defer { lock.unlock() }
    return tunnels.values.map(\.summary).sorted { $0.id.uuidString < $1.id.uuidString }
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

  // MARK: - Lifecycle

  /// Launch the SSH session using local PTY and system `/usr/bin/ssh`.
  public func start() throws {
    try Self.validate(configuration: configuration)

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
    proc.arguments = Self.buildSSHArguments(for: configuration)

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
    self.masterFD = master
    // Keep launch and reader registration atomic with close().

    do {
      try proc.run()
    } catch {
      Darwin.close(master)
      Darwin.close(slave)
      self.process = nil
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

  /// Start a local forward using a separate strict OpenSSH process tied to this SSH session.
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
    let activeTunnelCount = tunnels.values.reduce(into: 0) { count, tunnel in
      if tunnel.state == .starting || tunnel.state == .running {
        count += 1
      }
    }
    guard activeTunnelCount < Self.maximumLocalTunnels else {
      lock.unlock()
      throw NativeSSHError.tunnelLimitReached
    }

    let tunnel = NativeSSHTunnel(
      sshConfiguration: configuration,
      tunnelConfiguration: tunnelConfiguration,
      onStateChange: onStateChange
    )
    tunnels[tunnel.id] = tunnel
    lock.unlock()

    do {
      try tunnel.start()
      return tunnel
    } catch {
      lock.lock()
      tunnels.removeValue(forKey: tunnel.id)
      lock.unlock()
      throw error
    }
  }

  /// Stop and forget one tunnel. Returns false when the tunnel is already absent.
  @discardableResult
  public func stopLocalTunnel(id: UUID) -> Bool {
    lock.lock()
    let tunnel = tunnels.removeValue(forKey: id)
    lock.unlock()

    guard let tunnel else { return false }
    tunnel.stop()
    return true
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

    let activeTunnels = Array(tunnels.values)
    tunnels.removeAll()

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

    let activeTunnels = Array(tunnels.values)
    tunnels.removeAll()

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
  }

  fileprivate static func terminateProcess(_ proc: Process) {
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
    var args = strictSSHArguments(for: config, allocateTerminal: true, clearAllForwardings: true)

    // Target host operand
    args.append("\(config.username)@\(config.host)")
    return args
  }

  public static func validate(localTunnel: NativeSSHLocalTunnelConfiguration) throws {
    guard (1...65535).contains(localTunnel.localPort) else {
      throw NativeSSHError.invalidPort(localTunnel.localPort)
    }
    guard (1...65535).contains(localTunnel.remotePort) else {
      throw NativeSSHError.invalidPort(localTunnel.remotePort)
    }
    guard isValidTunnelTargetHost(localTunnel.remoteHost) else {
      throw NativeSSHError.invalidTunnelHost
    }
  }

  public static func buildLocalTunnelSSHArguments(
    configuration config: NativeSSHConfiguration,
    localTunnel: NativeSSHLocalTunnelConfiguration
  ) -> [String] {
    var args = strictSSHArguments(for: config, allocateTerminal: false, clearAllForwardings: false)
    args.append(contentsOf: [
      "-N",
      "-o", "ExitOnForwardFailure=yes",
      "-L", localForwardArgument(localTunnel),
      "\(config.username)@\(config.host)",
    ])
    return args
  }

  private static func strictSSHArguments(
    for config: NativeSSHConfiguration,
    allocateTerminal: Bool,
    clearAllForwardings: Bool
  ) -> [String] {
    var args = [
      allocateTerminal ? "-tt" : "-T",
      "-F", "/dev/null",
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
      "-o", "ForwardAgent=no",
      "-o", "ForwardX11=no",
    ]

    if clearAllForwardings {
      args.append(contentsOf: ["-o", "ClearAllForwardings=yes"])
    }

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

    return args
  }

  private static func localForwardArgument(_ configuration: NativeSSHLocalTunnelConfiguration) -> String {
    let remoteHost = configuration.remoteHost.contains(":")
      ? "[\(configuration.remoteHost)]"
      : configuration.remoteHost
    return "127.0.0.1:\(configuration.localPort):\(remoteHost):\(configuration.remotePort)"
  }

  private static func isValidTunnelTargetHost(_ host: String) -> Bool {
    guard !host.isEmpty,
          host.utf8.count <= 253,
          host == host.trimmingCharacters(in: .whitespacesAndNewlines),
          !host.hasPrefix("-") else {
      return false
    }

    let forbidden = CharacterSet.whitespacesAndNewlines
      .union(.controlCharacters)
      .union(CharacterSet(charactersIn: "\0@\";'`$|&<>{}()[]"))
    guard host.rangeOfCharacter(from: forbidden) == nil else { return false }

    if host.contains(":") {
      var address = in6_addr()
      return host.withCString { inet_pton(AF_INET6, $0, &address) == 1 }
    }

    let labels = host.split(separator: ".", omittingEmptySubsequences: false)
    guard !labels.isEmpty, labels.count <= 127 else { return false }
    return labels.allSatisfy { label in
      guard !label.isEmpty, label.count <= 63,
            label.first?.isASCIIAlphanumeric == true,
            label.last?.isASCIIAlphanumeric == true else {
        return false
      }
      return label.allSatisfy { $0.isASCIIAlphanumeric || $0 == "-" }
    }
  }
}

/// Owns the OpenSSH process and loopback listener for one local tunnel.
public final class NativeSSHTunnel: @unchecked Sendable {
  public let id = UUID()
  public let configuration: NativeSSHLocalTunnelConfiguration

  private let sshConfiguration: NativeSSHConfiguration
  private let lock = NSLock()
  private var _state: NativeSSHTunnelState = .starting
  private var process: Process?
  private var isStopping = false
  private let stateCallback: (@Sendable (NativeSSHTunnelState) -> Void)?

  public var state: NativeSSHTunnelState {
    lock.lock()
    defer { lock.unlock() }
    return _state
  }

  public var summary: NativeSSHTunnelSummary {
    lock.lock()
    defer { lock.unlock() }
    return NativeSSHTunnelSummary(id: id, configuration: configuration, state: _state)
  }

  fileprivate init(
    sshConfiguration: NativeSSHConfiguration,
    tunnelConfiguration: NativeSSHLocalTunnelConfiguration,
    onStateChange: (@Sendable (NativeSSHTunnelState) -> Void)?
  ) {
    self.sshConfiguration = sshConfiguration
    self.configuration = tunnelConfiguration
    self.stateCallback = onStateChange
  }

  deinit {
    stop()
  }

  fileprivate func start() throws {
    let tunnelProcess = Process()
    tunnelProcess.executableURL = URL(fileURLWithPath: "/usr/bin/ssh")
    tunnelProcess.arguments = NativeSSHSession.buildLocalTunnelSSHArguments(
      configuration: sshConfiguration,
      localTunnel: configuration
    )
    tunnelProcess.environment = [
      "PATH": "/usr/bin:/bin",
      "LC_ALL": "C",
      "HOME": NSHomeDirectory(),
    ]
    switch sshConfiguration.authentication {
    case .agent(let socketURL):
      tunnelProcess.environment?["SSH_AUTH_SOCK"] = socketURL.path
    case .identityFile:
      tunnelProcess.environment?["SSH_AUTH_SOCK"] = ""
    }
    tunnelProcess.standardInput = FileHandle.nullDevice
    tunnelProcess.standardOutput = FileHandle.nullDevice
    tunnelProcess.standardError = FileHandle.nullDevice
    tunnelProcess.terminationHandler = { [weak self] process in
      self?.handleTermination(status: process.terminationStatus)
    }

    lock.lock()
    guard _state == .starting, !isStopping else {
      lock.unlock()
      throw NativeSSHError.sessionNotRunning
    }
    process = tunnelProcess
    do {
      try tunnelProcess.run()
    } catch {
      process = nil
      _state = .failed(exitCode: -1)
      lock.unlock()
      throw NativeSSHError.connectionFailed(details: error.localizedDescription)
    }
    _state = .running
    lock.unlock()
    stateCallback?(.running)
  }

  public func stop() {
    lock.lock()
    guard _state != .stopped, !isStopping else {
      lock.unlock()
      return
    }
    isStopping = true
    let tunnelProcess = process
    process = nil
    lock.unlock()

    if let tunnelProcess {
      NativeSSHSession.terminateProcess(tunnelProcess)
    }

    lock.lock()
    _state = .stopped
    isStopping = false
    lock.unlock()
    stateCallback?(.stopped)
  }

  private func handleTermination(status: Int32) {
    lock.lock()
    guard !isStopping, _state != .stopped else {
      lock.unlock()
      return
    }
    process = nil
    let finalState: NativeSSHTunnelState = status == 0 ? .stopped : .failed(exitCode: status)
    _state = finalState
    lock.unlock()
    stateCallback?(finalState)
  }
}

private extension Character {
  var isASCIIAlphanumeric: Bool {
    isASCII && (isLetter || isNumber)
  }
}
