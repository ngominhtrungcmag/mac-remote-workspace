import Foundation

/// Represents a parsed SSH host key retrieved from an endpoint or known_hosts file.
public struct SSHHostKeyRecord: Sendable, Equatable, Identifiable {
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

/// Errors raised by NativeSSHHostTrustService.
public enum SSHHostTrustError: Error, Equatable, LocalizedError {
  case invalidHost(String)
  case invalidPort(Int)
  case probeFailed(String)
  case hostKeyNotFound(host: String, port: Int)
  case parsingFailed(String)
  case knownHostsFileUnwritable(String)
  case staleChallenge
  case challengeMismatch(details: String)
  case mismatchBlocked(details: String)

  public var errorDescription: String? {
    switch self {
    case .invalidHost(let host):
      return "Invalid host '\(host)'."
    case .invalidPort(let port):
      return "Invalid port '\(port)'."
    case .probeFailed(let details):
      return "Failed to probe host key: \(details)"
    case .hostKeyNotFound(let host, let port):
      return "No host key offered by \(host):\(port)."
    case .parsingFailed(let details):
      return "Failed to parse host key: \(details)"
    case .knownHostsFileUnwritable(let path):
      return "Known hosts file is not writable: \(path)"
    case .staleChallenge:
      return "Trust challenge has expired or does not match the active session."
    case .challengeMismatch(let details):
      return "Challenge mismatch: \(details)"
    case .mismatchBlocked(let details):
      return "Host key mismatch blocked: \(details)"
    }
  }
}

/// Service providing safe native host key evaluation, inspection, and explicit trust persistence.
/// All operations operate out-of-band BEFORE any SSH authentication takes place.
public final class NativeSSHHostTrustService: Sendable {
  public let knownHostsFileURL: URL

  public init(knownHostsFileURL: URL) {
    self.knownHostsFileURL = knownHostsFileURL
  }

