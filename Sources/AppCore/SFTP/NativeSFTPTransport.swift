import Darwin
import Foundation

// MARK: - Models

/// An entry representing a file or directory in a remote SFTP filesystem.
public struct SFTPFileEntry: Sendable, Equatable, Identifiable, Hashable {
  public var id: String { path }
  public let name: String
  public let path: String
  public let isDirectory: Bool
  public let isSymlink: Bool
  public let size: Int64
  public let permissions: String
  public let modificationDateString: String?
  public let symlinkTarget: String?

  public init(
    name: String,
    path: String,
    isDirectory: Bool,
    isSymlink: Bool,
    size: Int64,
    permissions: String,
    modificationDateString: String? = nil,
    symlinkTarget: String? = nil
  ) {
    self.name = name
    self.path = path
    self.isDirectory = isDirectory
    self.isSymlink = isSymlink
    self.size = size
    self.permissions = permissions
    self.modificationDateString = modificationDateString
    self.symlinkTarget = symlinkTarget
  }
}

/// Errors raised during SFTP operations.
public enum SFTPError: Error, AppCoreLocalizedError, Sendable, Equatable {
  case invalidPath(String)
  case permissionDenied(String)
  case fileNotFound(String)
  case collision(String)
  case remoteError(String)
  case connectionFailed(String)
  case cancelled
  case askpassUnavailable

  public func displayDescription(locale: Locale?) -> String? {
    switch self {
    case .invalidPath(let path):
      return AppCoreLocalization.format("Invalid remote path '%1$@'.", path, locale: locale)
    case .permissionDenied(let path):
      return AppCoreLocalization.format("Permission denied accessing '%1$@'.", path, locale: locale)
    case .fileNotFound(let path):
      return AppCoreLocalization.format("Remote path not found: '%1$@'.", path, locale: locale)
    case .collision(let path):
      return AppCoreLocalization.format("Destination file already exists: '%1$@'.", path, locale: locale)
    case .remoteError(let details):
      return AppCoreLocalization.format("SFTP remote error: %1$@", details, locale: locale)
    case .connectionFailed(let details):
      return AppCoreLocalization.format("SFTP connection failed: %1$@", details, locale: locale)
    case .cancelled:
      return AppCoreLocalization.string("Transfer was cancelled.", locale: locale)
    case .askpassUnavailable:
      return AppCoreLocalization.string("Keychain credential helper is unavailable.", locale: locale)
    }
  }
}

public enum SFTPTransferKind: String, Sendable, Equatable, CaseIterable {
  case upload = "Upload"
  case download = "Download"
}

public enum SFTPTransferStatus: Sendable, Equatable {
  case queued
  case running(progress: Double?)
  case completed
  case failed(String)
  case cancelled

  public var label: String {
    switch self {
    case .queued: "Queued"
    case .running(let progress): progress.map { "\(Int($0 * 100))%" } ?? "Running"
    case .completed: "Completed"
    case .failed(let err): "Failed: \(err)"
    case .cancelled: "Cancelled"
    }
  }
}

public struct SFTPTransferItem: Sendable, Equatable, Identifiable {
  public let id: UUID
  public let kind: SFTPTransferKind
  public let sourceDescription: String
  public let destinationDescription: String
  public var totalBytes: Int64
  public var isFolder = false
  public var filesDone = 0
  public var filesTotal = 0
  public var skippedSymlinks = 0
  public var transferredBytes: Int64
  public var status: SFTPTransferStatus
  public let startedAt: Date
  public var finishedAt: Date?

  public init(
    id: UUID = UUID(),
    kind: SFTPTransferKind,
    sourceDescription: String,
    destinationDescription: String,
    totalBytes: Int64,
    transferredBytes: Int64 = 0,
    status: SFTPTransferStatus = .queued,
    startedAt: Date = Date(),
    finishedAt: Date? = nil
  ) {
    self.id = id
    self.kind = kind
    self.sourceDescription = sourceDescription
    self.destinationDescription = destinationDescription
    self.totalBytes = totalBytes
    self.transferredBytes = transferredBytes
    self.status = status
    self.startedAt = startedAt
    self.finishedAt = finishedAt
  }
}

// MARK: - Native SFTP Client

/// Thread-safe client performing SFTP operations over OpenSSH.
public final class NativeSFTPClient: Sendable {
  public let configuration: NativeSSHConfiguration
  let uploadIdleTimeoutSeconds: TimeInterval

