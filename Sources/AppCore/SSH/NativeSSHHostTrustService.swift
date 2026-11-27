import Darwin
import Foundation

public typealias SSHHostTrustPersistenceAuthorization = (() throws -> Void) throws -> Bool

/// Represents a parsed SSH host key retrieved from an endpoint or known_hosts file.
public struct SSHHostKeyRecord: Sendable, Equatable, Identifiable, Hashable {
  public var id: String { rawLine }
  public let rawLine: String
  public let keyType: String
  public let keyBase64: String
  public let comment: String?
  public let algorithm: String
  public let bitLength: Int?
  public let fingerprintSHA256: String
  public let visualArt: String?

  public init(
    rawLine: String,
    keyType: String,
    keyBase64: String,
    comment: String? = nil,
    algorithm: String,
    bitLength: Int? = nil,
    fingerprintSHA256: String,
    visualArt: String? = nil
  ) {
    self.rawLine = rawLine
    self.keyType = keyType
    self.keyBase64 = keyBase64
    self.comment = comment
    self.algorithm = algorithm
    self.bitLength = bitLength
    self.fingerprintSHA256 = fingerprintSHA256
    self.visualArt = visualArt
  }
}

/// Result of evaluating an endpoint's host key against a known_hosts store.
public enum SSHHostTrustStatus: Sendable, Equatable {
  /// The host key is already present in known_hosts and matches strictly.
  case trusted(matchedKey: SSHHostKeyRecord)
  /// The host key is not present in known_hosts; requires user verification.
  case unknown(challenge: SSHHostTrustChallenge)
  /// The host key presented by the endpoint differs from the key recorded in known_hosts.
  /// Hard block — connection must not proceed.
  case mismatch(recordedKeys: [SSHHostKeyRecord], presentedKey: SSHHostKeyRecord)
}

/// An ephemeral challenge generated during host key verification.
/// Tied strictly to the specific endpoint, key, session ID, and nonce.
public struct SSHHostTrustChallenge: Sendable, Equatable, Identifiable {
  public let id: UUID
  public let host: String
  public let port: Int
  public let presentedKey: SSHHostKeyRecord
  public let nonce: String
  public let createdAt: Date

  public init(
    id: UUID = UUID(),
    host: String,
    port: Int,
    presentedKey: SSHHostKeyRecord,
    nonce: String = UUID().uuidString,
    createdAt: Date = Date()
  ) {
    self.id = id
    self.host = host
    self.port = port
    self.presentedKey = presentedKey
    self.nonce = nonce
    self.createdAt = createdAt
  }
}

/// A parsed entry from a known_hosts file, representing a trusted or recorded host key.
public struct KnownHostEntry: Sendable, Equatable, Identifiable, Hashable {
  public var id: String { "\(lineNumber):\(hostPattern):\(keyRecord.fingerprintSHA256)" }
  public let lineNumber: Int
  public let rawLine: String
  public let hostPattern: String
  public let marker: String?
  public let isHashed: Bool
  public let keyRecord: SSHHostKeyRecord

  public init(
    lineNumber: Int,
    rawLine: String,
    hostPattern: String,
    marker: String? = nil,
    isHashed: Bool = false,
    keyRecord: SSHHostKeyRecord
  ) {
    self.lineNumber = lineNumber
    self.rawLine = rawLine
    self.hostPattern = hostPattern
    self.marker = marker
    self.isHashed = isHashed
    self.keyRecord = keyRecord
  }
}

/// Errors raised by NativeSSHHostTrustService.
public enum SSHHostTrustError: Error, Equatable, AppCoreLocalizedError {
  case invalidHost(String)
  case invalidPort(Int)
  case probeFailed(String)
  case hostKeyNotFound(host: String, port: Int)
  case parsingFailed(String)
  case knownHostsUnparseable(String)
  case knownHostsFileUnwritable(String)
  case subprocessTimedOut(String)
  case staleChallenge
  case challengeMismatch(details: String)
  case mismatchBlocked(details: String)

