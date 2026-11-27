import Darwin
import Foundation

public struct NativeSSHLocalTunnelConfiguration: Sendable, Equatable {
  public enum Kind: Sendable, Equatable {
    case local
    case dynamic
  }

  public let kind: Kind
  public let localPort: Int
  /// Only used for local forwards; empty for dynamic SOCKS proxies.
  public let remoteHost: String
  /// Only used for local forwards; zero for dynamic SOCKS proxies.
  public let remotePort: Int

  public init(localPort: Int, remoteHost: String, remotePort: Int) {
    self.kind = .local
    self.localPort = localPort
    self.remoteHost = remoteHost
    self.remotePort = remotePort
  }

  /// SOCKS proxy on 127.0.0.1 only (1024–65535). Destinations resolve and connect
  /// from the SSH server. Start validates the port; no bind address is accepted.
  public static func dynamic(localPort: Int) -> Self {
    Self(dynamicPort: localPort)
  }

  private init(dynamicPort: Int) {
    self.kind = .dynamic
    self.localPort = dynamicPort
    self.remoteHost = ""
    self.remotePort = 0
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
  public let failureDetails: String?
}

// The owning session serializes access with its lifecycle lock.
struct SSHTunnelController {
  private var tunnels: [UUID: NativeSSHTunnel] = [:]

  var summaries: [NativeSSHTunnelSummary] {
    tunnels.values.map(\.summary).sorted { $0.id.uuidString < $1.id.uuidString }
  }

  mutating func register(
    configuration: NativeSSHConfiguration,
    proxyJumpConfigurationFile: NativeSSHProxyJumpConfigurationFile?,
    tunnelConfiguration: NativeSSHLocalTunnelConfiguration,
    onStateChange: (@Sendable (NativeSSHTunnelState) -> Void)?
  ) throws -> NativeSSHTunnel {
    let activeTunnelCount = tunnels.values.reduce(into: 0) { count, tunnel in
      if tunnel.state == .starting || tunnel.state == .running {
        count += 1
      }
    }
    guard activeTunnelCount < NativeSSHSession.maximumLocalTunnels else {
      throw NativeSSHError.tunnelLimitReached
    }

    let tunnel = NativeSSHTunnel(
      sshConfiguration: configuration,
      proxyJumpConfigurationFile: proxyJumpConfigurationFile,
      tunnelConfiguration: tunnelConfiguration,
      onStateChange: onStateChange
    )
    tunnels[tunnel.id] = tunnel
    return tunnel
  }

  @discardableResult
  mutating func remove(id: UUID) -> NativeSSHTunnel? {
    tunnels.removeValue(forKey: id)
  }

  mutating func drain() -> [NativeSSHTunnel] {
    let activeTunnels = Array(tunnels.values)
    tunnels.removeAll()
    return activeTunnels
  }
}

/// Owns the OpenSSH process and loopback listener for one local tunnel.
public final class NativeSSHTunnel: @unchecked Sendable {
  public let id = UUID()
  public let configuration: NativeSSHLocalTunnelConfiguration

  private let sshConfiguration: NativeSSHConfiguration
  private let proxyJumpConfigurationFile: NativeSSHProxyJumpConfigurationFile?
  private let lock = NSLock()
  private var _state: NativeSSHTunnelState = .starting
  private var process: Process?
  private var isStopping = false
  private var askpassHelper: KeychainAskpassHelper?
  private var failureDetails: String?
  private let stateCallback: (@Sendable (NativeSSHTunnelState) -> Void)?

  public var state: NativeSSHTunnelState {
    lock.lock()
    defer { lock.unlock() }
    return _state
  }

  public var summary: NativeSSHTunnelSummary {
    lock.lock()
    defer { lock.unlock() }
    return NativeSSHTunnelSummary(id: id, configuration: configuration, state: _state, failureDetails: failureDetails)
  }

  init(
    sshConfiguration: NativeSSHConfiguration,
    proxyJumpConfigurationFile: NativeSSHProxyJumpConfigurationFile?,
    tunnelConfiguration: NativeSSHLocalTunnelConfiguration,
    onStateChange: (@Sendable (NativeSSHTunnelState) -> Void)?
  ) {
    self.sshConfiguration = sshConfiguration
    self.proxyJumpConfigurationFile = proxyJumpConfigurationFile
    self.configuration = tunnelConfiguration
    self.stateCallback = onStateChange
  }

  deinit {
    stop()
  }