  public convenience init(configuration: NativeSSHConfiguration) throws {
    try self.init(configuration: configuration, uploadIdleTimeoutSeconds: 300)
  }

  init(configuration: NativeSSHConfiguration, uploadIdleTimeoutSeconds: TimeInterval) throws {
    try NativeSSHSession.validate(configuration: configuration)
    if configuration.proxyJump != nil {
      guard case .agent = configuration.authentication else {
        throw SFTPError.connectionFailed(AppCoreLocalization.string("ProxyJump requires SSH agent authentication."))
      }
    }
    self.configuration = configuration
    self.uploadIdleTimeoutSeconds = max(0.05, uploadIdleTimeoutSeconds)
  }

  // MARK: - Path Validation & Sanitization

  /// Validates and sanitizes a remote POSIX path:
  /// - Disallows NUL bytes, CR, LF
  /// - Strips redundant trailing slashes unless root
  public static func sanitizeRemotePath(_ path: String) throws -> String {
    guard !path.isEmpty else { throw SFTPError.invalidPath(path) }

    // Disallow NUL and newlines to prevent command injection in batch mode
    let disallowed = CharacterSet(charactersIn: "\0\r\n")
    guard path.rangeOfCharacter(from: disallowed) == nil else {
      throw SFTPError.invalidPath(path)
    }

    if path == "/" { return "/" }
    var cleaned = path
    while cleaned.hasSuffix("/") && cleaned.count > 1 {
      cleaned.removeLast()
    }
    return cleaned
  }

  public static func validateOctalPermissions(_ mode: String) throws -> String {
    let invalidControls = CharacterSet.controlCharacters.subtracting(CharacterSet(charactersIn: "\t"))
    let trimmed = mode.trimmingCharacters(in: .whitespaces)
    guard mode.rangeOfCharacter(from: invalidControls) == nil,
          (3...4).contains(trimmed.count),
          trimmed.utf8.allSatisfy({ (48...55).contains($0) }) else {
      throw SFTPError.remoteError("Invalid octal permissions.")
    }
    return trimmed
  }

  /// Quotes a path for sftp batch mode, where quotes also suppress glob expansion.
  static func quoteForBatch(_ path: String) -> String {
    let escaped = path.replacingOccurrences(of: "\\", with: "\\\\")
      .replacingOccurrences(of: "\"", with: "\\\"")
    return "\"\(escaped)\""
  }

  // MARK: - Command Building & Error Mapping (FR-011)

  static func deleteFileCommand(_ cleanPath: String) -> String { "rm \(quoteForBatch(cleanPath))" }
  static func deleteDirectoryCommand(_ cleanPath: String) -> String { "rmdir \(quoteForBatch(cleanPath))" }
  static func chmodCommand(mode: String, path cleanPath: String) -> String { "chmod \(mode) \(quoteForBatch(cleanPath))" }
  /// Maps sftp stderr to a typed error. `fallback` is used when stderr is empty/unrecognized.
  static func mapRemoteError(stderr: String, path: String, fallback: String) -> SFTPError {
    let err = stderr.trimmingCharacters(in: .whitespacesAndNewlines)
    if err.localizedCaseInsensitiveContains("Permission denied") {
      return .permissionDenied(path)
    } else if err.localizedCaseInsensitiveContains("No such file") || err.localizedCaseInsensitiveContains("not found") {
      return .fileNotFound(path)
    }
    return .remoteError(err.isEmpty ? fallback : err)
  }

  // MARK: - Directory Listing (FR-009 / US-011)

  static func listDirectoryBatchCommands(forQuotedPath quoted: String) -> [String] {
    [
      "cd \(quoted)",
      "ls -lna",
    ]
  }

  /// Lists entries in the specified remote directory.
  public func listDirectory(
    at remotePath: String,
    isCancelled: @escaping @Sendable () -> Bool = { false }
  ) throws -> [SFTPFileEntry] {
    let cleanPath = try Self.sanitizeRemotePath(remotePath)
    let quoted = Self.quoteForBatch(cleanPath)

    // Execute cd and ls -lna in batch mode so numeric UID/GID tokens never contain spaces
    let res = try executeBatchCommands(
      Self.listDirectoryBatchCommands(forQuotedPath: quoted),
      isCancelled: isCancelled
    )

    if res.exitCode != 0 {
      let err = res.stderr.trimmingCharacters(in: .whitespacesAndNewlines)
      // OpenSSH exits 255 when SSH fails before or during the SFTP session.
      if res.exitCode == 255 {
        throw SFTPError.connectionFailed(err.isEmpty ? "Exit code 255" : err)
      }
      if err.localizedCaseInsensitiveContains("Permission denied") {
        throw SFTPError.permissionDenied(cleanPath)
      } else if err.localizedCaseInsensitiveContains("No such file") || err.localizedCaseInsensitiveContains("not found") {
        throw SFTPError.fileNotFound(cleanPath)
      } else {
        throw SFTPError.remoteError(err.isEmpty ? "Exit code \(res.exitCode)" : err)
      }
    }

    guard let entries = SFTPListingParser.parseListing(res.stdout, inDirectory: cleanPath) else {
      throw SFTPError.remoteError(AppCoreLocalization.string("SFTP listing contains an invalid or unsupported filename."))
    }
    return entries
  }

