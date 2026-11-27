import Darwin
import Foundation

struct KnownHostsFileStore: Sendable {
  let knownHostsFileURL: URL

  // MARK: - Query Recorded Keys

  /// Validates the format of known_hosts file contents to fail closed on malformed entries.
  private func validateKnownHostsFileFormat() throws {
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

  /// Opens the trust store through its verified parent directory, refusing path redirection.
  func openSecureKnownHostsFile(createIfMissing: Bool, writable: Bool = false) throws -> Int32? {
    let parentDirectory = knownHostsFileURL.deletingLastPathComponent()
    // Only chmod what we create ourselves; never rewrite permissions of the user's own files.
    let directoryExisted = FileManager.default.fileExists(atPath: parentDirectory.path)
    let fileExisted = FileManager.default.fileExists(atPath: knownHostsFileURL.path)
    if createIfMissing {
      do {
        try FileManager.default.createDirectory(
          at: parentDirectory,
          withIntermediateDirectories: true,
          attributes: [.posixPermissions: 0o700]
        )
      } catch {
        throw SSHHostTrustError.knownHostsFileUnwritable(parentDirectory.path)
      }
    }

    let directoryFD = open(parentDirectory.path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW)
    guard directoryFD >= 0 else {
      if !createIfMissing && errno == ENOENT { return nil }
      throw SSHHostTrustError.knownHostsFileUnwritable(parentDirectory.path)
    }
    defer { close(directoryFD) }

    var directoryInfo = stat()
    guard fstat(directoryFD, &directoryInfo) == 0,
          (directoryInfo.st_mode & S_IFMT) == S_IFDIR,
          directoryInfo.st_uid == geteuid() else {
      throw SSHHostTrustError.knownHostsFileUnwritable(parentDirectory.path)
    }
    let directoryPermissions = directoryInfo.st_mode & 0o7777
    guard directoryPermissions & 0o022 == 0 else {
      throw SSHHostTrustError.knownHostsFileUnwritable(parentDirectory.path)
    }

    let filename = knownHostsFileURL.lastPathComponent
    guard !filename.isEmpty, filename != ".", filename != ".." else {
      throw SSHHostTrustError.knownHostsFileUnwritable(knownHostsFileURL.path)
    }

    if createIfMissing, !directoryExisted, directoryPermissions != 0o700, fchmod(directoryFD, 0o700) != 0 {
      throw SSHHostTrustError.knownHostsFileUnwritable(parentDirectory.path)
    }

    let fileFlags = O_RDONLY | O_NOFOLLOW | (createIfMissing ? O_CREAT : 0)
    var fileFD = openat(directoryFD, filename, fileFlags, 0o600)
    guard fileFD >= 0 else {
      if !createIfMissing && errno == ENOENT { return nil }
      throw SSHHostTrustError.knownHostsFileUnwritable(knownHostsFileURL.path)
    }
    var closeFileFD = true
    defer {
      if closeFileFD { close(fileFD) }
    }

    var fileInfo = stat()
    guard fstat(fileFD, &fileInfo) == 0,
          (fileInfo.st_mode & S_IFMT) == S_IFREG,
          fileInfo.st_uid == geteuid() else {
      throw SSHHostTrustError.knownHostsFileUnwritable(knownHostsFileURL.path)
    }
    let filePermissions = fileInfo.st_mode & 0o7777
    guard filePermissions & 0o022 == 0 else {
      throw SSHHostTrustError.knownHostsFileUnwritable(knownHostsFileURL.path)
    }

    if createIfMissing, !fileExisted, filePermissions != 0o600, fchmod(fileFD, 0o600) != 0 {
      throw SSHHostTrustError.knownHostsFileUnwritable(knownHostsFileURL.path)
    }

    if writable {
      let writeFD = openat(directoryFD, filename, O_RDWR | O_NOFOLLOW)
      guard writeFD >= 0 else {
        throw SSHHostTrustError.knownHostsFileUnwritable(knownHostsFileURL.path)
      }
      var writeInfo = stat()
      guard fstat(writeFD, &writeInfo) == 0,
            writeInfo.st_dev == fileInfo.st_dev,
            writeInfo.st_ino == fileInfo.st_ino else {
        close(writeFD)
        throw SSHHostTrustError.knownHostsFileUnwritable(knownHostsFileURL.path)
      }
      close(fileFD)
      fileFD = writeFD
    }

    closeFileFD = false
    return fileFD
  }

  /// Query known_hosts using `/usr/bin/ssh-keygen -F <pattern> -f <file>`.
  /// Preserves OpenSSH semantics:
  /// - Fails closed on ssh-keygen error (exit code != 0 or 1).
  /// - Fails closed on any unparseable line or markers like `@revoked` / `@cert-authority`.
  func queryRecordedKeys(
    host: String,
    port: Int,
    isCancelled: @escaping @Sendable () -> Bool = { false }
  ) throws -> [SSHHostKeyRecord] {
    try NativeSSHHostTrustService.validateEndpoint(host: host, port: port)
    let pattern = NativeSSHHostTrustService.formatHostPattern(host: host, port: port)
    let knownHostsFD: Int32
    do {
      guard let descriptor = try openSecureKnownHostsFile(createIfMissing: false) else { return [] }
      knownHostsFD = descriptor
    } catch {
      throw SSHHostTrustError.knownHostsUnparseable(error.localizedDescription)
    }
    defer { close(knownHostsFD) }

    // Validate the known_hosts file format; never treat unreadable/malformed known_hosts as unknown.
    try validateKnownHostsFileFormat()

    let result = try SSHHostKeyProber.runSubprocess(
      executableURL: URL(fileURLWithPath: "/usr/bin/ssh-keygen"),
      arguments: ["-F", pattern, "-f", knownHostsFileURL.path],
      isCancelled: isCancelled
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
        let record = try SSHHostKeyProber.parseHostKeyLine(trimmed, isCancelled: isCancelled)
        records.append(record)
      } catch {
        throw SSHHostTrustError.knownHostsUnparseable("Malformed known_hosts entry for \(pattern): \(error.localizedDescription)")
      }
    }
    return records
  }