  public func displayDescription(locale: Locale?) -> String? {
    switch self {
    case .invalidHost(let host):
      return AppCoreLocalization.format("Invalid host '%1$@'.", host, locale: locale)
    case .invalidPort(let port):
      return AppCoreLocalization.format("Invalid port '%1$@'.", String(port), locale: locale)
    case .probeFailed(let details):
      return AppCoreLocalization.format("Failed to probe host key: %1$@", details, locale: locale)
    case .hostKeyNotFound(let host, let port):
      return AppCoreLocalization.format("No host key offered by %1$@:%2$@.", host, String(port), locale: locale)
    case .parsingFailed(let details):
      return AppCoreLocalization.format("Failed to parse host key: %1$@", details, locale: locale)
    case .knownHostsUnparseable(let details):
      return AppCoreLocalization.format("known_hosts file contains unreadable or malformed entries: %1$@", details, locale: locale)
    case .knownHostsFileUnwritable(let path):
      return AppCoreLocalization.format("Known hosts file is not writable: %1$@", path, locale: locale)
    case .subprocessTimedOut(let executable):
      return AppCoreLocalization.format("Host-trust helper timed out: %1$@", executable, locale: locale)
    case .staleChallenge:
      return AppCoreLocalization.string("Trust challenge has expired or does not match the active session.", locale: locale)
    case .challengeMismatch(let details):
      return AppCoreLocalization.format("Challenge mismatch: %1$@", details, locale: locale)
    case .mismatchBlocked(let details):
      return AppCoreLocalization.format("Host key mismatch blocked: %1$@", details, locale: locale)
    }
  }
}

/// Service providing safe native host key evaluation, inspection, and explicit trust persistence.
/// Direct probes do not authenticate. Forwarded ProxyJump probes authenticate only to the already
/// trusted jump host and never authenticate to the endpoint whose key is being inspected.
public final class NativeSSHHostTrustService: Sendable {
  public let knownHostsFileURL: URL
  /// Optional audit sink: (action, "host:port", outcome, errorCode). Metadata only.
  public typealias AuditSink = @Sendable (String, String, AuditOutcome, String?) -> Void
  private let knownHosts: KnownHostsFileStore
  private let audit: AuditSink?

  public init(knownHostsFileURL: URL, audit: AuditSink? = nil) {
    // Resolve symlinked dotfiles once; O_NOFOLLOW checks then apply to the real target.
    let resolvedURL = knownHostsFileURL.resolvingSymlinksInPath()
    self.knownHostsFileURL = resolvedURL
    self.knownHosts = KnownHostsFileStore(knownHostsFileURL: resolvedURL)
    self.audit = audit
  }

  private func record(_ action: String, _ host: String, _ port: Int, _ outcome: AuditOutcome = .success, _ code: String? = nil) {
    RedactedLogger.shared.info("hostkey", "\(action) \(host):\(port) \(outcome.rawValue)")
    audit?(action, "\(host):\(port)", outcome, code)
  }

  private static let auditRepository = try? SQLiteHostRepository.openApplicationRepository()

  /// Production sink writing to the application audit table.
  public static let appAuditSink: AuditSink = { action, entity, outcome, code in
    guard let repo = auditRepository else { return }
    try? repo.recordAuditEvent(action: action, entityType: "ssh_host_key", entityID: entity, outcome: outcome, errorCode: code)
  }

  /// Default known_hosts URL in user's ~/.ssh directory.
  public static var defaultKnownHostsURL: URL {
    knownHostsURL()
  }

  static func knownHostsURL(environment: [String: String] = ProcessInfo.processInfo.environment) -> URL {
    if environment["XCODE_RUNNING_FOR_PREVIEWS"] == "1" {
      return SQLiteHostRepository.applicationSupportDirectory(environment: environment)!.appendingPathComponent("known_hosts")
    }
    return FileManager.default.homeDirectoryForCurrentUser
      .appendingPathComponent(".ssh")
      .appendingPathComponent("known_hosts")
  }

  // MARK: - Endpoint Formatting

