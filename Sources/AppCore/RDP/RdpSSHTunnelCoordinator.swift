import Darwin
import Foundation

public struct RdpSSHTunnelBastion: Sendable, Equatable {
  public let hostID: String
  public let host: String
  public let port: Int
  public let username: String
  public let identityFilePath: String?

  public init(hostID: String, host: String, port: Int, username: String, identityFilePath: String? = nil) {
    self.hostID = hostID
    self.host = host
    self.port = port
    self.username = username
    self.identityFilePath = identityFilePath
  }
}

public enum RdpSSHTunnelError: Error, Equatable, Sendable {
  case invalidEndpoint
  case selfReferentialBastion
  case bastionHostKeyUntrusted
  case bastionHostKeyMismatch
  case portAllocationFailed
  case tunnelStartFailed(String)
  case cancelled
}

public protocol RdpSSHTunnelHandle: Sendable {
  var localHost: String { get }
  var localPort: Int { get }
  func stop()
}

public protocol RdpSSHTunnelCoordinating: Sendable {
  func startTunnel(
    bastion: RdpSSHTunnelBastion, targetHost: String, targetPort: Int, targetHostID: String?, knownHostsURL: URL
  ) async throws -> any RdpSSHTunnelHandle
}

public final class RdpSSHTunnelCoordinator: RdpSSHTunnelCoordinating, Sendable {
  private let allocatePort: @Sendable () throws -> Int

  public init() {
    allocatePort = Self.ephemeralPort
  }

  public init(portAllocator: @escaping @Sendable () throws -> Int) {
    allocatePort = portAllocator
  }

  public func startTunnel(
    bastion: RdpSSHTunnelBastion, targetHost: String, targetPort: Int, targetHostID: String?, knownHostsURL: URL
  ) async throws -> any RdpSSHTunnelHandle {
    let worker = Task.detached {
      try await self.openTunnel(
        bastion: bastion, targetHost: targetHost, targetPort: targetPort,
        targetHostID: targetHostID, knownHostsURL: knownHostsURL
      )
    }
    let handle = try await withTaskCancellationHandler {
      try await worker.value
    } onCancel: {
      worker.cancel()
    }
    if Task.isCancelled {
      await Task.detached { handle.stop() }.value
      throw RdpSSHTunnelError.cancelled
    }
    return handle
  }