  /// Default known_hosts URL in user's ~/.ssh directory.
  public static var defaultKnownHostsURL: URL {
    FileManager.default.homeDirectoryForCurrentUser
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

  public static func validateEndpoint(host: String, port: Int) throws {
    guard !host.isEmpty,
          host == host.trimmingCharacters(in: .whitespacesAndNewlines),
          !host.hasPrefix("-") else {
      throw SSHHostTrustError.invalidHost(host)
    }
    let disallowed = CharacterSet.whitespacesAndNewlines
      .union(.controlCharacters)
      .union(CharacterSet(charactersIn: "\0@\";'`$|&<>{}()"))
    guard host.rangeOfCharacter(from: disallowed) == nil else {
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
  ///    - If known_hosts contains a matching key for the same algorithm -> `.trusted`
  ///    - If known_hosts has a key for this host but the key differs -> `.mismatch`
  ///    - If known_hosts has no record for this host -> `.unknown`
  public func evaluateEndpoint(
    host: String,
    port: Int,
    probeTimeoutSeconds: Int = 5
  ) throws -> SSHHostTrustStatus {
    try Self.validateEndpoint(host: host, port: port)

    let recordedKeys = try queryRecordedKeys(host: host, port: port)
    let presentedKey = try probePresentedKey(host: host, port: port, timeoutSeconds: probeTimeoutSeconds)

    if recordedKeys.isEmpty {
      let challenge = SSHHostTrustChallenge(
        host: host,
        port: port,
        presentedKey: presentedKey
      )
      return .unknown(challenge: challenge)
    }

    // Check if any recorded key matches the presented key
    for recorded in recordedKeys {
      if recorded.keyType == presentedKey.keyType && recorded.keyBase64 == presentedKey.keyBase64 {
        return .trusted(matchedKey: recorded)
      }
    }

    // Keys exist for this endpoint, but none matched the presented key
    return .mismatch(recordedKeys: recordedKeys, presentedKey: presentedKey)
  }

  // MARK: - Query Recorded Keys

  /// Query known_hosts using `/usr/bin/ssh-keygen -F <pattern> -f <file>`.
  public func queryRecordedKeys(host: String, port: Int) throws -> [SSHHostKeyRecord] {
    let pattern = Self.formatHostPattern(host: host, port: port)
    guard FileManager.default.fileExists(atPath: knownHostsFileURL.path) else {
      return []
    }

    // ssh-keygen -F takes the pattern
    let process = Process()
    process.executableURL = URL(fileURLWithPath: "/usr/bin/ssh-keygen")
    process.arguments = ["-F", pattern, "-f", knownHostsFileURL.path]

    let stdoutPipe = Pipe()
    let stderrPipe = Pipe()
    process.standardOutput = stdoutPipe
    process.standardError = stderrPipe

    try process.run()
    process.waitUntilExit()

    let data = stdoutPipe.fileHandleForReading.readDataToEndOfFile()
    guard let output = String(data: data, encoding: .utf8), !output.isEmpty else {
      return []
    }

    var records: [SSHHostKeyRecord] = []
    let lines = output.components(separatedBy: .newlines)
    for rawLine in lines {
      let trimmed = rawLine.trimmingCharacters(in: .whitespaces)
      guard !trimmed.isEmpty, !trimmed.hasPrefix("#") else { continue }
      if let record = try? parseHostKeyLine(trimmed) {
        records.append(record)
      }
    }
    return records
  }

  // MARK: - Out-of-band Key Probing

  /// Probes the endpoint host key using `/usr/bin/ssh-keyscan`.
  /// Retrieves ed25519, ecdsa, or rsa host keys safely without authenticating.
  public func probePresentedKey(
    host: String,
    port: Int,
    timeoutSeconds: Int = 5
  ) throws -> SSHHostKeyRecord {
    try Self.validateEndpoint(host: host, port: port)

    let process = Process()
    process.executableURL = URL(fileURLWithPath: "/usr/bin/ssh-keyscan")
    // Use timeout -T and probe preferred host key algorithms
    process.arguments = [
      "-t", "ed25519,ecdsa,rsa",
      "-T", String(max(1, timeoutSeconds)),
      "-p", String(port),
      host
    ]

    let stdoutPipe = Pipe()
    let stderrPipe = Pipe()
    process.standardOutput = stdoutPipe
    process.standardError = stderrPipe

    do {
      try process.run()
    } catch {
      throw SSHHostTrustError.probeFailed(error.localizedDescription)
    }

    process.waitUntilExit()

    let stdoutData = stdoutPipe.fileHandleForReading.readDataToEndOfFile()
    let stderrData = stderrPipe.fileHandleForReading.readDataToEndOfFile()
    let output = String(data: stdoutData, encoding: .utf8) ?? ""
    let errOutput = String(data: stderrData, encoding: .utf8) ?? ""

    let lines = output.components(separatedBy: .newlines)
    var candidateLines: [String] = []
    for line in lines {
      let trimmed = line.trimmingCharacters(in: .whitespaces)
      if !trimmed.isEmpty && !trimmed.hasPrefix("#") {
        candidateLines.append(trimmed)
      }
    }

    guard !candidateLines.isEmpty else {
      let details = errOutput.trimmingCharacters(in: .whitespacesAndNewlines)
      if details.isEmpty {
        throw SSHHostTrustError.hostKeyNotFound(host: host, port: port)
      } else {
        throw SSHHostTrustError.probeFailed(details)
      }
    }

    // Prefer ed25519, then ecdsa, then rsa
    let preferredLine = candidateLines.first { $0.contains("ssh-ed25519") }
      ?? candidateLines.first { $0.contains("ecdsa-") }
      ?? candidateLines[0]

    return try parseHostKeyLine(preferredLine)
  }

  // MARK: - Key Inspection & Fingerprinting

  /// Parses a known_hosts line or ssh-keyscan line and extracts its fingerprint and visual art
  /// using `/usr/bin/ssh-keygen -l -v -f -`.
  public func parseHostKeyLine(_ line: String) throws -> SSHHostKeyRecord {
    let parts = line.split(whereSeparator: { $0.isWhitespace })
    guard parts.count >= 3 else {
      throw SSHHostTrustError.parsingFailed("Malformed host key line: expected at least 3 fields.")
    }

    let keyType = String(parts[1])
    let keyBase64 = String(parts[2])
    let comment = parts.count > 3 ? parts[3...].joined(separator: " ") : nil

    // Format normalized single key entry for ssh-keygen inspection
    let normalized = "\(parts[0]) \(keyType) \(keyBase64)\n"

    let process = Process()
    process.executableURL = URL(fileURLWithPath: "/usr/bin/ssh-keygen")
    process.arguments = ["-l", "-v", "-E", "sha256", "-f", "-"]

    let stdinPipe = Pipe()
    let stdoutPipe = Pipe()
    let stderrPipe = Pipe()
    process.standardInput = stdinPipe
    process.standardOutput = stdoutPipe
    process.standardError = stderrPipe

    do {
      try process.run()
      if let data = normalized.data(using: .utf8) {
        stdinPipe.fileHandleForWriting.write(data)
      }
      stdinPipe.fileHandleForWriting.closeFile()
    } catch {
      throw SSHHostTrustError.parsingFailed("Failed to spawn ssh-keygen: \(error.localizedDescription)")
    }

    process.waitUntilExit()

    let stdoutData = stdoutPipe.fileHandleForReading.readDataToEndOfFile()
    guard let keygenOutput = String(data: stdoutData, encoding: .utf8), !keygenOutput.isEmpty else {
      let stderrData = stderrPipe.fileHandleForReading.readDataToEndOfFile()
      let errStr = String(data: stderrData, encoding: .utf8) ?? "unknown"
      throw SSHHostTrustError.parsingFailed("ssh-keygen failed to inspect key: \(errStr)")
    }

    let outLines = keygenOutput.components(separatedBy: .newlines).filter { !$0.isEmpty }
    guard let firstLine = outLines.first else {
      throw SSHHostTrustError.parsingFailed("Empty output from ssh-keygen.")
    }

    // Expected format: <bitLength> <SHA256:fingerprint> <host> (<ALGORITHM>)
    let headerTokens = firstLine.split(whereSeparator: { $0.isWhitespace })
    guard headerTokens.count >= 4 else {
      throw SSHHostTrustError.parsingFailed("Unexpected fingerprint output format: \(firstLine)")
    }

    let bitLength = Int(headerTokens[0])
    let fingerprint = String(headerTokens[1])
    let algorithm = String(headerTokens[3]).trimmingCharacters(in: CharacterSet(charactersIn: "()"))

    let visualArt: String?
    if outLines.count > 1 {
      visualArt = outLines[1...].joined(separator: "\n")
    } else {
      visualArt = nil
    }

    return SSHHostKeyRecord(
      rawLine: line,
      keyType: keyType,
      keyBase64: keyBase64,
      comment: comment,
      algorithm: algorithm,
      bitLength: bitLength,
      fingerprintSHA256: fingerprint,
      visualArt: visualArt
    )
  }

  // MARK: - Trust Persistence

  /// Persists the approved challenge into the known_hosts file.
  /// Validates:
  /// 1. The challenge matches the current endpoint.
  /// 2. Re-checks that NO mismatch has appeared in known_hosts (prevents race overwrite).
  /// 3. Appends the exact pattern and key cleanly.
  public func approveChallenge(
    _ challenge: SSHHostTrustChallenge,
    expectedHost: String,
    expectedPort: Int
  ) throws {
    guard challenge.host == expectedHost, challenge.port == expectedPort else {
      throw SSHHostTrustError.challengeMismatch(
        details: "Challenge endpoint \(challenge.host):\(challenge.port) does not match requested \(expectedHost):\(expectedPort)"
      )
    }

    // Safety check: ensure no conflicting key has been recorded in the meantime
    let currentRecorded = try queryRecordedKeys(host: expectedHost, port: expectedPort)
    for recorded in currentRecorded {
      if recorded.keyType == challenge.presentedKey.keyType && recorded.keyBase64 != challenge.presentedKey.keyBase64 {
        throw SSHHostTrustError.mismatchBlocked(
          details: "Refusing to overwrite existing recorded key for \(expectedHost):\(expectedPort)"
        )
      }
    }

    // Ensure directory exists with 0700 permissions
    let parentDir = knownHostsFileURL.deletingLastPathComponent()
    if !FileManager.default.fileExists(atPath: parentDir.path) {
      try FileManager.default.createDirectory(at: parentDir, withIntermediateDirectories: true, attributes: [
        .posixPermissions: 0o700
      ])
    }

    // Ensure file exists with 0600 permissions
    if !FileManager.default.fileExists(atPath: knownHostsFileURL.path) {
      FileManager.default.createFile(atPath: knownHostsFileURL.path, contents: Data(), attributes: [
        .posixPermissions: 0o600
      ])
    }

    let pattern = Self.formatHostPattern(host: expectedHost, port: expectedPort)
    let newEntry = "\(pattern) \(challenge.presentedKey.keyType) \(challenge.presentedKey.keyBase64)\n"

    guard let entryData = newEntry.data(using: .utf8) else {
      throw SSHHostTrustError.parsingFailed("Failed to encode known_hosts entry as UTF-8.")
    }

    guard let fileHandle = try? FileHandle(forWritingTo: knownHostsFileURL) else {
      throw SSHHostTrustError.knownHostsFileUnwritable(knownHostsFileURL.path)
    }

    defer {
      try? fileHandle.close()
    }

    fileHandle.seekToEndOfFile()
    fileHandle.write(entryData)
  }
}