  /// Formats the host and port pattern according to OpenSSH known_hosts rules:
  /// - Standard port 22 IPv4 / hostname: `example.com` or `127.0.0.1`
  /// - Non-standard port: `[example.com]:2222` or `[127.0.0.1]:2222`
  /// - IPv6 standard port: `[::1]` or `::1` (OpenSSH bracket format is `[::1]` or `::1`)
  /// - IPv6 non-standard port: `[::1]:2222`
  public static func formatHostPattern(host: String, port: Int) -> String {
    let isIPv6 = host.contains(":")
    if port == 22 {
      if isIPv6 && !host.hasPrefix("[") {
        return host
      }
      return host
    } else {
      let cleanHost = host.trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
      return "[\(cleanHost)]:\(port)"
    }
  }

  // MARK: - Validation

  private static func isValidIPv4(_ str: String) -> Bool {
    var sin = sockaddr_in()
    return str.withCString { inet_pton(AF_INET, $0, &sin.sin_addr) } == 1
  }

  private static func isValidIPv6(_ str: String) -> Bool {
    var sin6 = sockaddr_in6()
    return str.withCString { inet_pton(AF_INET6, $0, &sin6.sin6_addr) } == 1
  }

  private static func isValidHostname(_ str: String) -> Bool {
    guard !str.isEmpty, str.count <= 253 else { return false }
    let labels = str.split(separator: ".", omittingEmptySubsequences: false)
    guard !labels.isEmpty else { return false }
    for label in labels {
      guard !label.isEmpty, label.count <= 63 else { return false }
      guard !label.hasPrefix("-"), !label.hasSuffix("-") else { return false }
      let allowed = CharacterSet(charactersIn: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-")
      if label.unicodeScalars.contains(where: { !allowed.contains($0) }) {
        return false
      }
    }
    return true
  }

  public static func validateEndpoint(host: String, port: Int) throws {
    guard !host.isEmpty,
          host == host.trimmingCharacters(in: .whitespacesAndNewlines),
          !host.hasPrefix("-") else {
      throw SSHHostTrustError.invalidHost(host)
    }

    // Explicitly reject wildcards, pattern metacharacters, and command injection characters
    let disallowedCharacters = CharacterSet(charactersIn: ",*?!~`'\"$|&;(){}[]\0@")
    // IPv6 enclosed in brackets is permitted only if brackets are at the edges and content is valid IPv6
    var hostToValidate = host
    if host.hasPrefix("[") && host.hasSuffix("]") && host.count > 2 {
      let inner = String(host.dropFirst().dropLast())
      guard isValidIPv6(inner) else {
        throw SSHHostTrustError.invalidHost(host)
      }
      hostToValidate = inner
    } else {
      guard host.rangeOfCharacter(from: disallowedCharacters) == nil else {
        throw SSHHostTrustError.invalidHost(host)
      }
    }

    let isValid = isValidIPv4(hostToValidate) || isValidIPv6(hostToValidate) || isValidHostname(hostToValidate)
    guard isValid else {
      throw SSHHostTrustError.invalidHost(host)
    }

    guard (1...65535).contains(port) else {
      throw SSHHostTrustError.invalidPort(port)
    }
  }

  // MARK: - Trust Evaluation

  /// Evaluate the endpoint out-of-band:
  /// 1. Look up any existing keys for the endpoint in `knownHostsFileURL`.
  /// 2. Probe the endpoint for its currently offered host key using `ssh-keyscan`.
  /// 3. Compare:
  ///    - Any conflicting offered algorithm or complete algorithm replacement -> `.mismatch`
  ///    - Otherwise, a matching recorded key -> `.trusted`
  ///    - If known_hosts has a key for this host but the key differs -> `.mismatch`
  ///    - If known_hosts has no record for this host -> `.unknown`
  public func evaluateEndpoint(
    host: String,
    port: Int,
    probeTimeoutSeconds: Int = 5,
    isCancelled: @escaping @Sendable () -> Bool = { false }
  ) throws -> SSHHostTrustStatus {
    try evaluateEndpoint(
      host: host,
      port: port,
      probeHost: host,
      probePort: port,
      probeTimeoutSeconds: probeTimeoutSeconds,
      isCancelled: isCancelled
    )
  }

  /// Evaluate the real endpoint while reaching it through a short-lived loopback SSH forward.
  /// The trust store and challenge remain bound to `host` and `port`; the local forwarding address
  /// is only a transport detail and is never persisted as host identity.
  func evaluateEndpoint(
    host: String,
    port: Int,
    throughLoopbackPort localPort: Int,
    probeTimeoutSeconds: Int = 5,
    isCancelled: @escaping @Sendable () -> Bool = { false }
  ) throws -> SSHHostTrustStatus {
    guard (1...65535).contains(localPort) else {
      throw SSHHostTrustError.invalidPort(localPort)
    }
    return try evaluateEndpoint(
      host: host,
      port: port,
      probeHost: "127.0.0.1",
      probePort: localPort,
      probeTimeoutSeconds: probeTimeoutSeconds,
      isCancelled: isCancelled
    )
  }

  private func evaluateEndpoint(
    host: String,
    port: Int,
    probeHost: String,
    probePort: Int,
    probeTimeoutSeconds: Int,
    isCancelled: @escaping @Sendable () -> Bool
  ) throws -> SSHHostTrustStatus {
    try Self.validateEndpoint(host: host, port: port)

    let recordedKeys = try queryRecordedKeys(host: host, port: port, isCancelled: isCancelled)
    let keysFromRoute = try probePresentedKeys(
      host: probeHost,
      port: probePort,
      timeoutSeconds: probeTimeoutSeconds,
      isCancelled: isCancelled
    )
    let presentedKeys: [SSHHostKeyRecord]
    if probeHost == host && probePort == port {
      presentedKeys = keysFromRoute
    } else {
      // Rebind the parsed public key to the requested endpoint before exposing the challenge or
      // persisting trust. This keeps localhost forwarding metadata out of known_hosts.
      presentedKeys = try keysFromRoute.map {
        try parseHostKeyLine(
          "\(Self.formatHostPattern(host: host, port: port)) \($0.keyType) \($0.keyBase64)",
          isCancelled: isCancelled
        )
      }
    }
    let status = Self.classify(recordedKeys: recordedKeys, presentedKeys: presentedKeys, host: host, port: port)
    if case .mismatch = status { record("ssh.hostkey.rejected", host, port, .failure, "mismatch") }
    return status
  }

  /// `presentedKeys[0]` is the preferred key shown for first-use approval.
  /// - mismatch: an offered recorded algorithm differs, even if another matches, or no key matches.
  /// - trusted: a presented key matches and no offered recorded algorithm conflicts.
  /// - unknown: no keys are recorded. Callers must supply at least one presented key.
  public static func classify(
    recordedKeys: [SSHHostKeyRecord],
    presentedKeys: [SSHHostKeyRecord],
    host: String,
    port: Int
  ) -> SSHHostTrustStatus {
    if let conflicting = presentedKeys.first(where: { presented in
      let sameType = recordedKeys.filter { $0.keyType == presented.keyType }
      return !sameType.isEmpty && !sameType.contains { $0.keyBase64 == presented.keyBase64 }
    }) {
      return .mismatch(recordedKeys: recordedKeys, presentedKey: conflicting)
    }
    for recorded in recordedKeys
    where presentedKeys.contains(where: { $0.keyType == recorded.keyType && $0.keyBase64 == recorded.keyBase64 }) {
      return .trusted(matchedKey: recorded)
    }
    if !recordedKeys.isEmpty {
      return .mismatch(recordedKeys: recordedKeys, presentedKey: presentedKeys[0])
    }
    return .unknown(challenge: SSHHostTrustChallenge(host: host, port: port, presentedKey: presentedKeys[0]))
  }

  public func queryRecordedKeys(
    host: String,
    port: Int,
    isCancelled: @escaping @Sendable () -> Bool = { false }
  ) throws -> [SSHHostKeyRecord] {
    try knownHosts.queryRecordedKeys(host: host, port: port, isCancelled: isCancelled)
  }

  public func loadAllKnownHosts(
    isCancelled: @escaping @Sendable () -> Bool = { false }
  ) throws -> [KnownHostEntry] {
    try knownHosts.loadAllKnownHosts(isCancelled: isCancelled)
  }

  /// Safely removes a recorded host key entry from the known_hosts file under POSIX file lock.
  public func removeKnownHostEntry(
    _ entry: KnownHostEntry,
    isCancelled: @escaping @Sendable () -> Bool = { false }
  ) throws {
    try knownHosts.removeKnownHostEntry(entry, isCancelled: isCancelled, audit: audit)
  }

  // MARK: - Out-of-band Key Probing

  /// Probes the endpoint host key using `/usr/bin/ssh-keyscan`.
  /// Retrieves ed25519, ecdsa, or rsa host keys safely without authenticating.
  public func probePresentedKey(
    host: String,
    port: Int,
    timeoutSeconds: Int = 5,
    isCancelled: @escaping @Sendable () -> Bool = { false }
  ) throws -> SSHHostKeyRecord {
    try SSHHostKeyProber.probePresentedKey(host: host, port: port, timeoutSeconds: timeoutSeconds, isCancelled: isCancelled)
  }

  /// All scanned host keys, preferred (ed25519, then ecdsa, then others) first.
  public func probePresentedKeys(
    host: String,
    port: Int,
    timeoutSeconds: Int = 5,
    isCancelled: @escaping @Sendable () -> Bool = { false }
  ) throws -> [SSHHostKeyRecord] {
    try SSHHostKeyProber.probePresentedKeys(host: host, port: port, timeoutSeconds: timeoutSeconds, isCancelled: isCancelled)
  }

  /// Parses a known_hosts line or ssh-keyscan line and extracts its fingerprint and visual art
  /// using `/usr/bin/ssh-keygen -l -v -f -`.
  public func parseHostKeyLine(
    _ line: String,
    isCancelled: @escaping @Sendable () -> Bool = { false }
  ) throws -> SSHHostKeyRecord {
    try SSHHostKeyProber.parseHostKeyLine(line, isCancelled: isCancelled)
  }

  /// Executes a subprocess while asynchronously draining stdout and stderr to prevent pipe buffer deadlock.
  public static func runSubprocess(
    executableURL: URL,
    arguments: [String],
    standardInput: Data? = nil,
    timeoutSeconds: TimeInterval = 10,
    isCancelled: @escaping @Sendable () -> Bool = { false }
  ) throws -> (exitCode: Int32, stdout: Data, stderr: Data) {
    try SSHHostKeyProber.runSubprocess(
      executableURL: executableURL, arguments: arguments, standardInput: standardInput,
      timeoutSeconds: timeoutSeconds, isCancelled: isCancelled
    )
  }

  // MARK: - Trust Persistence

  /// Persists the approved challenge into the known_hosts file safely using coordinated file locking.
  /// Validates:
  /// 1. The challenge matches the current endpoint.
  /// 2. Under exclusive file lock, re-checks that NO existing key entry for this host conflicts
  ///    (regardless of key type / algorithm). Fails closed on any conflicting entry.
  /// 3. Ensures trailing newline before appending, preventing corruption of existing file contents.
  /// 4. Synchronizes writes to disk.
  public func approveChallenge(
    _ challenge: SSHHostTrustChallenge,
    expectedHost: String,
    expectedPort: Int,
    isCancelled: @escaping @Sendable () -> Bool = { false },
    authorizePersistence: SSHHostTrustPersistenceAuthorization? = nil
  ) throws {
    guard challenge.host == expectedHost, challenge.port == expectedPort else {
      throw SSHHostTrustError.challengeMismatch(
        details: "Challenge endpoint \(challenge.host):\(challenge.port) does not match requested \(expectedHost):\(expectedPort)"
      )
    }

    try Self.validateEndpoint(host: expectedHost, port: expectedPort)
    guard !isCancelled() else { throw SSHHostTrustError.staleChallenge }

    let filePath = knownHostsFileURL.path
    guard let lockFD = try knownHosts.lockKnownHosts(createIfMissing: true) else {
      throw SSHHostTrustError.knownHostsFileUnwritable(filePath)
    }
    defer { flock(lockFD, LOCK_UN); close(lockFD) }
    guard let fd = try knownHosts.openSecureKnownHostsFile(createIfMissing: true) else {
      throw SSHHostTrustError.knownHostsFileUnwritable(filePath)
    }
    defer { close(fd) }

    // Safety check under lock: ensure no conflicting entry exists in known_hosts
    let currentRecorded = try queryRecordedKeys(host: expectedHost, port: expectedPort, isCancelled: isCancelled)
    for recorded in currentRecorded {
      // If any existing key doesn't match the approved challenge key, fail closed
      if recorded.keyType != challenge.presentedKey.keyType || recorded.keyBase64 != challenge.presentedKey.keyBase64 {
        record("ssh.hostkey.rejected", expectedHost, expectedPort, .failure, "mismatch")
        throw SSHHostTrustError.mismatchBlocked(
          details: "Refusing to overwrite existing recorded key (\(recorded.keyType)) for \(expectedHost):\(expectedPort)"
        )
      }
    }

    // If identical key is already present, nothing to append
    if currentRecorded.contains(where: { $0.keyType == challenge.presentedKey.keyType && $0.keyBase64 == challenge.presentedKey.keyBase64 }) {
      return
    }

    let persist = try knownHosts.prepareAppend(
      fd: fd, pattern: Self.formatHostPattern(host: expectedHost, port: expectedPort), key: challenge.presentedKey
    )

    if let authorizePersistence {
      guard try authorizePersistence(persist) else {
        throw SSHHostTrustError.staleChallenge
      }
    } else {
      guard !isCancelled() else { throw SSHHostTrustError.staleChallenge }
      try persist()
    }
    record("ssh.hostkey.trusted", expectedHost, expectedPort)
  }


  /// Explicit user-confirmed rotation (docs/09-security §4): atomically (under the known_hosts POSIX lock)
  /// replaces every recorded key for host:port with the presented one and emits `ssh.hostkey.rotated`
  /// carrying host:port plus old/new SHA-256 fingerprints (public values). Fails if nothing is trusted yet
  /// (use `approveChallenge`) or if the presented key is already the recorded one. Never called implicitly:
  /// a mismatch during evaluate/approve still fails closed.
  public func rotateKnownHostKey(
    _ challenge: SSHHostTrustChallenge,
    expectedHost: String,
    expectedPort: Int,
    isCancelled: @escaping @Sendable () -> Bool = { false }
  ) throws {
    guard challenge.host == expectedHost, challenge.port == expectedPort else {
      throw SSHHostTrustError.challengeMismatch(
        details: "Challenge endpoint \(challenge.host):\(challenge.port) does not match requested \(expectedHost):\(expectedPort)"
      )
    }
    try Self.validateEndpoint(host: expectedHost, port: expectedPort)
    guard !isCancelled() else { throw SSHHostTrustError.staleChallenge }

    guard let lockFD = try knownHosts.lockKnownHosts(createIfMissing: false) else {
      throw SSHHostTrustError.hostKeyNotFound(host: expectedHost, port: expectedPort)
    }
    defer { flock(lockFD, LOCK_UN); close(lockFD) }
    guard let fd = try knownHosts.openSecureKnownHostsFile(createIfMissing: false) else {
      throw SSHHostTrustError.hostKeyNotFound(host: expectedHost, port: expectedPort)
    }
    defer { close(fd) }

    let old = try queryRecordedKeys(host: expectedHost, port: expectedPort, isCancelled: isCancelled)
    guard !old.isEmpty else {
      throw SSHHostTrustError.hostKeyNotFound(host: expectedHost, port: expectedPort)
    }
    let new = challenge.presentedKey
    if old.contains(where: { $0.keyType == new.keyType && $0.keyBase64 == new.keyBase64 }) {
      throw SSHHostTrustError.challengeMismatch(details: "Presented key is already trusted for \(expectedHost):\(expectedPort)")
    }

    let data = try knownHosts.rotationData(host: expectedHost, port: expectedPort, old: old, new: new)
    guard !isCancelled() else { throw SSHHostTrustError.staleChallenge }

    try knownHosts.replaceKnownHosts(data)
    let oldFP = old.map(\.fingerprintSHA256).joined(separator: ",")
    let entity = "\(expectedHost):\(expectedPort) old=\(oldFP) new=\(new.fingerprintSHA256)"
    RedactedLogger.shared.info("hostkey", "ssh.hostkey.rotated \(entity)")
    audit?("ssh.hostkey.rotated", entity, .success, nil)
  }
}