  // MARK: - Directory Creation & Deletion (FR-011 / US-013)

  public func createDirectory(
    at remotePath: String,
    isCancelled: @escaping @Sendable () -> Bool = { false }
  ) throws {
    let cleanPath = try Self.sanitizeRemotePath(remotePath)
    let quoted = Self.quoteForBatch(cleanPath)

    let res = try executeBatchCommands(["mkdir \(quoted)"], isCancelled: isCancelled)
    if res.exitCode != 0 {
      let err = res.stderr.trimmingCharacters(in: .whitespacesAndNewlines)
      if err.localizedCaseInsensitiveContains("Permission denied") {
        throw SFTPError.permissionDenied(cleanPath)
      } else {
        throw SFTPError.remoteError(err.isEmpty ? "Failed to create directory." : err)
      }
    }
  }

  public func deleteFile(
    at remotePath: String,
    isCancelled: @escaping @Sendable () -> Bool = { false }
  ) throws {
    let cleanPath = try Self.sanitizeRemotePath(remotePath)
    let res = try executeBatchCommands([Self.deleteFileCommand(cleanPath)], isCancelled: isCancelled)
    if res.exitCode != 0 {
      throw Self.mapRemoteError(stderr: res.stderr, path: cleanPath, fallback: "Failed to delete file.")
    }
  }

  public func changePermissions(
    at remotePath: String,
    mode: String,
    isCancelled: @escaping @Sendable () -> Bool = { false }
  ) throws {
    let cleanPath = try Self.sanitizeRemotePath(remotePath)
    let cleanMode = try Self.validateOctalPermissions(mode)
    let res = try executeBatchCommands([Self.chmodCommand(mode: cleanMode, path: cleanPath)], isCancelled: isCancelled)
    if res.exitCode != 0 {
      throw Self.mapRemoteError(stderr: res.stderr, path: cleanPath, fallback: "Failed to change permissions.")
    }
  }

  public func deleteDirectory(
    at remotePath: String,
    isCancelled: @escaping @Sendable () -> Bool = { false }
  ) throws {
    let cleanPath = try Self.sanitizeRemotePath(remotePath)
    let res = try executeBatchCommands([Self.deleteDirectoryCommand(cleanPath)], isCancelled: isCancelled)
    if res.exitCode != 0 {
      throw Self.mapRemoteError(stderr: res.stderr, path: cleanPath, fallback: "Failed to delete directory.")
    }
  }

  /// Requests SFTP v3 no-replace rename. OpenSSH may use a racy server-side stat and rename
  /// for non-regular files or when the filesystem does not support hard links.
  public func rename(
    from oldPath: String,
    to newPath: String,
    isCancelled: @escaping @Sendable () -> Bool = { false }
  ) throws {
    let cleanOld = try Self.sanitizeRemotePath(oldPath)
    let cleanNew = try Self.sanitizeRemotePath(newPath)

    let request = try Self.renamePacket(from: cleanOld, to: cleanNew)
    let status = try withSFTPProcess(subsystem: true, verbose: false, isCancelled: isCancelled) {
      _, input, output, _ in
      try Self.exchangeRename(request, input: input, output: output, isCancelled: isCancelled)
    }
    try Self.checkRenameStatus(status, from: cleanOld, to: cleanNew) {
      // SFTP v3 uses generic FAILURE for collisions. This lookup only classifies a completed failure.
      let parent = (cleanNew as NSString).deletingLastPathComponent
      let name = (cleanNew as NSString).lastPathComponent
      let entries: [SFTPFileEntry]
      do {
        entries = try listDirectory(at: parent.isEmpty ? "." : parent, isCancelled: isCancelled)
      } catch SFTPError.cancelled {
        throw SFTPError.cancelled
      } catch {
        return false
      }
      return entries.contains { $0.name.utf8.elementsEqual(name.utf8) }
    }
  }