  private func openTunnel(
    bastion: RdpSSHTunnelBastion, targetHost: String, targetPort: Int, targetHostID: String?, knownHostsURL: URL
  ) async throws -> Tunnel {
    guard !Task.isCancelled else { throw RdpSSHTunnelError.cancelled }
    guard targetHostID != bastion.hostID else { throw RdpSSHTunnelError.selfReferentialBastion }
    let invalidDestinationCharacters = CharacterSet.whitespacesAndNewlines.union(.controlCharacters)
      .union(CharacterSet(charactersIn: "@"))
    guard (try? NativeSSHHostTrustService.validateEndpoint(host: bastion.host, port: bastion.port)) != nil,
          (try? NativeSSHHostTrustService.validateEndpoint(host: targetHost, port: targetPort)) != nil,
          !bastion.username.isEmpty, !bastion.username.hasPrefix("-"),
          bastion.username.rangeOfCharacter(from: invalidDestinationCharacters) == nil,
          bastion.host.rangeOfCharacter(from: invalidDestinationCharacters) == nil,
          knownHostsURL.isFileURL,
          bastion.identityFilePath?.contains("\0") != true else {
      throw RdpSSHTunnelError.invalidEndpoint
    }

    let trust = NativeSSHHostTrustService(knownHostsFileURL: knownHostsURL)
    guard trust.knownHostsFileURL.path.rangeOfCharacter(from: .controlCharacters) == nil,
          !trust.knownHostsFileURL.path.contains("${") else {
      throw RdpSSHTunnelError.invalidEndpoint
    }
    do {
      guard try !trust.queryRecordedKeys(host: bastion.host, port: bastion.port, isCancelled: { Task.isCancelled }).isEmpty else {
        throw RdpSSHTunnelError.bastionHostKeyUntrusted
      }
      switch try trust.evaluateEndpoint(host: bastion.host, port: bastion.port, isCancelled: { Task.isCancelled }) {
      case .trusted: break
      case .unknown: throw RdpSSHTunnelError.bastionHostKeyUntrusted
      case .mismatch: throw RdpSSHTunnelError.bastionHostKeyMismatch
      }
    } catch {
      if Task.isCancelled { throw RdpSSHTunnelError.cancelled }
      if let error = error as? RdpSSHTunnelError { throw error }
      throw RdpSSHTunnelError.tunnelStartFailed("Could not verify the SSH bastion host key.")
    }

    for _ in 0..<3 {
      guard !Task.isCancelled else { throw RdpSSHTunnelError.cancelled }
      guard let port = try? allocatePort(), (1...65535).contains(port) else {
        throw RdpSSHTunnelError.portAllocationFailed
      }
      guard !Task.isCancelled else { throw RdpSSHTunnelError.cancelled }
      let directory = URL(fileURLWithPath: "/tmp/mrw-\(UUID().uuidString)", isDirectory: true)
      do {
        try FileManager.default.createDirectory(
          at: directory, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700]
        )
      } catch {
        throw RdpSSHTunnelError.tunnelStartFailed("Could not create the SSH control socket directory.")
      }
      let controlPath = directory.appendingPathComponent("ssh").path
      let process = Process()
      process.executableURL = URL(fileURLWithPath: "/usr/bin/ssh")
      process.arguments = ["-M", "-S", controlPath] + Self.buildSSHArguments(
        bastion: bastion, targetHost: targetHost, targetPort: targetPort, localPort: port,
        knownHostsURL: trust.knownHostsFileURL
      )
      process.standardInput = FileHandle.nullDevice
      process.standardOutput = FileHandle.nullDevice
      process.standardError = FileHandle.nullDevice
      let handle = Tunnel(process: process, directory: directory, localPort: port)
      do {
        try process.run()
      } catch {
        throw RdpSSHTunnelError.tunnelStartFailed("Could not launch SSH.")
      }

      let deadline = ContinuousClock.now + .seconds(10)
      while ContinuousClock.now < deadline, process.isRunning, !Task.isCancelled {
        // OpenSSH creates its control socket after setting up the forwarding listener.
        if FileManager.default.fileExists(atPath: controlPath), process.isRunning {
          return handle
        }
        try? await Task.sleep(for: .milliseconds(25))
      }
      let exited = !process.isRunning
      handle.stop()
      guard !Task.isCancelled else { throw RdpSSHTunnelError.cancelled }
      guard exited else { throw RdpSSHTunnelError.tunnelStartFailed("SSH forwarding timed out.") }
      // A listener occupying the port after SSH exits identifies a bind collision.
      guard !Self.canBind(port) else {
        throw RdpSSHTunnelError.tunnelStartFailed("SSH exited before forwarding was ready.")
      }
    }
    throw RdpSSHTunnelError.portAllocationFailed
  }

  static func buildSSHArguments(
    bastion: RdpSSHTunnelBastion, targetHost: String, targetPort: Int, localPort: Int, knownHostsURL: URL
  ) -> [String] {
    let forwardHost = targetHost.contains(":") && !targetHost.hasPrefix("[") ? "[\(targetHost)]" : targetHost
    let knownHostsPath = knownHostsURL.path.replacingOccurrences(of: "\\", with: "\\\\")
      .replacingOccurrences(of: "\"", with: "\\\"")
      .replacingOccurrences(of: "%", with: "%%")
    var args = [
      "-F", "/dev/null", "-N", "-T", "-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=yes",
      "-o", "UserKnownHostsFile=\"\(knownHostsPath)\"", "-o", "GlobalKnownHostsFile=/dev/null",
      "-o", "UpdateHostKeys=no", "-o", "ExitOnForwardFailure=yes", "-o", "ForwardAgent=no", "-o", "ForwardX11=no",
      "-o", "ServerAliveInterval=15", "-o", "ServerAliveCountMax=3",
      "-L", "127.0.0.1:\(localPort):\(forwardHost):\(targetPort)", "-p", String(bastion.port),
    ]
    if let path = bastion.identityFilePath {
      args += ["-i", path, "-o", "IdentitiesOnly=yes"]
    }
    let host = bastion.host.hasPrefix("[") ? String(bastion.host.dropFirst().dropLast()) : bastion.host
    args += ["--", "\(bastion.username)@\(host)"]
    return args
  }

  private static func canBind(_ port: Int) -> Bool {
    (try? boundPort(port)) != nil
  }

  static func ephemeralPort() throws -> Int {
    try boundPort(0)
  }

  private static func boundPort(_ port: Int) throws -> Int {
    let fd = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP)
    guard fd >= 0 else { throw RdpSSHTunnelError.portAllocationFailed }
    defer { close(fd) }
    var address = sockaddr_in()
    address.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
    address.sin_family = sa_family_t(AF_INET)
    address.sin_addr.s_addr = inet_addr("127.0.0.1")
    address.sin_port = in_port_t(port).bigEndian
    var length = socklen_t(MemoryLayout<sockaddr_in>.size)
    let status = withUnsafeMutablePointer(to: &address) {
      $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
        guard bind(fd, $0, length) == 0 else { return Int32(-1) }
        return getsockname(fd, $0, &length)
      }
    }
    guard status == 0 else { throw RdpSSHTunnelError.portAllocationFailed }
    return Int(in_port_t(bigEndian: address.sin_port))
  }

  private final class Tunnel: RdpSSHTunnelHandle, @unchecked Sendable {
    let localHost = "127.0.0.1"
    let localPort: Int
    private let process: Process
    private let directory: URL
    private let lock = NSLock()
    private var stopped = false

    init(process: Process, directory: URL, localPort: Int) {
      self.process = process
      self.directory = directory
      self.localPort = localPort
    }

    func stop() {
      lock.withLock {
        guard !stopped else { return }
        stopped = true
        if process.isRunning {
          process.terminate()
          let deadline = ContinuousClock.now + .milliseconds(250)
          while process.isRunning, ContinuousClock.now < deadline {
            Thread.sleep(forTimeInterval: 0.01)
          }
          if process.isRunning { kill(process.processIdentifier, SIGKILL) }
          process.waitUntilExit()
        }
        try? FileManager.default.removeItem(at: directory)
      }
    }

    deinit { stop() }
  }
}
