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
  case knownHostsUnparseable(String)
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
    case .knownHostsUnparseable(let details):
      return "known_hosts file contains unreadable or malformed entries: \(details)"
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

  // MARK: - Safe Subprocess Execution Helper (Anti-Deadlock)

  private final class PipeCollector: @unchecked Sendable {
    private let lock = NSLock()
    private var _data = Data()

    var data: Data {
      lock.lock()
      defer { lock.unlock() }
      return _data
    }

    func collect(from handle: FileHandle) {
      let read = handle.readDataToEndOfFile()
      lock.lock()
      _data = read
      lock.unlock()
    }
  }

  /// Executes a subprocess while asynchronously draining stdout and stderr to prevent pipe buffer deadlock.
  public static func runSubprocess(
    executableURL: URL,
    arguments: [String],
    standardInput: Data? = nil
  ) throws -> (exitCode: Int32, stdout: Data, stderr: Data) {
    let process = Process()
    process.executableURL = executableURL
    process.arguments = arguments

    let stdoutPipe = Pipe()
    let stderrPipe = Pipe()
    process.standardOutput = stdoutPipe
    process.standardError = stderrPipe

    let stdinPipe: Pipe?
    if standardInput != nil {
      let pipe = Pipe()
      process.standardInput = pipe
      stdinPipe = pipe
    } else {
      stdinPipe = nil
    }

    try process.run()

    let ioGroup = DispatchGroup()
    let stdoutCollector = PipeCollector()
    let stderrCollector = PipeCollector()

    ioGroup.enter()
    DispatchQueue.global(qos: .userInitiated).async {
      stdoutCollector.collect(from: stdoutPipe.fileHandleForReading)
      ioGroup.leave()
    }

    ioGroup.enter()
    DispatchQueue.global(qos: .userInitiated).async {
      stderrCollector.collect(from: stderrPipe.fileHandleForReading)
      ioGroup.leave()
    }

    if let stdinPipe = stdinPipe, let input = standardInput {
      ioGroup.enter()
      DispatchQueue.global(qos: .userInitiated).async {
        stdinPipe.fileHandleForWriting.write(input)
        stdinPipe.fileHandleForWriting.closeFile()
        ioGroup.leave()
      }
    }

    process.waitUntilExit()
    ioGroup.wait()

    return (process.terminationStatus, stdoutCollector.data, stderrCollector.data)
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

  /// Validates the format of known_hosts file contents to fail closed on malformed entries.
  private func validateKnownHostsFileFormat() throws {
    guard FileManager.default.fileExists(atPath: knownHostsFileURL.path) else { return }
    guard let contents = try? String(contentsOf: knownHostsFileURL, encoding: .utf8) else {
      throw SSHHostTrustError.knownHostsUnparseable("Unable to read \(knownHostsFileURL.path) as UTF-8")
    }

    let lines = contents.components(separatedBy: .newlines)
    for (lineIndex, rawLine) in lines.enumerated() {
      let trimmed = rawLine.trimmingCharacters(in: .whitespaces)
      guard !trimmed.isEmpty, !trimmed.hasPrefix("#") else { continue }

      var line = trimmed
      if line.hasPrefix("@") {
        let parts = line.split(maxSplits: 1, omittingEmptySubsequences: true, whereSeparator: { $0.isWhitespace })
        let marker = parts[0]
        guard marker == "@revoked" || marker == "@cert-authority" else {
          throw SSHHostTrustError.knownHostsUnparseable("Unsupported marker '\(marker)' at line \(lineIndex + 1)")
        }
        guard parts.count > 1 else {
          throw SSHHostTrustError.knownHostsUnparseable("Marker without host/key entry at line \(lineIndex + 1)")
        }
        line = String(parts[1])
      }

      let tokens = line.split(whereSeparator: { $0.isWhitespace })
      guard tokens.count >= 3 else {
        throw SSHHostTrustError.knownHostsUnparseable("Malformed known_hosts entry at line \(lineIndex + 1): '\(trimmed)'")
      }

      let keyBase64 = String(tokens[2])
      guard Data(base64Encoded: keyBase64) != nil else {
        throw SSHHostTrustError.knownHostsUnparseable("Invalid base64 host key at line \(lineIndex + 1): '\(trimmed)'")
      }
    }
  }

  /// Query known_hosts using `/usr/bin/ssh-keygen -F <pattern> -f <file>`.
  /// Preserves OpenSSH semantics:
  /// - Fails closed on ssh-keygen error (exit code != 0 or 1).
  /// - Fails closed on any unparseable line or markers like `@revoked` / `@cert-authority`.
  public func queryRecordedKeys(host: String, port: Int) throws -> [SSHHostKeyRecord] {
    try Self.validateEndpoint(host: host, port: port)
    let pattern = Self.formatHostPattern(host: host, port: port)
    guard FileManager.default.fileExists(atPath: knownHostsFileURL.path) else {
      return []
    }

    // Validate the known_hosts file format; never treat unreadable/malformed known_hosts as unknown.
    try validateKnownHostsFileFormat()

    let result = try Self.runSubprocess(
      executableURL: URL(fileURLWithPath: "/usr/bin/ssh-keygen"),
      arguments: ["-F", pattern, "-f", knownHostsFileURL.path]
    )

    // ssh-keygen -F returns:
    // 0 = host found
    // 1 = host not found
    // >1 = error / failure
    if result.exitCode > 1 {
      let errStr = String(data: result.stderr, encoding: .utf8) ?? "Unknown ssh-keygen error"
      throw SSHHostTrustError.knownHostsUnparseable(errStr)
    }

    guard let output = String(data: result.stdout, encoding: .utf8), !output.isEmpty else {
      return []
    }

    var records: [SSHHostKeyRecord] = []
    let lines = output.components(separatedBy: .newlines)
    for rawLine in lines {
      let trimmed = rawLine.trimmingCharacters(in: .whitespaces)
      guard !trimmed.isEmpty, !trimmed.hasPrefix("#") else { continue }

      // Check for OpenSSH markers like @revoked or @cert-authority
      if trimmed.hasPrefix("@") {
        let parts = trimmed.split(whereSeparator: { $0.isWhitespace })
        let marker = parts.first ?? ""
        if marker == "@revoked" {
          throw SSHHostTrustError.knownHostsUnparseable("Host key is marked @revoked in known_hosts for \(pattern)")
        } else if marker == "@cert-authority" {
          throw SSHHostTrustError.knownHostsUnparseable("Host key is marked @cert-authority in known_hosts for \(pattern)")
        } else {
          throw SSHHostTrustError.knownHostsUnparseable("Unsupported marker '\(marker)' in known_hosts for \(pattern)")
        }
      }

      do {
        let record = try parseHostKeyLine(trimmed)
        records.append(record)
      } catch {
        throw SSHHostTrustError.knownHostsUnparseable("Malformed known_hosts entry for \(pattern): \(error.localizedDescription)")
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

    let result: (exitCode: Int32, stdout: Data, stderr: Data)
    do {
      result = try Self.runSubprocess(
        executableURL: URL(fileURLWithPath: "/usr/bin/ssh-keyscan"),
        arguments: [
          "-t", "ed25519,ecdsa,rsa",
          "-T", String(max(1, timeoutSeconds)),
          "-p", String(port),
          host
        ]
      )
    } catch {
      throw SSHHostTrustError.probeFailed(error.localizedDescription)
    }

    let output = String(data: result.stdout, encoding: .utf8) ?? ""
    let errOutput = String(data: result.stderr, encoding: .utf8) ?? ""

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
    guard let inputData = normalized.data(using: .utf8) else {
      throw SSHHostTrustError.parsingFailed("Failed to encode line for inspection.")
    }

    let result: (exitCode: Int32, stdout: Data, stderr: Data)
    do {
      result = try Self.runSubprocess(
        executableURL: URL(fileURLWithPath: "/usr/bin/ssh-keygen"),
        arguments: ["-l", "-v", "-E", "sha256", "-f", "-"],
        standardInput: inputData
      )
    } catch {
      throw SSHHostTrustError.parsingFailed("Failed to spawn ssh-keygen: \(error.localizedDescription)")
    }

    guard result.exitCode == 0,
          let keygenOutput = String(data: result.stdout, encoding: .utf8),
          !keygenOutput.isEmpty else {
      let errStr = String(data: result.stderr, encoding: .utf8) ?? "unknown"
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
    expectedPort: Int
  ) throws {
    guard challenge.host == expectedHost, challenge.port == expectedPort else {
      throw SSHHostTrustError.challengeMismatch(
        details: "Challenge endpoint \(challenge.host):\(challenge.port) does not match requested \(expectedHost):\(expectedPort)"
      )
    }

    try Self.validateEndpoint(host: expectedHost, port: expectedPort)

    // Ensure directory exists with 0700 permissions
    let parentDir = knownHostsFileURL.deletingLastPathComponent()
    if !FileManager.default.fileExists(atPath: parentDir.path) {
      try FileManager.default.createDirectory(at: parentDir, withIntermediateDirectories: true, attributes: [
        .posixPermissions: 0o700
      ])
    }

    // Open or create file for coordinated read/write with exclusive lock
    let filePath = knownHostsFileURL.path
    let fd = open(filePath, O_RDWR | O_CREAT, 0o600)
    guard fd >= 0 else {
      throw SSHHostTrustError.knownHostsFileUnwritable(filePath)
    }

    defer {
      flock(fd, LOCK_UN)
      close(fd)
    }

    // Acquire exclusive advisory lock
    guard flock(fd, LOCK_EX) == 0 else {
      throw SSHHostTrustError.knownHostsFileUnwritable("Failed to acquire exclusive lock on \(filePath)")
    }

    // Safety check under lock: ensure no conflicting entry exists in known_hosts
    let currentRecorded = try queryRecordedKeys(host: expectedHost, port: expectedPort)
    for recorded in currentRecorded {
      // If any existing key doesn't match the approved challenge key, fail closed
      if recorded.keyType != challenge.presentedKey.keyType || recorded.keyBase64 != challenge.presentedKey.keyBase64 {
        throw SSHHostTrustError.mismatchBlocked(
          details: "Refusing to overwrite existing recorded key (\(recorded.keyType)) for \(expectedHost):\(expectedPort)"
        )
      }
    }

    // If identical key is already present, nothing to append
    if currentRecorded.contains(where: { $0.keyType == challenge.presentedKey.keyType && $0.keyBase64 == challenge.presentedKey.keyBase64 }) {
      return
    }

    // Check existing content size and ensure trailing newline
    let currentLength = lseek(fd, 0, SEEK_END)
    var prefixNewline = ""
    if currentLength > 0 {
      var lastByte: UInt8 = 0
      lseek(fd, currentLength - 1, SEEK_SET)
      let bytesRead = read(fd, &lastByte, 1)
      if bytesRead == 1 && lastByte != 0x0A { // not '\n'
        prefixNewline = "\n"
      }
      lseek(fd, 0, SEEK_END)
    }

    let pattern = Self.formatHostPattern(host: expectedHost, port: expectedPort)
    let newEntry = "\(prefixNewline)\(pattern) \(challenge.presentedKey.keyType) \(challenge.presentedKey.keyBase64)\n"

    guard let entryData = newEntry.data(using: .utf8) else {
      throw SSHHostTrustError.parsingFailed("Failed to encode known_hosts entry as UTF-8.")
    }

    let written = entryData.withUnsafeBytes { ptr in
      write(fd, ptr.baseAddress, entryData.count)
    }

    guard written == entryData.count else {
      throw SSHHostTrustError.knownHostsFileUnwritable("Failed to write entry to \(filePath)")
    }

    fsync(fd)
  }
}