  /// Resolves a user-typed new name into a sibling path. Rejects empty names, separators, "." and "..".
  public static func renameTarget(for oldPath: String, newName: String) throws -> String {
    let name = newName.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !name.isEmpty, name != ".", name != "..", !name.contains("/") else {
      throw SFTPError.invalidPath(newName)
    }
    let cleanOld = try sanitizeRemotePath(oldPath)
    let parent = (cleanOld as NSString).deletingLastPathComponent
    let target = parent == "/" || parent.isEmpty ? "/\(name)" : "\(parent)/\(name)"
    return try sanitizeRemotePath(target)
  }

  /// Confirmation text that always names the exact remote target (FR-011).
  public static func deleteConfirmationMessage(for entry: SFTPFileEntry) -> String {
    "Are you sure you want to delete this \(entry.isDirectory ? "directory" : "file")?\n\nTarget path: '\(entry.path)'\nThis operation cannot be undone."
  }

  // MARK: - Safe Upload & Download (FR-010 / TC-010)

  struct FolderScan {
    var directories: [URL] = []
    var files: [(url: URL, size: Int64)] = []
    var totalBytes: Int64 = 0
    var skippedSymlinks = 0
  }

  static func scanUploadFolder(_ root: URL, isCancelled: () -> Bool) throws -> FolderScan {
    let keys: Set<URLResourceKey> = [.isSymbolicLinkKey, .isDirectoryKey, .isRegularFileKey, .fileSizeKey]
    let rootValues = try root.resourceValues(forKeys: keys)
    guard rootValues.isDirectory == true, rootValues.isSymbolicLink != true else {
      throw SFTPError.invalidPath(root.path)
    }
    var scan = FolderScan()
    var enumerationError: Error?
    guard let enumerator = FileManager.default.enumerator(at: root, includingPropertiesForKeys: Array(keys), options: [], errorHandler: { _, error in
      enumerationError = error
      return false
    }) else { throw SFTPError.fileNotFound(root.path) }
    while let url = enumerator.nextObject() as? URL {
      guard !isCancelled() else { throw SFTPError.cancelled }
      let values = try url.resourceValues(forKeys: keys)
      if values.isSymbolicLink == true {
        scan.skippedSymlinks += 1
      } else if url.lastPathComponent == ".DS_Store" {
        if values.isDirectory == true { enumerator.skipDescendants() }
      } else if values.isDirectory == true {
        scan.directories.append(url)
      } else if values.isRegularFile == true {
        let size = Int64(values.fileSize ?? 0)
        scan.files.append((url, size))
        scan.totalBytes += size
      }
    }
    if let enumerationError { throw enumerationError }
    return scan
  }

