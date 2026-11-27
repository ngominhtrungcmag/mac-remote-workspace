import Darwin
import Foundation

enum SSHHostKeyProber {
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

  private final class TimeoutFlag: @unchecked Sendable {
    private let lock = NSLock()
    private var _didTimeout = false

    var didTimeout: Bool {
      lock.lock()
      defer { lock.unlock() }
      return _didTimeout
    }

    func markTimedOut() {
      lock.lock()
      _didTimeout = true
      lock.unlock()
    }
  }

  /// Executes a subprocess while asynchronously draining stdout and stderr to prevent pipe buffer deadlock.
  static func runSubprocess(
    executableURL: URL,
    arguments: [String],
    standardInput: Data? = nil,
    timeoutSeconds: TimeInterval = 10,
    isCancelled: @escaping @Sendable () -> Bool = { false }
  ) throws -> (exitCode: Int32, stdout: Data, stderr: Data) {
    guard !isCancelled() else { throw SSHHostTrustError.staleChallenge }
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

    let timeout = TimeoutFlag()
    let boundedTimeout = timeoutSeconds.isFinite ? min(60, max(0.1, timeoutSeconds)) : 10
    let deadline = DispatchTime.now().uptimeNanoseconds + UInt64(boundedTimeout * 1_000_000_000)
    let monitor = DispatchSource.makeTimerSource(queue: DispatchQueue.global(qos: .utility))
    monitor.schedule(deadline: .now() + .milliseconds(20), repeating: .milliseconds(20))
    monitor.setEventHandler {
      guard process.isRunning else { return }
      if isCancelled() {
        process.terminate()
        if process.isRunning { _ = kill(process.processIdentifier, SIGKILL) }
      } else if DispatchTime.now().uptimeNanoseconds >= deadline {
        timeout.markTimedOut()
        process.terminate()
        if process.isRunning { _ = kill(process.processIdentifier, SIGKILL) }
      }
    }
    monitor.resume()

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
    monitor.cancel()
    ioGroup.wait()

    if isCancelled() { throw SSHHostTrustError.staleChallenge }
    if timeout.didTimeout { throw SSHHostTrustError.subprocessTimedOut(executableURL.lastPathComponent) }

    return (process.terminationStatus, stdoutCollector.data, stderrCollector.data)
  }

  // MARK: - Out-of-band Key Probing

  /// Probes the endpoint host key using `/usr/bin/ssh-keyscan`.
  /// Retrieves ed25519, ecdsa, or rsa host keys safely without authenticating.
  static func probePresentedKey(
    host: String,
    port: Int,
    timeoutSeconds: Int = 5,
    isCancelled: @escaping @Sendable () -> Bool = { false }
  ) throws -> SSHHostKeyRecord {
    try probePresentedKeys(host: host, port: port, timeoutSeconds: timeoutSeconds, isCancelled: isCancelled)[0]
  }

  /// All scanned host keys, preferred (ed25519, then ecdsa, then others) first.
  static func probePresentedKeys(
    host: String,
    port: Int,
    timeoutSeconds: Int = 5,
    isCancelled: @escaping @Sendable () -> Bool = { false }
  ) throws -> [SSHHostKeyRecord] {
    try NativeSSHHostTrustService.validateEndpoint(host: host, port: port)
    let boundedTimeout = min(30, max(1, timeoutSeconds))

    let result: (exitCode: Int32, stdout: Data, stderr: Data)
    do {
      result = try Self.runSubprocess(
        executableURL: URL(fileURLWithPath: "/usr/bin/ssh-keyscan"),
        arguments: [
          "-t", "ed25519,ecdsa,rsa",
          "-T", String(boundedTimeout),
          "-p", String(port),
          host
        ],
        timeoutSeconds: TimeInterval(boundedTimeout + 5),
        isCancelled: isCancelled
      )
    } catch {
      if case SSHHostTrustError.staleChallenge = error { throw error }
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
    func rank(_ line: String) -> Int {
      line.contains("ssh-ed25519") ? 0 : line.contains("ecdsa-") ? 1 : 2
    }
    let ordered = candidateLines.enumerated()
      .sorted { (rank($0.element), $0.offset) < (rank($1.element), $1.offset) }
      .map(\.element)
    return try ordered.map { try parseHostKeyLine($0, isCancelled: isCancelled) }
  }

  // MARK: - Key Inspection & Fingerprinting

  /// Parses a known_hosts line or ssh-keyscan line and extracts its fingerprint and visual art
  /// using `/usr/bin/ssh-keygen -l -v -f -`.
  static func parseHostKeyLine(
    _ line: String,
    isCancelled: @escaping @Sendable () -> Bool = { false }
  ) throws -> SSHHostKeyRecord {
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
        standardInput: inputData,
        isCancelled: isCancelled
      )
    } catch {
      if case SSHHostTrustError.staleChallenge = error { throw error }
      if case SSHHostTrustError.subprocessTimedOut = error { throw error }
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
}
