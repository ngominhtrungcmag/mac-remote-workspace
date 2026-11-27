import Darwin
import Foundation

final class SFTPOutputCollector: @unchecked Sendable {
  private let lock = NSLock()
  private let limit: Int
  private var stored = Data()
  private var exceeded = false

  init(limit: Int) { self.limit = limit }

  func append(_ data: Data) {
    lock.lock()
    defer { lock.unlock() }
    guard !exceeded else { return }
    guard data.count <= limit - stored.count else { exceeded = true; return }
    stored.append(data)
  }

  var didExceedLimit: Bool {
    lock.lock()
    defer { lock.unlock() }
    return exceeded
  }

  var data: Data {
    lock.lock()
    defer { lock.unlock() }
    return stored
  }
}

final class SFTPIdleBox: @unchecked Sendable {
  private let lock = NSLock()
  private var tracker: SFTPIdleTracker

  init(now: UInt64) {
    self.tracker = SFTPIdleTracker(now: now)
  }

  @discardableResult
  func observe(size: Int64, now: UInt64) -> Bool {
    lock.lock()
    defer { lock.unlock() }
    return tracker.observe(size: size, now: now)
  }

  func hasTimedOut(now: UInt64, seconds: TimeInterval) -> Bool {
    lock.lock()
    defer { lock.unlock() }
    return tracker.hasTimedOut(now: now, seconds: seconds)
  }
}

struct SFTPIdleTracker {
  private(set) var lastSize: Int64 = 0
  private var lastChange: UInt64

  init(now: UInt64) { lastChange = now }

  mutating func observe(size: Int64, now: UInt64) -> Bool {
    guard size > lastSize else { return false }
    lastSize = size
    lastChange = now
    return true
  }

  func hasTimedOut(now: UInt64, seconds: TimeInterval) -> Bool {
    now - lastChange >= UInt64(seconds * 1_000_000_000)
  }
}

/// Bounded streaming parser for OpenSSH `/usr/bin/sftp -vvv` stderr during `put`:
/// counts successful acknowledged upload bytes (`In write loop, ack for <id> <len> bytes at <offset>`)
/// while discarding verbose diagnostic lines so neither secrets/paths nor multi-gigabyte debug logs are retained.
final class SFTPUploadDiagnosticStream: @unchecked Sendable {
  private static let maxLineBytes = 4096
  private static let ackMarker = "In write loop, ack for "

  private let lock = NSLock()
  private var lineBuffer = Data()
  private var discardingOversizedLine = false
  private(set) var acknowledgedBytes: Int64 = 0
  private var previousLineWasSuccessfulStatus = false

  func consume(
    _ chunk: Data,
    into collector: SFTPOutputCollector,
    onAcknowledgedBytes: (Int64) -> Void = { _ in }
  ) {
    for byte in chunk {
      if byte == 0x0A {
        let completedLine: Data? = {
          lock.lock()
          defer {
            lineBuffer.removeAll(keepingCapacity: true)
            discardingOversizedLine = false
            lock.unlock()
          }
          return discardingOversizedLine ? nil : lineBuffer
        }()
        if let completedLine {
          processLine(completedLine, into: collector, onAcknowledgedBytes: onAcknowledgedBytes)
        }
      } else if byte != 0x0D {
        lock.lock()
        if !discardingOversizedLine {
          if lineBuffer.count < Self.maxLineBytes {
            lineBuffer.append(byte)
          } else {
            lineBuffer.removeAll(keepingCapacity: true)
            discardingOversizedLine = true
          }
        }
        lock.unlock()
      }
    }
  }

  func finish(
    into collector: SFTPOutputCollector,
    onAcknowledgedBytes: (Int64) -> Void = { _ in }
  ) {
    let trailingLine: Data? = {
      lock.lock()
      defer {
        lineBuffer.removeAll(keepingCapacity: true)
        discardingOversizedLine = false
        lock.unlock()
      }
      return (!discardingOversizedLine && !lineBuffer.isEmpty) ? lineBuffer : nil
    }()
    if let trailingLine {
      processLine(trailingLine, into: collector, onAcknowledgedBytes: onAcknowledgedBytes)
    }
  }