  public func uploadFolder(
    from localURL: URL, to remotePath: String,
    onProgress: @escaping @Sendable (Int, Int, Int64, Int64, Int) -> Void,
    isCancelled: @escaping @Sendable () -> Bool = { false }
  ) throws {
    let cleanRemote = try Self.sanitizeRemotePath(remotePath)
    let scan = try Self.scanUploadFolder(localURL, isCancelled: isCancelled)
    let parent = (cleanRemote as NSString).deletingLastPathComponent
    let name = (cleanRemote as NSString).lastPathComponent
    if try listDirectory(at: parent, isCancelled: isCancelled).contains(where: { $0.name == name }) {
      throw SFTPError.collision(cleanRemote)
    }
    guard !isCancelled() else { throw SFTPError.cancelled }
    try createDirectory(at: cleanRemote, isCancelled: isCancelled)
    let prefix = localURL.standardizedFileURL.path + "/"
    func remote(_ url: URL) throws -> String {
      let path = url.standardizedFileURL.path
      guard path.hasPrefix(prefix) else { throw SFTPError.invalidPath(path) }
      return try Self.sanitizeRemotePath(cleanRemote + "/" + path.dropFirst(prefix.count))
    }
    var done = 0
    var bytes: Int64 = 0
    var skipped = scan.skippedSymlinks
    onProgress(done, scan.files.count, bytes, scan.totalBytes, skipped)
    for directory in scan.directories {
      guard !isCancelled() else { throw SFTPError.cancelled }
      let values = try directory.resourceValues(forKeys: [.isSymbolicLinkKey, .isDirectoryKey])
      guard values.isSymbolicLink != true, values.isDirectory == true else { throw SFTPError.invalidPath(directory.path) }
      try createDirectory(at: remote(directory), isCancelled: isCancelled)
    }
    for file in scan.files {
      guard !isCancelled() else { throw SFTPError.cancelled }
      // shortcut: path-based re-check leaves a small TOCTOU window; upgrade to fd-based staging if the threat model changes.
      var ancestor = (file.url.standardizedFileURL.path as NSString).deletingLastPathComponent
      while ancestor.hasPrefix(prefix) {
        let values = try URL(fileURLWithPath: ancestor).resourceValues(forKeys: [.isSymbolicLinkKey, .isDirectoryKey])
        guard values.isSymbolicLink != true, values.isDirectory == true else { throw SFTPError.invalidPath(ancestor) }
        ancestor = (ancestor as NSString).deletingLastPathComponent
      }
      guard ancestor == localURL.standardizedFileURL.path else { throw SFTPError.invalidPath(ancestor) }
      let values = try URL(fileURLWithPath: file.url.path).resourceValues(forKeys: [.isSymbolicLinkKey, .isRegularFileKey])
      if values.isSymbolicLink == true {
        skipped += 1
        onProgress(done, scan.files.count, bytes, scan.totalBytes, skipped)
        continue
      }
      guard values.isRegularFile == true else { throw SFTPError.invalidPath(file.url.path) }
      let completedBytes = bytes
      let completedFiles = done
      let skippedCount = skipped
      try uploadFile(from: file.url, to: remote(file.url), overwrite: false, onProgress: { current, _ in
        onProgress(completedFiles, scan.files.count, completedBytes + current, scan.totalBytes, skippedCount)
      }, isCancelled: isCancelled)
      bytes += file.size
      done += 1
      onProgress(done, scan.files.count, bytes, scan.totalBytes, skipped)
    }
  }

  /// Safe upload strategy:
  /// 1. Verifies local file exists and is readable.
  /// 2. If not `overwrite`, checks whether destination exists; if so, throws `SFTPError.collision`.
  /// 3. Uploads to `.mrw-part-[uuid]` temporary staging path.
  /// 4. Atomically links the staged file when overwrite is disallowed; otherwise renames it.
  /// 5. On cancellation or failure, removes temporary staging file; target is never corrupted.
  public func uploadFile(
    from localURL: URL,
    to remotePath: String,
    overwrite: Bool,
    onProgress: @escaping @Sendable (Int64, Int64) -> Void = { _, _ in },
    isCancelled: @escaping @Sendable () -> Bool = { false }
  ) throws {
    guard !isCancelled() else { throw SFTPError.cancelled }
    guard FileManager.default.fileExists(atPath: localURL.path) else {
      throw SFTPError.fileNotFound(localURL.path)
    }

    let cleanRemote = try Self.sanitizeRemotePath(remotePath)
    let parentDir = (cleanRemote as NSString).deletingLastPathComponent
    let fileName = (cleanRemote as NSString).lastPathComponent

    // Collision check
    if !overwrite {
      let existing = try listDirectory(at: parentDir, isCancelled: isCancelled)
      if existing.contains(where: { $0.name == fileName }) {
        throw SFTPError.collision(cleanRemote)
      }
    }

    let stagingPath = "\(cleanRemote).mrw-part-\(UUID().uuidString)"
    let quotedLocal = Self.quoteForBatch(localURL.path)
    let quotedStaging = Self.quoteForBatch(stagingPath)
    let quotedTarget = Self.quoteForBatch(cleanRemote)

    onProgress(0, 0)
    do {
      let res = try executeBatchCommands(
        ["put \(quotedLocal) \(quotedStaging)"],
        timeoutSeconds: uploadIdleTimeoutSeconds,
        trackUploadAckProgress: true,
        onProgress: { onProgress($0, 0) },
        isCancelled: isCancelled
      )
      if res.exitCode != 0 {
        let err = res.stderr.trimmingCharacters(in: .whitespacesAndNewlines)
        throw SFTPError.remoteError(err.isEmpty ? "Upload failed." : err)
      }
      guard !isCancelled() else { throw SFTPError.cancelled }
      // Hard-link creation fails if the destination exists; unsupported servers fail closed.
      let commitCommand = overwrite ? "rename" : "ln"
      let commit = try executeBatchCommands(["\(commitCommand) \(quotedStaging) \(quotedTarget)"],
        isCancelled: isCancelled)
      guard commit.exitCode == 0 else {
        let err = commit.stderr.trimmingCharacters(in: .whitespacesAndNewlines)
        if overwrite { throw SFTPError.remoteError(err.isEmpty ? "Upload failed." : err) }
        throw Self.noReplaceUploadError(stderr: err, path: cleanRemote) {
          try listDirectory(at: parentDir, isCancelled: isCancelled)
            .contains { $0.name.utf8.elementsEqual(fileName.utf8) }
        }
      }
      if !overwrite { _ = try? executeBatchCommands(["-rm \(quotedStaging)"], timeoutSeconds: 2) }
    } catch {
      // Clean up staging file on cancellation or failure
      _ = try? executeBatchCommands(["-rm \(quotedStaging)"], timeoutSeconds: 2)
      throw error
    }
  }