  /// The lock file has a stable inode even when the trust store is replaced.
  func lockKnownHosts(createIfMissing: Bool) throws -> Int32? {
    let directory = knownHostsFileURL.deletingLastPathComponent()
    if createIfMissing {
      try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
    }
    let directoryFD = open(directory.path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
    guard directoryFD >= 0 else {
      if !createIfMissing && errno == ENOENT { return nil }
      throw SSHHostTrustError.knownHostsFileUnwritable(directory.path)
    }
    defer { close(directoryFD) }
    var directoryInfo = stat()
    guard fstat(directoryFD, &directoryInfo) == 0, directoryInfo.st_uid == geteuid(),
          (directoryInfo.st_mode & S_IFMT) == S_IFDIR, directoryInfo.st_mode & 0o022 == 0 else {
      throw SSHHostTrustError.knownHostsFileUnwritable(directory.path)
    }
    let path = knownHostsFileURL.path + ".mrw.lock"
    var fd: Int32 = -1
    for _ in 0..<10 {
      fd = openat(directoryFD, knownHostsFileURL.lastPathComponent + ".mrw.lock", O_CREAT | O_RDWR | O_NOFOLLOW | O_CLOEXEC, 0o600)
      if fd >= 0 || errno != ENOENT { break }
      usleep(1_000)
    }
    guard fd >= 0 else { throw SSHHostTrustError.knownHostsFileUnwritable(path) }
    var info = stat()
    guard fstat(fd, &info) == 0, (info.st_mode & S_IFMT) == S_IFREG,
          info.st_uid == geteuid(), info.st_nlink == 1, fchmod(fd, 0o600) == 0 else {
      close(fd)
      throw SSHHostTrustError.knownHostsFileUnwritable(path)
    }
    while flock(fd, LOCK_EX) != 0 {
      if errno == EINTR { continue }
      close(fd)
      throw SSHHostTrustError.knownHostsFileUnwritable(path)
    }
    return fd
  }

  func prepareAppend(fd: Int32, pattern: String, key: SSHHostKeyRecord) throws -> () throws -> Void {
    let filePath = knownHostsFileURL.path
    // Check existing content size and ensure trailing newline
    let currentLength = lseek(fd, 0, SEEK_END)
    guard currentLength >= 0 else {
      throw SSHHostTrustError.knownHostsFileUnwritable("Failed to inspect \(filePath)")
    }
    var prefixNewline = ""
    if currentLength > 0 {
      var lastByte: UInt8 = 0
      guard lseek(fd, currentLength - 1, SEEK_SET) >= 0 else {
        throw SSHHostTrustError.knownHostsFileUnwritable("Failed to inspect \(filePath)")
      }
      let bytesRead = read(fd, &lastByte, 1)
      guard bytesRead == 1 else {
        throw SSHHostTrustError.knownHostsFileUnwritable("Failed to inspect \(filePath)")
      }
      if lastByte != 0x0A { // not '\n'
        prefixNewline = "\n"
      }
    }

    let newEntry = "\(prefixNewline)\(pattern) \(key.keyType) \(key.keyBase64)\n"

    guard let entryData = newEntry.data(using: .utf8) else {
      throw SSHHostTrustError.parsingFailed("Failed to encode known_hosts entry as UTF-8.")
    }

    return {
      guard let original = try? Data(contentsOf: self.knownHostsFileURL) else {
        throw SSHHostTrustError.knownHostsFileUnwritable(filePath)
      }
      try self.replaceKnownHosts(original + entryData)
    }
  }

  func rotationData(host: String, port: Int, old: [SSHHostKeyRecord], new: SSHHostKeyRecord) throws -> Data {
    let filePath = knownHostsFileURL.path
    let pattern = NativeSSHHostTrustService.formatHostPattern(host: host, port: port)
    guard let originalData = try? Data(contentsOf: knownHostsFileURL),
          let contents = String(data: originalData, encoding: .utf8) else {
      throw SSHHostTrustError.knownHostsUnparseable("Cannot read \(filePath)")
    }
    let oldLines = Set(old.map(\.rawLine))
    var kept: [String] = []
    var removedCount = 0
    for line in contents.components(separatedBy: .newlines) {
      if oldLines.contains(line.trimmingCharacters(in: .whitespaces)) {
        removedCount += 1
        let parts = line.split(maxSplits: 1, omittingEmptySubsequences: true, whereSeparator: { $0.isWhitespace })
        guard parts.count == 2 else { throw SSHHostTrustError.knownHostsUnparseable("Malformed host entry") }
        var hosts = parts[0].split(separator: ",").map(String.init)
        if hosts.count > 1 {
          let matchedLiteral = hosts.contains { $0.lowercased() == pattern.lowercased() }
          hosts.removeAll { $0.lowercased() == pattern.lowercased() }
          if !hosts.isEmpty {
            if !matchedLiteral || hosts.contains(where: { $0.contains("*") || $0.contains("?") }) {
              // A wildcard may still match the rotated endpoint.
              hosts.insert("!" + pattern, at: 0)
            }
            kept.append(hosts.joined(separator: ",") + " " + parts[1])
          }
        } else if hosts.first?.lowercased() != pattern.lowercased() && !(hosts.first?.hasPrefix("|1|") ?? false) {
          kept.append("!" + pattern + "," + parts[0] + " " + parts[1])
        }
      } else {
        kept.append(line)
      }
    }
    guard removedCount >= old.count else {
      throw SSHHostTrustError.knownHostsUnparseable("Could not locate existing entries for \(host):\(port)")
    }
    while let last = kept.last, last.isEmpty { kept.removeLast() }
    kept.append("\(pattern) \(new.keyType) \(new.keyBase64)")
    guard let data = (kept.joined(separator: "\n") + "\n").data(using: .utf8) else {
      throw SSHHostTrustError.parsingFailed("Failed to encode updated known_hosts.")
    }
    return data
  }

  func replaceKnownHosts(_ data: Data) throws {
    let directory = knownHostsFileURL.deletingLastPathComponent()
    let dirFD = open(directory.path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
    guard dirFD >= 0 else { throw SSHHostTrustError.knownHostsFileUnwritable(directory.path) }
    defer { close(dirFD) }
    let temporary = ".mrw-known-hosts-" + UUID().uuidString
    let fd = openat(dirFD, temporary, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0o600)
    guard fd >= 0 else { throw SSHHostTrustError.knownHostsFileUnwritable(directory.path) }
    defer { close(fd); unlinkat(dirFD, temporary, 0) }
    guard fchmod(fd, 0o600) == 0 else { throw SSHHostTrustError.knownHostsFileUnwritable(knownHostsFileURL.path) }
    try Self.overwrite(fd: fd, with: data, path: knownHostsFileURL.path)
    guard renameat(dirFD, temporary, dirFD, knownHostsFileURL.lastPathComponent) == 0 else {
      throw SSHHostTrustError.knownHostsFileUnwritable(knownHostsFileURL.path)
    }
  }

  // MARK: - Known Hosts Management

  /// Loads all host key entries recorded in the known_hosts file.
  func loadAllKnownHosts(
    isCancelled: @escaping @Sendable () -> Bool = { false }
  ) throws -> [KnownHostEntry] {
    guard let fd = try openSecureKnownHostsFile(createIfMissing: false) else {
      return []
    }
    close(fd)

    guard let contents = try? String(contentsOf: knownHostsFileURL, encoding: .utf8) else {
      return []
    }

    var entries: [KnownHostEntry] = []
    let lines = contents.components(separatedBy: .newlines)

    for (index, rawLine) in lines.enumerated() {
      guard !isCancelled() else { throw SSHHostTrustError.staleChallenge }
      let trimmed = rawLine.trimmingCharacters(in: .whitespaces)
      guard !trimmed.isEmpty, !trimmed.hasPrefix("#") else { continue }

      let lineNumber = index + 1
      var parseTarget = trimmed
      var marker: String? = nil

      if parseTarget.hasPrefix("@") {
        let parts = parseTarget.split(maxSplits: 1, omittingEmptySubsequences: true, whereSeparator: { $0.isWhitespace })
        guard parts.count == 2 else { continue }
        marker = String(parts[0])
        parseTarget = String(parts[1])
      }

      let tokens = parseTarget.split(whereSeparator: { $0.isWhitespace })
      guard tokens.count >= 3 else { continue }

      let hostPattern = String(tokens[0])
      let keyType = String(tokens[1])
      let keyBase64 = String(tokens[2])
      let comment = tokens.count > 3 ? tokens[3...].joined(separator: " ") : nil
      let isHashed = hostPattern.hasPrefix("|1|")

      do {
        let keyRecord = try SSHHostKeyProber.parseHostKeyLine(parseTarget, isCancelled: isCancelled)
        entries.append(
          KnownHostEntry(
            lineNumber: lineNumber,
            rawLine: trimmed,
            hostPattern: hostPattern,
            marker: marker,
            isHashed: isHashed,
            keyRecord: keyRecord
          )
        )
      } catch {
        let keyRecord = SSHHostKeyRecord(
          rawLine: trimmed,
          keyType: keyType,
          keyBase64: keyBase64,
          comment: comment,
          algorithm: keyType,
          bitLength: nil,
          fingerprintSHA256: "Unavailable",
          visualArt: nil
        )
        entries.append(
          KnownHostEntry(
            lineNumber: lineNumber,
            rawLine: trimmed,
            hostPattern: hostPattern,
            marker: marker,
            isHashed: isHashed,
            keyRecord: keyRecord
          )
        )
      }
    }

    return entries
  }

  /// Safely removes a recorded host key entry from the known_hosts file under POSIX file lock.
  func removeKnownHostEntry(
    _ entry: KnownHostEntry,
    isCancelled: @escaping @Sendable () -> Bool,
    audit: NativeSSHHostTrustService.AuditSink?
  ) throws {
    guard !isCancelled() else { throw SSHHostTrustError.staleChallenge }
    let filePath = knownHostsFileURL.path
    guard let lockFD = try lockKnownHosts(createIfMissing: false) else {
      throw SSHHostTrustError.knownHostsFileUnwritable(filePath)
    }
    defer { flock(lockFD, LOCK_UN); close(lockFD) }
    guard let fd = try openSecureKnownHostsFile(createIfMissing: false) else {
      throw SSHHostTrustError.knownHostsFileUnwritable(filePath)
    }
    defer { close(fd) }

    guard let contents = try? String(contentsOf: knownHostsFileURL, encoding: .utf8) else {
      throw SSHHostTrustError.knownHostsUnparseable("Cannot read \(filePath)")
    }

    let lines = contents.components(separatedBy: .newlines)
    var updatedLines: [String] = []
    var removed = false

    for (index, line) in lines.enumerated() {
      let trimmed = line.trimmingCharacters(in: .whitespaces)
      if (index + 1 == entry.lineNumber && trimmed == entry.rawLine) || (!removed && trimmed == entry.rawLine) {
        removed = true
        continue
      }
      updatedLines.append(line)
    }

    while let last = updatedLines.last, last.isEmpty {
      updatedLines.removeLast()
    }
    let newContent = updatedLines.isEmpty ? "" : updatedLines.joined(separator: "\n") + "\n"

    guard let data = newContent.data(using: .utf8) else {
      throw SSHHostTrustError.parsingFailed("Failed to encode updated known_hosts.")
    }

    try replaceKnownHosts(data)
    audit?("ssh.hostkey.removed", entry.hostPattern, .success, nil)
    RedactedLogger.shared.info("hostkey", "ssh.hostkey.removed success")
  }

  /// Rewrites the whole (already locked) known_hosts descriptor with `data`, truncating and syncing.
  private static func overwrite(fd: Int32, with data: Data, path: String) throws {
    guard lseek(fd, 0, SEEK_SET) >= 0 else {
      throw SSHHostTrustError.knownHostsFileUnwritable("Failed to rewind \(path)")
    }
    var offset = 0
    try data.withUnsafeBytes { ptr in
      guard let baseAddress = ptr.baseAddress else { return }
      while offset < ptr.count {
        let written = write(fd, baseAddress.advanced(by: offset), ptr.count - offset)
        if written > 0 {
          offset += written
        } else if written < 0 && errno == EINTR {
          continue
        } else {
          throw SSHHostTrustError.knownHostsFileUnwritable("Failed to write to \(path)")
        }
      }
    }
    guard ftruncate(fd, off_t(data.count)) == 0 else {
      throw SSHHostTrustError.knownHostsFileUnwritable("Failed to truncate \(path)")
    }
    guard fsync(fd) == 0 else {
      throw SSHHostTrustError.knownHostsFileUnwritable("Failed to sync \(path)")
    }
  }
}