  private func processLine(
    _ lineData: Data,
    into collector: SFTPOutputCollector,
    onAcknowledgedBytes: (Int64) -> Void
  ) {
    guard let line = String(data: lineData, encoding: .utf8) else { return }
    let trimmed = line.trimmingCharacters(in: .whitespacesAndNewlines)
    let successfulStatus = previousLineWasSuccessfulStatus
    previousLineWasSuccessfulStatus = trimmed == "debug3: SSH2_FXP_STATUS 0"
    if successfulStatus, let length = Self.parseWriteAckLength(trimmed) {
      let (total, overflow) = acknowledgedBytes.addingReportingOverflow(length)
      guard !overflow else { return }
      acknowledgedBytes = total
      onAcknowledgedBytes(total)
    }
    // Upload diagnostics are never returned to callers, including unprefixed SSH messages.
  }

  static func parseWriteAckLength(_ line: String) -> Int64? {
    guard line.hasPrefix("debug3:") else { return nil }
    guard let markerRange = line.range(of: ackMarker) else { return nil }
    let remainder = line[markerRange.upperBound...]
    let parts = remainder.split(whereSeparator: \.isWhitespace)
    // Expected tokens: <id> <len> "bytes" "at" <offset>
    guard parts.count == 5,
          parts[2] == "bytes",
          parts[3] == "at",
          UInt64(parts[0]) != nil,
          let length = Int64(parts[1]), length > 0,
          let offset = Int64(parts[4]), offset >= 0 else {
      return nil
    }
    let (_, overflow) = offset.addingReportingOverflow(length)
    return overflow ? nil : length
  }
}

/// POSIX read returns available bytes immediately; FileHandle.readData(ofLength:) waits to fill the buffer.
final class SFTPNonblockingPipe {
  private let descriptor: Int32
  private var bytes = [UInt8](repeating: 0, count: 65536)
  private(set) var reachedEOF = false

  init(_ handle: FileHandle) throws {
    descriptor = handle.fileDescriptor
    let flags = fcntl(descriptor, F_GETFL)
    guard flags >= 0, fcntl(descriptor, F_SETFL, flags | O_NONBLOCK) >= 0 else {
      throw POSIXError(.EIO)
    }
  }

  func read() throws -> Data? {
    guard !reachedEOF else { return nil }
    let count = Darwin.read(descriptor, &bytes, bytes.count)
    if count > 0 { return Data(bytes.prefix(count)) }
    if count == 0 { reachedEOF = true; return nil }
    if errno == EAGAIN || errno == EINTR { return nil }
    throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO)
  }
}

enum SFTPProcessTeardown {
  static func stop(_ process: Process) -> Bool {
    let group = process.processIdentifier
    // The caller verifies group ownership immediately after launch.
    _ = kill(-group, SIGTERM)
    let deadline = DispatchTime.now().uptimeNanoseconds + 500_000_000
    while process.isRunning && DispatchTime.now().uptimeNanoseconds < deadline { usleep(5_000) }
    _ = kill(-group, SIGKILL)
    let killDeadline = DispatchTime.now().uptimeNanoseconds + 500_000_000
    while process.isRunning && DispatchTime.now().uptimeNanoseconds < killDeadline { usleep(5_000) }
    return !process.isRunning
  }
}

extension NativeSFTPClient {
  // MARK: - Execution Engine

  static func buildBaseArguments(
    for configuration: NativeSSHConfiguration,
    proxyJumpConfig: NativeSSHProxyJumpConfigurationFile?,
    verbose: Bool,
    subsystem: Bool = false
  ) -> [String] {
    var args = verbose ? ["-vvv"] : []
    if let proxyJumpConfig {
      args += ["-F", proxyJumpConfig.fileURL.path, "-o", "ProxyJump=\(proxyJumpConfig.jumpAlias)"]
    } else {
      args += ["-F", "/dev/null"]
    }
    args += [
      "-o", "GlobalKnownHostsFile=/dev/null",
      "-o", "StrictHostKeyChecking=yes",
      "-o", "UserKnownHostsFile=\(configuration.knownHostsFileURL.path)",
      subsystem ? "-p" : "-P", String(configuration.port),
    ]
    return args
  }