  func start(executableURL: URL = URL(fileURLWithPath: "/usr/bin/ssh"), readinessTimeout: TimeInterval = 10) throws {
    try NativeSSHSession.validate(localTunnel: configuration)
    let reservation = try loopbackSocket()
    guard withLoopbackAddress({ Darwin.bind(reservation, $0, $1) }) == 0 else {
      Darwin.close(reservation)
      throw NativeSSHError.connectionFailed(details: AppCoreLocalization.format("Local port in use: %1$@", String(configuration.localPort)))
    }
    Darwin.close(reservation)
    let tunnelProcess = Process()
    tunnelProcess.executableURL = executableURL
    tunnelProcess.arguments = NativeSSHSession.buildLocalTunnelSSHArguments(
      configuration: sshConfiguration,
      localTunnel: configuration,
      proxyJumpConfigURL: proxyJumpConfigurationFile?.fileURL,
      jumpAlias: proxyJumpConfigurationFile?.jumpAlias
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
    case .keychainAskpass:
      // Tunnels reuse the owner session's strict configuration; the askpass
      // helper is inherited because forwarding uses no terminal prompts and
      // any credential error fails the tunnel child immediately.
      let helper = try KeychainAskpassHelper.install(for: sshConfiguration)
      askpassHelper = helper
      for (key, value) in helper.childEnvironment(for: sshConfiguration.authentication) {
        tunnelProcess.environment?[key] = value
      }
      tunnelProcess.environment?["SSH_ASKPASS_REQUIRE"] = "force"
    }
    tunnelProcess.standardInput = FileHandle.nullDevice
    tunnelProcess.standardOutput = FileHandle.nullDevice
    let stderr = Pipe()
    tunnelProcess.standardError = stderr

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
    lock.unlock()
    stateCallback?(.starting)
    let drained = DispatchGroup()
    drained.enter()
    DispatchQueue.global(qos: .utility).async { [weak self] in
      defer { drained.leave() }
      var captured = Data()
      while let data = try? stderr.fileHandleForReading.read(upToCount: 4096), !data.isEmpty {
        captured.append(data.prefix(max(0, 8192 - captured.count)))
      }
      guard let self else { return }
      self.lock.lock()
      self.failureDetails = RedactedLogger.redact(String(decoding: captured, as: UTF8.self))
      self.lock.unlock()
    }
    DispatchQueue.global(qos: .utility).async { [weak self] in
      let deadline = Date().addingTimeInterval(readinessTimeout)
      while tunnelProcess.isRunning {
        guard let self else { return }
        self.lock.lock()
        let starting = self._state == .starting && !self.isStopping
        self.lock.unlock()
        if starting {
          if self.isListening() {
            self.lock.lock()
            let ready = self._state == .starting && !self.isStopping && tunnelProcess.isRunning
            if ready { self._state = .running }
            self.lock.unlock()
            if ready {
              self.stateCallback?(.running)
              tunnelProcess.waitUntilExit()
              break
            }
          } else if Date() >= deadline {
            NativeSSHSession.terminateProcess(tunnelProcess)
            drained.wait()
            self.handleTermination(status: -1, fallback: AppCoreLocalization.string("Timed out waiting for local tunnel."))
            return
          }
        }
        Thread.sleep(forTimeInterval: 0.05)
      }
      drained.wait()
      self?.handleTermination(status: tunnelProcess.terminationStatus)
    }
  }

  private func loopbackSocket() throws -> Int32 {
    let fd = Darwin.socket(AF_INET, SOCK_STREAM, 0)
    guard fd >= 0 else { throw NativeSSHError.systemCallFailed("socket", errno) }
    return fd
  }

  private func withLoopbackAddress(_ operation: (UnsafePointer<sockaddr>, socklen_t) -> Int32) -> Int32 {
    var address = sockaddr_in()
    address.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
    address.sin_family = sa_family_t(AF_INET)
    address.sin_port = UInt16(configuration.localPort).bigEndian
    address.sin_addr.s_addr = inet_addr("127.0.0.1")
    return withUnsafePointer(to: &address) {
      $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { operation($0, socklen_t(MemoryLayout<sockaddr_in>.size)) }
    }
  }

  private func isListening() -> Bool {
    guard let fd = try? loopbackSocket() else { return false }
    defer { Darwin.close(fd) }
    guard fcntl(fd, F_SETFL, O_NONBLOCK) == 0 else { return false }
    if withLoopbackAddress({ Darwin.connect(fd, $0, $1) }) == 0 { return true }
    guard errno == EINPROGRESS else { return false }
    var descriptor = pollfd(fd: fd, events: Int16(POLLOUT), revents: 0)
    guard poll(&descriptor, 1, 50) > 0 else { return false }
    var error: Int32 = 0
    var length = socklen_t(MemoryLayout<Int32>.size)
    return getsockopt(fd, SOL_SOCKET, SO_ERROR, &error, &length) == 0 && error == 0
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
    let helperCleanup = askpassHelper
    askpassHelper = nil
    lock.unlock()

    if let tunnelProcess {
      NativeSSHSession.terminateProcess(tunnelProcess)
    }
    if let helperCleanup { helperCleanup.cleanup() }

    lock.lock()
    _state = .stopped
    isStopping = false
    lock.unlock()
    stateCallback?(.stopped)
  }

  private func handleTermination(status: Int32, fallback: String? = nil) {
    lock.lock()
    guard !isStopping, _state != .stopped else {
      lock.unlock()
      return
    }
    process = nil
    let helperCleanup = askpassHelper
    askpassHelper = nil
    if let fallback { failureDetails = fallback + " " + (failureDetails ?? "") }
    let finalState: NativeSSHTunnelState = status == 0 && _state == .running ? .stopped : .failed(exitCode: status)
    _state = finalState
    lock.unlock()
    if let helperCleanup { helperCleanup.cleanup() }
    stateCallback?(finalState)
  }
}