  static func noReplaceUploadError(
    stderr: String, path: String, destinationExists: () throws -> Bool
  ) -> SFTPError {
    do {
      if try destinationExists() { return .collision(path) }
    } catch SFTPError.cancelled {
      return .cancelled
    } catch {
      // Preserve the commit error if the destination cannot be checked.
    }
    return .remoteError(
      "Upload could not safely create the destination; it may already exist or the server may not support hard links. \(stderr)")
  }

  /// Safe download strategy:
  /// 1. Determines local destination.
  /// 2. If not `overwrite` and local destination exists, throws `SFTPError.collision`.
  /// 3. Downloads to temporary `.mrw-part-[uuid]` in destination folder.
  /// 4. On success, moves/replaces temporary file to final target.
  /// 5. On cancellation or failure, removes temporary file; target is never corrupted.
  public func downloadFile(
    from remotePath: String,
    to localDirectoryURL: URL,
    filename: String,
    overwrite: Bool,
    onProgress: @escaping @Sendable (Int64, Int64) -> Void = { _, _ in },
    isCancelled: @escaping @Sendable () -> Bool = { false }
  ) throws -> URL {
    let cleanRemote = try Self.sanitizeRemotePath(remotePath)
    guard !filename.isEmpty, filename != ".", filename != "..",
          filename.rangeOfCharacter(from: CharacterSet(charactersIn: "/\0\r\n")) == nil else {
      throw SFTPError.invalidPath(filename)
    }
    let finalLocalURL = localDirectoryURL.appendingPathComponent(filename)

    if !overwrite && FileManager.default.fileExists(atPath: finalLocalURL.path) {
      throw SFTPError.collision(finalLocalURL.path)
    }

    let tempLocalURL = localDirectoryURL.appendingPathComponent("\(filename).mrw-part-\(UUID().uuidString)")
    let quotedRemote = Self.quoteForBatch(cleanRemote)
    let quotedTempLocal = Self.quoteForBatch(tempLocalURL.path)

    do {
      let res = try executeBatchCommands([
        "get \(quotedRemote) \(quotedTempLocal)"
      ], timeoutSeconds: 300, progressFile: tempLocalURL,
        onProgress: { onProgress($0, 0) }, isCancelled: isCancelled)

      if res.exitCode != 0 {
        try? FileManager.default.removeItem(at: tempLocalURL)
        throw Self.mapRemoteError(stderr: res.stderr, path: cleanRemote, fallback: "Download failed.")
      }

      guard !isCancelled() else { throw SFTPError.cancelled }
      try Self.commitDownloadedFile(tempLocalURL, to: finalLocalURL, overwrite: overwrite)

      let downloadedSize = (try? FileManager.default.attributesOfItem(atPath: finalLocalURL.path)[.size] as? Int64) ?? 0
      onProgress(downloadedSize, downloadedSize)
      return finalLocalURL
    } catch {
      try? FileManager.default.removeItem(at: tempLocalURL)
      throw error
    }
  }
  static func commitDownloadedFile(_ staging: URL, to destination: URL, overwrite: Bool) throws {
    if overwrite {
      if FileManager.default.fileExists(atPath: destination.path) {
        _ = try FileManager.default.replaceItemAt(destination, withItemAt: staging)
      } else {
        try FileManager.default.moveItem(at: staging, to: destination)
      }
      return
    }
    if renamex_np(staging.path, destination.path, UInt32(RENAME_EXCL)) != 0 {
      let code = errno
      if code == EEXIST { throw SFTPError.collision(destination.path) }
      throw POSIXError(POSIXErrorCode(rawValue: code) ?? .EIO)
    }
  }

}