  func withSFTPProcess<Result>(
    subsystem: Bool,
    verbose: Bool,
    isCancelled: @escaping @Sendable () -> Bool,
    operation: (Process, FileHandle, FileHandle, FileHandle) throws -> Result
  ) throws -> Result {
    guard !isCancelled() else { throw SFTPError.cancelled }

    let proxyJumpConfig = try configuration.proxyJump.map { _ in
      try NativeSSHProxyJumpConfigurationFile.create(for: configuration)
    }
    defer { withExtendedLifetime(proxyJumpConfig) {} }
    var args = Self.buildBaseArguments(
      for: configuration, proxyJumpConfig: proxyJumpConfig, verbose: verbose, subsystem: subsystem
    )

    var env: [String: String] = [
      "PATH": "/usr/bin:/bin", "LC_ALL": "C", "HOME": NSHomeDirectory(),
      "TERM": configuration.termEnvironment,
    ]
    var askpassHelper: KeychainAskpassHelper?
    defer { askpassHelper?.cleanup() }

    switch configuration.authentication {
    case .agent(let socketURL):
      args.append(contentsOf: [
        "-o", "BatchMode=yes",
        "-o", "PasswordAuthentication=no",
        "-o", "PubkeyAuthentication=yes",
      ])
      env["SSH_AUTH_SOCK"] = socketURL.path

    case .identityFile(let fileURL):
      args.append(contentsOf: [
        "-o", "BatchMode=yes",
        "-o", "IdentityFile=\(fileURL.path)",
        "-o", "PasswordAuthentication=no",
        "-o", "PubkeyAuthentication=yes",
      ])
      env["SSH_AUTH_SOCK"] = ""

    case .keychainAskpass(_, _, let identityFile):
      do {
        let helper = try KeychainAskpassHelper.install(for: configuration, isCancelled: isCancelled)
        askpassHelper = helper
        env.merge(helper.childEnvironment(for: configuration.authentication)) { _, new in new }
        env["SSH_ASKPASS_REQUIRE"] = "force"
        env["DISPLAY"] = ":0"
      } catch {
        throw SFTPError.askpassUnavailable
      }

      args.append(contentsOf: [
        "-o", "BatchMode=no",
        "-o", "NumberOfPasswordPrompts=1",
      ])
      if let identityFile {
        args.append(contentsOf: [
          "-o", "IdentityFile=\(identityFile.path)",
          "-o", "PubkeyAuthentication=yes",
        ])
      }
    }

    let destination = "\(configuration.username)@\(configuration.host)"
    if subsystem {
      args += ["-o", "ClearAllForwardings=yes", "-o", "PermitLocalCommand=no", "-T", "-s", "--", destination, "sftp"]
    } else {
      args += ["-b", "-", destination]
    }

    let process = Process()
    process.executableURL = URL(fileURLWithPath: subsystem ? "/usr/bin/ssh" : "/usr/bin/sftp")
    process.arguments = args
    process.environment = env

    let stdinPipe = Pipe()
    let stdoutPipe = Pipe()
    let stderrPipe = Pipe()
    process.standardInput = stdinPipe
    process.standardOutput = stdoutPipe
    process.standardError = subsystem ? FileHandle.nullDevice : stderrPipe

    defer {
      for pipe in [stdinPipe, stdoutPipe, stderrPipe] {
        try? pipe.fileHandleForReading.close()
        try? pipe.fileHandleForWriting.close()
      }
    }
    try process.run()
    // Foundation launches a separate process group on macOS; fail closed if that changes.
    guard getpgid(process.processIdentifier) == process.processIdentifier else {
      process.terminate()
      throw SFTPError.connectionFailed("SFTP subprocess has no isolated process group.")
    }
    defer { _ = SFTPProcessTeardown.stop(process) }

    return try operation(
      process, stdinPipe.fileHandleForWriting, stdoutPipe.fileHandleForReading, stderrPipe.fileHandleForReading
    )
  }

