import Darwin
import Foundation

extension NativeSSHSession {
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
    case .keychainAskpass(let service, let account, let identityFile):
      guard KeychainAskpassHelper.isValidReference(service: service, account: account) else {
        throw NativeSSHError.invalidAskpassReference
      }
      if let identityFile {
        let filePath = identityFile.path
        var isFileDir: ObjCBool = false
        guard FileManager.default.fileExists(atPath: filePath, isDirectory: &isFileDir), !isFileDir.boolValue else {
          throw NativeSSHError.missingIdentityFile(filePath)
        }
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
  public static func buildSSHArguments(for config: NativeSSHConfiguration, diagnosticLogPath: String? = nil) -> [String] {
    precondition(config.proxyJump == nil, "ProxyJump sessions require their private generated SSH config.")
    return buildSSHArguments(for: config, proxyJumpConfigURL: nil, jumpAlias: nil, diagnosticLogPath: diagnosticLogPath)
  }

  static func buildSSHArguments(
    for config: NativeSSHConfiguration,
    proxyJumpConfigURL: URL?,
    jumpAlias: String?,
    diagnosticLogPath: String? = nil
  ) -> [String] {
    var args = strictSSHArguments(
      for: config,
      allocateTerminal: true,
      clearAllForwardings: true,
      proxyJumpConfigURL: proxyJumpConfigURL,
      jumpAlias: jumpAlias
    )
    if let diagnosticLogPath {
      args.append(contentsOf: ["-o", "LogLevel=VERBOSE", "-E", diagnosticLogPath])
    }
    args.append("\(config.username)@\(config.host)")
    return args
  }

  public static func validate(localTunnel: NativeSSHLocalTunnelConfiguration) throws {
    if localTunnel.kind == .dynamic {
      guard (1024...65535).contains(localTunnel.localPort) else {
        throw NativeSSHError.invalidDynamicTunnelPort(localTunnel.localPort)
      }
      return
    }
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
    precondition(config.proxyJump == nil, "ProxyJump tunnels require their session's private generated SSH config.")
    return buildLocalTunnelSSHArguments(
      configuration: config,
      localTunnel: localTunnel,
      proxyJumpConfigURL: nil,
      jumpAlias: nil
    )
  }

  static func buildLocalTunnelSSHArguments(
    configuration config: NativeSSHConfiguration,
    localTunnel: NativeSSHLocalTunnelConfiguration,
    proxyJumpConfigURL: URL?,
    jumpAlias: String?
  ) -> [String] {
    var args = strictSSHArguments(
      for: config,
      allocateTerminal: false,
      clearAllForwardings: false,
      proxyJumpConfigURL: proxyJumpConfigURL,
      jumpAlias: jumpAlias
    )
    args.append(contentsOf: [
      "-N",
      "-o", "ExitOnForwardFailure=yes",
      localTunnel.kind == .dynamic ? "-D" : "-L",
      localTunnel.kind == .dynamic ? "127.0.0.1:\(localTunnel.localPort)" : localForwardArgument(localTunnel),
      "\(config.username)@\(config.host)",
    ])
    return args
  }

  /// Arguments for one fixed, non-interactive, read-only metrics command (FR-023).
  /// Same strict trust policy as sessions; no PTY, no forwardings. ProxyJump is unsupported.
  static func buildMetricsSSHArguments(for config: NativeSSHConfiguration) -> [String] {
    precondition(config.proxyJump == nil, "Metrics do not support ProxyJump.")
    var args = strictSSHArguments(
      for: config, allocateTerminal: false, clearAllForwardings: true,
      proxyJumpConfigURL: nil, jumpAlias: nil)
    args.append(contentsOf: ["\(config.username)@\(config.host)", RemoteHostMetricsParser.command])
    return args
  }

  private static func strictSSHArguments(
    for config: NativeSSHConfiguration,
    allocateTerminal: Bool,
    clearAllForwardings: Bool,
    proxyJumpConfigURL: URL?,
    jumpAlias: String?
  ) -> [String] {
    let hasProxyJumpConfig = proxyJumpConfigURL != nil && jumpAlias != nil
    precondition((proxyJumpConfigURL == nil) == (jumpAlias == nil), "ProxyJump config URL and alias must be supplied together.")
    precondition((config.proxyJump != nil) == hasProxyJumpConfig, "ProxyJump must use its private generated SSH config.")

    let usesAskpassCredential: Bool
    if case .keychainAskpass = config.authentication {
      usesAskpassCredential = true
    } else {
      usesAskpassCredential = false
    }

    var args = [allocateTerminal ? "-tt" : "-T"]
    if let proxyJumpConfigURL, let jumpAlias {
      args.append(contentsOf: ["-F", proxyJumpConfigURL.path, "-J", jumpAlias])
    } else {
      args.append(contentsOf: ["-F", "/dev/null"])
    }
    args.append(contentsOf: [
      "-p", String(config.port),
    ])
    if !usesAskpassCredential {
      // BatchMode suppresses all interaction; keep it only for agent/identity auth.
      args.append(contentsOf: ["-o", "BatchMode=yes"])
    }
    args.append(contentsOf: [
      "-o", "StrictHostKeyChecking=yes",
      "-o", "UserKnownHostsFile=\(config.knownHostsFileURL.path)",
      "-o", "GlobalKnownHostsFile=/dev/null",
      "-o", "UpdateHostKeys=no",
      "-o", "CheckHostIP=no",
      "-o", "ConnectTimeout=10",
      "-o", "ServerAliveInterval=30",
      "-o", "ServerAliveCountMax=3",
      "-o", "EscapeChar=none",
      "-o", "ForwardAgent=no",
      "-o", "ForwardX11=no",
    ])

    if clearAllForwardings {
      args.append(contentsOf: ["-o", "ClearAllForwardings=yes"])
    }

    switch config.authentication {
    case .agent(let socketURL):
      args.append(contentsOf: [
        "-o", "PasswordAuthentication=no",
        "-o", "KbdInteractiveAuthentication=no",
        "-o", "PreferredAuthentications=publickey",
        "-o", "IdentityFile=none",
        "-o", "IdentitiesOnly=no",
        "-o", "IdentityAgent=\(socketURL.path)",
      ])
    case .identityFile(let fileURL):
      args.append(contentsOf: [
        "-o", "PasswordAuthentication=no",
        "-o", "KbdInteractiveAuthentication=no",
        "-o", "PreferredAuthentications=publickey",
        "-i", fileURL.path,
        "-o", "IdentitiesOnly=yes",
        "-o", "IdentityAgent=none",
      ])
    case .keychainAskpass:
      // Credential-based authentication: one prompt attempt, delivered only
      // through the askpass helper (never argv, never the PTY).
      args.append(contentsOf: [
        "-o", "PasswordAuthentication=yes",
        "-o", "KbdInteractiveAuthentication=yes",
        "-o", "PreferredAuthentications=publickey,password,keyboard-interactive",
        "-o", "NumberOfPasswordPrompts=1",
      ])
      if case .keychainAskpass(_, _, let identityFile) = config.authentication, let identityFile {
        args.append(contentsOf: [
          "-i", identityFile.path,
          "-o", "IdentitiesOnly=yes",
          "-o", "IdentityAgent=none",
        ])
      } else {
        args.append(contentsOf: [
          "-o", "IdentityFile=none",
          "-o", "IdentitiesOnly=no",
          "-o", "IdentityAgent=none",
        ])
      }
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

private extension Character {
  var isASCIIAlphanumeric: Bool {
    isASCII && (isLetter || isNumber)
  }
}

/// Delivers a Keychain secret once through a private FIFO, never through argv or environment.
public final class KeychainAskpassHelper: @unchecked Sendable {
  static let scriptContents = """
    #!/bin/sh
    exec /bin/cat "$MRW_ASKPASS_FIFO"
    """

  private let directoryURL: URL
  private let scriptURL: URL
  private let fifoURL: URL
  private let lock = NSLock()
  private var cancelled = false

  static func isValidReference(service: String, account: String) -> Bool {
    KeychainCredentialReference.isValid(service: service, account: account)
  }

  static func install(
    for configuration: NativeSSHConfiguration,
    isCancelled: @escaping @Sendable () -> Bool = { false }
  ) throws -> KeychainAskpassHelper {
    guard case .keychainAskpass(let service, let account, _) = configuration.authentication,
      configuration.proxyJump == nil else { throw NativeSSHError.askpassUnavailable }
    guard !isCancelled() else { throw NativeSSHError.sessionNotRunning }
    let trust = NativeSSHHostTrustService(knownHostsFileURL: configuration.knownHostsFileURL)
    guard case .trusted = try trust.evaluateEndpoint(host: configuration.host, port: configuration.port, isCancelled: isCancelled),
      !isCancelled() else {
      throw NativeSSHError.hostVerificationFailed(details: "Host key is not trusted.")
    }
    return try install {
      guard !isCancelled() else { throw NativeSSHError.sessionNotRunning }
      return try KeychainCredentialStore().read(.init(service: service, account: account))
    }
  }

  static func install(secret: ProtectedSecret) throws -> KeychainAskpassHelper {
    try install { secret }
  }

  static func install(readSecret: @escaping @Sendable () throws -> ProtectedSecret) throws -> KeychainAskpassHelper {
    let directory = FileManager.default.temporaryDirectory
      .appendingPathComponent("mrw-askpass-\(UUID().uuidString)", isDirectory: true)
    guard mkdir(directory.path, 0o700) == 0 else { throw NativeSSHError.askpassUnavailable }
    let script = directory.appendingPathComponent("mrw-askpass.sh")
    let fifo = directory.appendingPathComponent("secret.fifo")
    do {
      guard mkfifo(fifo.path, 0o600) == 0 else { throw NativeSSHError.askpassUnavailable }
      let fd = open(script.path, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW, 0o700)
      guard fd >= 0 else { throw NativeSSHError.askpassUnavailable }
      let bytes = Array(scriptContents.utf8)
      var offset = 0
      while offset < bytes.count {
        let n = bytes.withUnsafeBytes { Darwin.write(fd, $0.baseAddress!.advanced(by: offset), bytes.count - offset) }
        if n < 0 && errno == EINTR { continue }
        if n <= 0 { break }
        offset += n
      }
      Darwin.close(fd)
      guard offset == bytes.count else { throw NativeSSHError.askpassUnavailable }
      let helper = KeychainAskpassHelper(directory: directory, script: script, fifo: fifo)
      DispatchQueue.global(qos: .userInitiated).async { helper.deliver(readSecret: readSecret) }
      return helper
    } catch {
      _ = unlink(script.path)
      _ = unlink(fifo.path)
      _ = rmdir(directory.path)
      throw error
    }
  }

  private init(directory: URL, script: URL, fifo: URL) {
    directoryURL = directory
    scriptURL = script
    fifoURL = fifo
  }

  private func deliver(readSecret: @escaping @Sendable () throws -> ProtectedSecret) {
    defer { _ = unlink(fifoURL.path) }
    // ssh opens the FIFO only after connect + key exchange (ConnectTimeout=10), so the wait for the reader
    // gets its own window; the write deadline starts when the reader actually opens. Still one-shot.
    let openDeadline = DispatchTime.now().uptimeNanoseconds + 60_000_000_000
    var deadline = openDeadline
    while DispatchTime.now().uptimeNanoseconds < openDeadline {
      lock.lock()
      let shouldStop = cancelled
      lock.unlock()
      if shouldStop { return }
      let fd = open(fifoURL.path, O_WRONLY | O_NONBLOCK | O_NOFOLLOW)
      if fd >= 0 {
        defer { Darwin.close(fd) }
        deadline = DispatchTime.now().uptimeNanoseconds + 30_000_000_000
        guard fcntl(fd, F_SETNOSIGPIPE, 1) != -1 else { return }
        lock.lock()
        let shouldStop = cancelled
        lock.unlock()
        guard !shouldStop, let secret = try? readSecret() else { return }
        var bytes = secret.withBytes { $0 } ?? []
        defer { for index in bytes.indices { bytes[index] = 0 } }
        var offset = 0
        while offset < bytes.count {
          lock.lock()
          let shouldStop = cancelled
          lock.unlock()
          if shouldStop || DispatchTime.now().uptimeNanoseconds >= deadline { return }
          let n = bytes.withUnsafeBytes { Darwin.write(fd, $0.baseAddress!.advanced(by: offset), bytes.count - offset) }
          if n > 0 { offset += n }
          else if n < 0 && (errno == EINTR || errno == EAGAIN) { usleep(20_000) }
          else { return }
        }
        return
      }
      if errno != ENXIO && errno != EINTR { return }
      usleep(20_000)
    }
  }

  func childEnvironment(for authentication: NativeSSHAuthentication) -> [String: String] {
    guard case .keychainAskpass = authentication else { return [:] }
    return ["SSH_ASKPASS": scriptURL.path, "SSH_ASKPASS_REQUIRE": "force", "MRW_ASKPASS_FIFO": fifoURL.path]
  }

  public func cleanup() {
    lock.lock()
    cancelled = true
    _ = unlink(fifoURL.path)
    _ = unlink(scriptURL.path)
    _ = rmdir(directoryURL.path)
    lock.unlock()
  }

  deinit { cleanup() }
}