  func executeBatchCommands(
    _ commands: [String],
    timeoutSeconds: TimeInterval? = 30,
    progressFile: URL? = nil,
    trackUploadAckProgress: Bool = false,
    onProgress: @escaping @Sendable (Int64) -> Void = { _ in },
    isCancelled: @escaping @Sendable () -> Bool = { false }
  ) throws -> (exitCode: Int32, stdout: String, stderr: String) {
    try withSFTPProcess(subsystem: false, verbose: trackUploadAckProgress, isCancelled: isCancelled) {
      process, inputHandle, outputHandle, errorHandle in
      let batchScript = commands.joined(separator: "\n") + "\nquit\n"
      try inputHandle.write(contentsOf: Data(batchScript.utf8))
      try inputHandle.close()

      let outCollector = SFTPOutputCollector(limit: 4 * 1024 * 1024)
      let errCollector = SFTPOutputCollector(limit: 4 * 1024 * 1024)
      let idle = SFTPIdleBox(now: DispatchTime.now().uptimeNanoseconds)
      let diagnostics = SFTPUploadDiagnosticStream()
      let output = try SFTPNonblockingPipe(outputHandle)
      let errors = try SFTPNonblockingPipe(errorHandle)
      var drainDeadline: UInt64?

      while true {
        if let chunk = try output.read(), !trackUploadAckProgress { outCollector.append(chunk) }
        if let chunk = try errors.read() {
          if trackUploadAckProgress {
            diagnostics.consume(chunk, into: errCollector) { acknowledged in
              if idle.observe(size: acknowledged, now: DispatchTime.now().uptimeNanoseconds) {
                onProgress(acknowledged)
              }
            }
          } else {
            errCollector.append(chunk)
          }
        }
        if let progressFile,
          let size = (try? FileManager.default.attributesOfItem(atPath: progressFile.path)[.size] as? NSNumber)?.int64Value,
          idle.observe(size: size, now: DispatchTime.now().uptimeNanoseconds) {
          onProgress(size)
        }
        if outCollector.didExceedLimit || errCollector.didExceedLimit {
          throw SFTPError.remoteError("SFTP output exceeded the 4 MiB limit.")
        }
        if isCancelled() { throw SFTPError.cancelled }
        let now = DispatchTime.now().uptimeNanoseconds
        if !process.isRunning {
          if output.reachedEOF && errors.reachedEOF { break }
          // A descendant retaining a pipe must never keep the caller waiting indefinitely.
          if drainDeadline == nil { drainDeadline = now + 1_000_000_000 }
          if now >= drainDeadline! {
            throw SFTPError.remoteError("SFTP subprocess output did not close.")
          }
        } else if let timeoutSeconds, idle.hasTimedOut(now: now, seconds: timeoutSeconds) {
          throw SFTPError.remoteError("SFTP subprocess timed out after \(Int(ceil(timeoutSeconds))) seconds.")
        }
        usleep(5_000)
      }
      diagnostics.finish(into: errCollector) { acknowledged in onProgress(acknowledged) }

      guard !outCollector.didExceedLimit, !errCollector.didExceedLimit else {
        throw SFTPError.remoteError("SFTP output exceeded the 4 MiB limit.")
      }
      guard let stdoutStr = String(data: outCollector.data, encoding: .utf8),
            let stderrStr = String(data: errCollector.data, encoding: .utf8) else {
        throw SFTPError.remoteError("SFTP output is not valid UTF-8.")
      }

      return (process.terminationStatus, stdoutStr, stderrStr)
    }
  }

  static let renameInitPacket = Data([0, 0, 0, 5, 1, 0, 0, 0, 3])
  private static let renamePacketLimit = 256 * 1024

  static func renamePacket(from old: String, to new: String) throws -> Data {
    let oldLength = old.utf8.count
    let newLength = new.utf8.count
    guard oldLength <= renamePacketLimit - 13 else { throw SFTPError.invalidPath(old) }
    guard newLength <= renamePacketLimit - 13 - oldLength else { throw SFTPError.invalidPath(new) }

    var packet = Data()
    func appendUInt32(_ value: Int) {
      withUnsafeBytes(of: UInt32(value).bigEndian) { packet.append(contentsOf: $0) }
    }
    appendUInt32(13 + oldLength + newLength)
    packet.append(18)
    appendUInt32(1)
    appendUInt32(oldLength)
    packet.append(contentsOf: old.utf8)
    appendUInt32(newLength)
    packet.append(contentsOf: new.utf8)
    return packet
  }

  private static func packetUInt32(_ packet: Data, at offset: Int) -> Int {
    packet.withUnsafeBytes { Int(UInt32(bigEndian: $0.loadUnaligned(fromByteOffset: offset, as: UInt32.self))) }
  }

  static func exchangeRename(
    _ request: Data,
    input: FileHandle,
    output: FileHandle,
    isCancelled: () -> Bool
  ) throws -> Data {
    let fd = input.fileDescriptor
    let flags = fcntl(fd, F_GETFL)
    guard flags >= 0, fcntl(fd, F_SETFL, flags | O_NONBLOCK) >= 0, fcntl(fd, F_SETNOSIGPIPE, 1) >= 0 else {
      throw POSIXError(.EIO)
    }
    let reader = try SFTPNonblockingPipe(output)
    let deadline = DispatchTime.now().uptimeNanoseconds + 30_000_000_000

    func checkDeadline() throws {
      if isCancelled() { throw SFTPError.cancelled }
      if DispatchTime.now().uptimeNanoseconds >= deadline {
        throw SFTPError.remoteError("SFTP rename timed out.")
      }
    }

    func send(_ packet: Data) throws {
      try packet.withUnsafeBytes { bytes in
        var offset = 0
        while offset < bytes.count {
          try checkDeadline()
          let written = Darwin.write(fd, bytes.baseAddress!.advanced(by: offset), bytes.count - offset)
          if written > 0 {
            offset += written
          } else if written < 0, errno == EAGAIN || errno == EINTR {
            usleep(5_000)
          } else {
            throw SFTPError.connectionFailed("Could not write to the SFTP subsystem.")
          }
        }
      }
    }

    func receive() throws -> Data {
      var packet = Data()
      while true {
        try checkDeadline()
        if let chunk = try reader.read() {
          packet.append(chunk)
          guard packet.count >= 4 else { continue }
          let size = packetUInt32(packet, at: 0)
          guard size > 0, size <= renamePacketLimit, packet.count <= size + 4 else {
            throw SFTPError.remoteError("Invalid SFTP packet length.")
          }
          if packet.count == size + 4 { return packet }
        } else if reader.reachedEOF {
          throw SFTPError.connectionFailed("SFTP subsystem closed before replying.")
        } else {
          usleep(5_000)
        }
      }
    }

    try send(renameInitPacket)
    let version = try receive()
    guard version.count >= 9, version[4] == 2, packetUInt32(version, at: 5) == 3 else {
      throw SFTPError.remoteError("SFTP subsystem did not negotiate version 3.")
    }
    try send(request)
    return try receive()
  }

  static func checkRenameStatus(
    _ packet: Data,
    from old: String,
    to new: String,
    destinationExists: () throws -> Bool
  ) throws {
    let invalidStatus = SFTPError.remoteError("Invalid SFTP rename status.")
    guard (21...(renamePacketLimit + 4)).contains(packet.count),
          packetUInt32(packet, at: 0) == packet.count - 4,
          packet[packet.startIndex + 4] == 101, packetUInt32(packet, at: 5) == 1 else { throw invalidStatus }
    let messageLength = packetUInt32(packet, at: 13)
    guard messageLength <= packet.count - 21 else { throw invalidStatus }
    let languageOffset = 17 + messageLength
    guard packetUInt32(packet, at: languageOffset) == packet.count - languageOffset - 4 else {
      throw invalidStatus
    }

    switch packetUInt32(packet, at: 9) {
    case 0: return
    case 2: throw SFTPError.fileNotFound(old)
    case 3: throw SFTPError.permissionDenied(old)
    case 11: throw SFTPError.collision(new)
    case 4:
      let message = String(decoding: packet.dropFirst(17).prefix(messageLength), as: UTF8.self)
      if message == "File exists" { throw SFTPError.collision(new) }
      if try destinationExists() { throw SFTPError.collision(new) }
    default: break
    }
    throw SFTPError.remoteError("Failed to rename path.")
  }

}
