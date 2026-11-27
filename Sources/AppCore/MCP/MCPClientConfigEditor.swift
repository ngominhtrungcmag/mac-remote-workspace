import CryptoKit
import Darwin
import Foundation

public enum MCPClientConfigEditor {
  public enum Status: Equatable, Sendable {
    case notDetected, detected, installed, outdated(path: String), manual, unreadable(String)
  }

  public struct FileSnapshot: Equatable, Sendable {
    public let exists: Bool
    public let device: UInt64?
    public let inode: UInt64?
    public let mtimeSeconds: Int64?
    public let mtimeNanoseconds: Int64?
    public let sha256Hex: String?

    fileprivate init(info: stat? = nil, data: Data = Data()) {
      exists = info != nil
      device = info.map { UInt64(truncatingIfNeeded: $0.st_dev) }
      inode = info.map { UInt64($0.st_ino) }
      mtimeSeconds = info.map { Int64($0.st_mtimespec.tv_sec) }
      mtimeNanoseconds = info.map { Int64($0.st_mtimespec.tv_nsec) }
      sha256Hex = info.map { _ in
        SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
      }
    }
  }

  public enum EditorError: Error, LocalizedError, Equatable, Sendable {
    case hasComments(path: String)
    case notAnObject(path: String)
    case manualOnly
    case symlinkRejected(path: String)
    case staleFile(path: String)
    case fileLocked(path: String)
    case unsafeBackupPath(path: String)
    case ioError(String)

    public var errorDescription: String? {
      switch self {
      case .hasComments(let path): "Edit \(path) manually to preserve comments and trailing commas."
      case .notAnObject(let path): "Expected a JSON object in \(path)."
      case .manualOnly: "Copy the configuration into the client’s settings."
      case .symlinkRejected(let path): "Symbolic links are unsupported at \(path)."
      case .staleFile(let path): "\(path) changed. Review the current configuration and try again."
      case .fileLocked(let path): "\(path) is locked by another editor."
      case .unsafeBackupPath(let path): "The backup path is unsafe at \(path)."
      case .ioError(let message): message
      }
    }
  }

  private static let serverName = MCPAgentClient.serverName

  public static func snippet(for client: MCPAgentClient, command: String) -> String {
    switch client.config {
    case .json(_, _, .claudeCode):
      claudeCodeCLICommand(command: command)
    case .json(_, let keys, let style):
      jsonSnippet(keys: keys, style: style, command: command)
    case .toml:
      tomlSnippet(command: command)
    case .ownedFile:
      continueYAML(command: command)
    case .manual(.json, _):
      jsonSnippet(command: command)
    case .manual(.yamlGoose, _):
      """
      extensions:
        \(serverName):
          name: Mac Remote Workspace
          type: stdio
          cmd: \(MCPJSONValue.string(command).compactText)
          args: []
          enabled: true
          timeout: 300

      """
    }
  }

  public static func jsonSnippet(command: String) -> String {
    jsonSnippet(keys: ["mcpServers"], style: .standard, command: command)
  }

  public static func tomlSnippet(command: String) -> String {
    "[mcp_servers.\(serverName)]\ncommand = \(MCPJSONValue.string(command).compactText)\nargs = []\n"
  }

  public static func claudeCodeCLICommand(command: String) -> String {
    let quoted = command.replacingOccurrences(of: "'", with: "'\\''")
    return "claude mcp add --scope user \(serverName) -- '\(quoted)'"
  }

  public static func continueYAML(command: String) -> String {
    """
    name: Mac Remote Workspace
    version: 1.0.0
    schema: v1
    mcpServers:
      - name: Mac Remote Workspace
        command: \(MCPJSONValue.string(command).compactText)
        args: []

    """
  }

  public static func status(
    of client: MCPAgentClient, command: String, homeDirectory: String = NSHomeDirectory()
  ) -> Status {
    let detected = client.isDetected(homeDirectory: homeDirectory)
    guard let path = client.configPath(homeDirectory: homeDirectory) else {
      return detected ? .manual : .notDetected
    }
    do {
      guard let file = try read(path) else { return detected ? .detected : .notDetected }
      let configured: String?
      switch client.config {
      case .json(_, let keys, _):
        var node: MCPJSONValue? = try jsonRoot(file.data, path: path, editing: false)
        for key in keys {
          if let node, node.objectValue == nil { throw EditorError.notAnObject(path: path) }
          node = node?[key]
        }
        if let node, node.objectValue == nil { throw EditorError.notAnObject(path: path) }
        let value = node?[serverName]?["command"]
        configured =
          value?.stringValue ?? value?.arrayValue?.first?.stringValue ?? value?["path"]?.stringValue
      case .toml:
        configured = try tomlSections(utf8(file.data, path: path), path: path).command
      case .ownedFile:
        let lines = try utf8(file.data, path: path).split(whereSeparator: \.isNewline)
        configured = lines.lazy.compactMap { assignment(String($0), separator: ":") }.first
        if configured == nil {
          throw EditorError.ioError("Invalid Continue configuration at \(path).")
        }
      case .manual:
        return .manual
      }
      guard let configured else { return .detected }
      return configured == command ? .installed : .outdated(path: configured)
    } catch {
      return .unreadable(error.localizedDescription)
    }
  }

  public static func captureSnapshot(
    for client: MCPAgentClient, homeDirectory: String = NSHomeDirectory()
  ) throws -> FileSnapshot {
    guard let path = client.configPath(homeDirectory: homeDirectory) else {
      throw EditorError.manualOnly
    }
    guard let file = try read(path) else { return FileSnapshot() }
    return FileSnapshot(info: file.info, data: file.data)
  }

  public static func install(
    _ client: MCPAgentClient, command: String, expectedSnapshot: FileSnapshot,
    homeDirectory: String = NSHomeDirectory(), beforeRenameHook: (() -> Void)? = nil
  ) throws {
    guard !command.isEmpty, !command.utf8.contains(0) else {
      throw EditorError.ioError("The MCP helper command is invalid.")
    }
    try edit(
      client, command: command, expectedSnapshot: expectedSnapshot,
      homeDirectory: homeDirectory, beforeRenameHook: beforeRenameHook)
  }

  public static func uninstall(
    _ client: MCPAgentClient, expectedSnapshot: FileSnapshot,
    homeDirectory: String = NSHomeDirectory(), beforeRenameHook: (() -> Void)? = nil
  ) throws {
    try edit(
      client, command: nil, expectedSnapshot: expectedSnapshot,
      homeDirectory: homeDirectory, beforeRenameHook: beforeRenameHook)
  }

  private static func edit(
    _ client: MCPAgentClient, command: String?, expectedSnapshot: FileSnapshot,
    homeDirectory: String, beforeRenameHook: (() -> Void)?
  ) throws {
    guard let path = client.configPath(homeDirectory: homeDirectory) else {
      throw EditorError.manualOnly
    }
    let parent = (path as NSString).deletingLastPathComponent
    let name = (path as NSString).lastPathComponent
    guard
      let directory = try openDirectory(parent, create: command != nil && !expectedSnapshot.exists)
    else {
      if expectedSnapshot.exists { throw EditorError.staleFile(path: path) }
      return
    }
    defer { close(directory) }

    let live = try entryInfo(in: directory, name: name)
    if isSymlink(live) { throw EditorError.symlinkRejected(path: path) }
    guard (live != nil) == expectedSnapshot.exists else { throw EditorError.staleFile(path: path) }
    if let live, live.st_mode & S_IFMT != S_IFREG { throw EditorError.staleFile(path: path) }
    let fd = try live.map { _ in try openFile(in: directory, name: name, path: path) }
    defer { if let fd { close(fd) } }

    let original: (info: stat, data: Data)?
    if let fd {
      guard flock(fd, LOCK_EX | LOCK_NB) == 0 else {
        if errno == EWOULDBLOCK { throw EditorError.fileLocked(path: path) }
        throw io("Lock", path)
      }
      let locked = try descriptorInfo(fd, path: path)
      try verify(directory: directory, parent: parent, name: name, path: path, expected: locked)
      let file = try readFile(fd, path: path)
      guard FileSnapshot(info: file.info, data: file.data) == expectedSnapshot else {
        throw EditorError.staleFile(path: path)
      }
      original = file
    } else {
      guard expectedSnapshot == FileSnapshot() else { throw EditorError.staleFile(path: path) }
      if command == nil { return }
      original = nil
    }

    let output = try transform(original?.data, config: client.config, command: command, path: path)
    if output == original?.data { return }
    let backupName = name + ".mrw-backup"
    if original != nil {
      try verifyBackup(in: directory, name: backupName, path: path + ".mrw-backup")
    }
    let temp = try output.map {
      try stage(
        $0, in: directory, mode: original.map { $0.info.st_mode & 0o7777 } ?? 0o600, path: path)
    }
    defer { if let temp { unlinkat(directory, temp, 0) } }

    beforeRenameHook?()
    try verify(
      directory: directory, parent: parent, name: name, path: path, expected: original?.info)
    if let original, let fd {
      let backupPath = path + ".mrw-backup"
      let backupTemp = try stage(original.data, in: directory, mode: 0o600, path: backupPath)
      defer { unlinkat(directory, backupTemp, 0) }
      let latest = try readFile(fd, path: path)
      guard FileSnapshot(info: latest.info, data: latest.data) == expectedSnapshot else {
        throw EditorError.staleFile(path: path)
      }
      try verify(
        directory: directory, parent: parent, name: name, path: path, expected: original.info)
      try verifyBackup(in: directory, name: backupName, path: backupPath)
      guard renameat(directory, backupTemp, directory, backupName) == 0 else {
        throw io("Replace backup", backupPath)
      }
      try verifyBackup(in: directory, name: backupName, path: backupPath, requirePrivateMode: true)
    }

    // flock coordinates cooperating writers. Darwin has no compare-inode-and-rename operation.
    try verify(
      directory: directory, parent: parent, name: name, path: path, expected: original?.info)
    if let temp {
      let result =
        original == nil
        ? renameatx_np(directory, temp, directory, name, UInt32(RENAME_EXCL))
        : renameat(directory, temp, directory, name)
      if result != 0 {
        if original == nil && errno == EEXIST { throw EditorError.staleFile(path: path) }
        throw io("Replace", path)
      }
    } else if unlinkat(directory, name, 0) != 0 {
      throw io("Remove", path)
    }
  }

  private static func openDirectory(_ path: String, create: Bool) throws -> Int32? {
    let components = path.split(separator: "/")
    guard path.hasPrefix("/"), !path.utf8.contains(0),
      components.allSatisfy({ $0 != "." && $0 != ".." })
    else { throw EditorError.ioError("Invalid configuration directory at \(path).") }
    let flags = O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC
    var current = open("/", flags)
    guard current >= 0 else { throw io("Open directory", "/") }
    do {
      var prefix = ""
      for component in components {
        let name = String(component)
        prefix += "/" + name
        if isSymlink(try entryInfo(in: current, name: name)) {
          throw EditorError.symlinkRejected(path: prefix)
        }
        var next = openat(current, name, flags)
        if next < 0 && errno == ENOENT && create {
          if mkdirat(current, name, 0o700) != 0 && errno != EEXIST {
            throw io("Create directory", prefix)
          }
          next = openat(current, name, flags)
        }
        if next < 0 {
          if errno == ENOENT {
            close(current)
            return nil
          }
          if try errno == ELOOP || isSymlink(entryInfo(in: current, name: name)) {
            throw EditorError.symlinkRejected(path: prefix)
          }
          throw io("Open directory", prefix)
        }
        close(current)
        current = next
      }
      return current
    } catch {
      close(current)
      throw error
    }
  }

  // Equivalent to lstat, anchored to the directory opened without following symlinks.
  private static func entryInfo(in directory: Int32, name: String) throws -> stat? {
    var info = stat()
    if fstatat(directory, name, &info, AT_SYMLINK_NOFOLLOW) == 0 { return info }
    if errno == ENOENT { return nil }
    throw io("Inspect", name)
  }

  private static func descriptorInfo(_ fd: Int32, path: String) throws -> stat {
    var info = stat()
    guard fstat(fd, &info) == 0 else { throw io("Inspect", path) }
    return info
  }

  private static func isSymlink(_ info: stat?) -> Bool {
    info.map { $0.st_mode & S_IFMT == S_IFLNK } ?? false
  }

  private static func sameFile(_ first: stat?, _ second: stat?) -> Bool {
    first?.st_dev == second?.st_dev && first?.st_ino == second?.st_ino
  }

  private static func verify(
    directory: Int32, parent: String, name: String, path: String, expected: stat?
  ) throws {
    guard let currentDirectory = try openDirectory(parent, create: false) else {
      throw EditorError.staleFile(path: path)
    }
    defer { close(currentDirectory) }
    let live = try entryInfo(in: directory, name: name)
    guard
      try sameFile(
        descriptorInfo(directory, path: parent), descriptorInfo(currentDirectory, path: parent)),
      sameFile(live, expected), live.map({ $0.st_mode & S_IFMT == S_IFREG }) ?? true
    else {
      throw EditorError.staleFile(path: path)
    }
  }

  private static func openFile(in directory: Int32, name: String, path: String) throws -> Int32 {
    let fd = openat(directory, name, O_RDONLY | O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK)
    if fd >= 0 { return fd }
    if errno == ELOOP { throw EditorError.symlinkRejected(path: path) }
    if errno == ENOENT { throw EditorError.staleFile(path: path) }
    throw io("Open", path)
  }

  private static func read(_ path: String) throws -> (info: stat, data: Data)? {
    let parent = (path as NSString).deletingLastPathComponent
    let name = (path as NSString).lastPathComponent
    guard let directory = try openDirectory(parent, create: false) else { return nil }
    defer { close(directory) }
    guard let live = try entryInfo(in: directory, name: name) else { return nil }
    if isSymlink(live) { throw EditorError.symlinkRejected(path: path) }
    guard live.st_mode & S_IFMT == S_IFREG else {
      throw EditorError.ioError("Expected a regular file at \(path).")
    }
    let fd = try openFile(in: directory, name: name, path: path)
    defer { close(fd) }
    let file = try readFile(fd, path: path)
    try verify(directory: directory, parent: parent, name: name, path: path, expected: file.info)
    return file
  }

  private static func readFile(_ fd: Int32, path: String) throws -> (info: stat, data: Data) {
    let info = try descriptorInfo(fd, path: path)
    guard info.st_mode & S_IFMT == S_IFREG else {
      throw EditorError.ioError("Expected a regular file at \(path).")
    }
    // shortcut: configs above 16 MiB require manual edits until parsing can stream.
    let limit = 16 * 1024 * 1024
    let handle = FileHandle(fileDescriptor: fd, closeOnDealloc: false)
    let data: Data
    do {
      try handle.seek(toOffset: 0)
      data = try handle.read(upToCount: limit + 1) ?? Data()
    } catch {
      throw EditorError.ioError("Could not read \(path).")
    }
    guard data.count <= limit else {
      throw EditorError.ioError("Configuration exceeds 16 MiB at \(path).")
    }
    let after = try descriptorInfo(fd, path: path)
    guard info.st_size == after.st_size,
      info.st_mtimespec.tv_sec == after.st_mtimespec.tv_sec,
      info.st_mtimespec.tv_nsec == after.st_mtimespec.tv_nsec,
      info.st_ctimespec.tv_sec == after.st_ctimespec.tv_sec,
      info.st_ctimespec.tv_nsec == after.st_ctimespec.tv_nsec
    else {
      throw EditorError.staleFile(path: path)
    }
    return (after, data)
  }

  private static func stage(_ data: Data, in directory: Int32, mode: mode_t, path: String) throws
    -> String
  {
    let name = ".mrw-\(UUID().uuidString)"
    let fd = openat(directory, name, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0o600)
    guard fd >= 0 else { throw io("Create temporary file for", path) }
    do {
      try FileHandle(fileDescriptor: fd, closeOnDealloc: false).write(contentsOf: data)
      guard fchmod(fd, mode) == 0, fsync(fd) == 0 else {
        throw io("Prepare temporary file for", path)
      }
    } catch {
      close(fd)
      unlinkat(directory, name, 0)
      throw EditorError.ioError("Could not prepare temporary file for \(path).")
    }
    guard close(fd) == 0 else {
      unlinkat(directory, name, 0)
      throw io("Close temporary file for", path)
    }
    return name
  }

  private static func verifyBackup(
    in directory: Int32, name: String, path: String, requirePrivateMode: Bool = false
  ) throws {
    let info = try entryInfo(in: directory, name: name)
    if info == nil && !requirePrivateMode { return }
    guard let info, info.st_mode & S_IFMT == S_IFREG, info.st_uid == getuid(),
      !requirePrivateMode || info.st_mode & 0o7777 == 0o600
    else {
      throw EditorError.unsafeBackupPath(path: path)
    }
  }

  private static func io(_ action: String, _ path: String) -> EditorError {
    let code = errno
    return .ioError("\(action) \(path) failed (errno \(code)).")
  }

  private static func entry(style: MCPAgentClient.EntryStyle, command: String) -> MCPJSONValue {
    let executable = MCPJSONValue.string(command)
    switch style {
    case .standard: return ["command": executable, "args": []]
    case .claudeCode: return ["type": "stdio", "command": executable, "args": [], "env": [:]]
    case .vscode: return ["type": "stdio", "command": executable, "args": []]
    case .zed: return ["source": "custom", "command": executable, "args": [], "env": [:]]
    case .opencode: return ["type": "local", "command": .array([executable]), "enabled": true]
    }
  }

  private static func jsonSnippet(keys: [String], style: MCPAgentClient.EntryStyle, command: String)
    -> String
  {
    let server: MCPJSONValue = .object([
      .init(key: serverName, value: entry(style: style, command: command))
    ])
    return keys.reversed().reduce(server) { node, key in
      .object([.init(key: key, value: node)])
    }.prettyText
  }

  private static func jsonRoot(_ data: Data, path: String, editing: Bool) throws -> MCPJSONValue {
    let parsed: MCPJSONValue.Parsed
    do {
      parsed = try MCPJSONValue.parse(data, allowJSONC: true, rejectDuplicateKeys: false)
    } catch {
      throw EditorError.ioError("Invalid JSON at \(path).")
    }
    if editing && parsed.usesJSONCExtensions { throw EditorError.hasComments(path: path) }
    guard parsed.value.objectValue != nil else { throw EditorError.notAnObject(path: path) }
    return parsed.value
  }

  private static func updating(
    _ node: MCPJSONValue, keys: ArraySlice<String>, value: MCPJSONValue?, path: String
  ) throws -> MCPJSONValue {
    guard let members = node.objectValue else { throw EditorError.notAnObject(path: path) }
    let key = keys.first ?? serverName
    let matches = members.filter { $0.key == key }
    guard matches.count <= 1 else { throw EditorError.ioError("Ambiguous JSON key at \(path).") }
    guard let first = keys.first else {
      return value.map { node.setting(serverName, to: $0) } ?? node.removing(serverName)
    }
    guard let child = matches.first?.value ?? (value == nil ? nil : .object([])) else {
      return node
    }
    return try node.setting(
      first, to: updating(child, keys: keys.dropFirst(), value: value, path: path))
  }

  private static func transform(
    _ original: Data?, config: MCPAgentClient.Config, command: String?, path: String
  ) throws -> Data? {
    switch config {
    case .json(_, let keys, let style):
      let root = try original.map { try jsonRoot($0, path: path, editing: true) } ?? .object([])
      let value = command.map { entry(style: style, command: $0) }
      let updated = try updating(root, keys: keys[...], value: value, path: path)
      return updated == root && original != nil ? original : Data(updated.prettyText.utf8)
    case .toml:
      let text = try original.map { try utf8($0, path: path) } ?? ""
      let sections = try tomlSections(text, path: path, installing: command)
      var output = sections.withoutServer
      if let command, !sections.inline {
        if !output.isEmpty && output.last?.isNewline != true { output += "\n" }
        output += tomlSnippet(command: command)
      }
      return Data(output.utf8)
    case .ownedFile:
      return command.map { Data(continueYAML(command: $0).utf8) }
    case .manual:
      throw EditorError.manualOnly
    }
  }

  private static func utf8(_ data: Data, path: String) throws -> String {
    guard let text = String(data: data, encoding: .utf8) else {
      throw EditorError.ioError("Invalid UTF-8 at \(path).")
    }
    return text
  }

  private static func assignment(_ line: String, separator: Character) -> String? {
    let parts = line.split(separator: separator, maxSplits: 1)
    guard parts.count == 2, parts[0].trimmingCharacters(in: .whitespaces) == "command" else {
      return nil
    }
    return commandLiteral(parts[1])
  }

  private static func commandLiteral(_ value: Substring) -> String? {
    let literal = value.trimmingCharacters(in: .whitespacesAndNewlines)
    if literal.first == "'", let end = literal.dropFirst().firstIndex(of: "'") {
      return String(literal[literal.index(after: literal.startIndex)..<end])
    }
    if let range = literal.range(of: #"^"(?:\\.|[^"\\])*""#, options: .regularExpression),
      let parsed = try? MCPJSONValue.parse(Data(literal[range].utf8))
    {
      return parsed.value.stringValue
    }
    return nil
  }

  private static var tomlString: Regex<Substring> {
    #/"(?:\\(?:["\\btnfr]|u[0-9a-fA-F]{4}|U[0-9a-fA-F]{8})|[^"\\\x00-\x08\x0a-\x1f\x7f])*"|'[^'\x00-\x08\x0a-\x1f\x7f]*'/#
  }

  private static func tomlStringValue(_ literal: Substring) -> String? {
    let body = literal.dropFirst().dropLast()
    if literal.first == "'" { return String(body) }
    var value = ""
    var cursor = body.startIndex
    for match in body.matches(of: #/\\(?:u([0-9a-fA-F]{4})|U([0-9a-fA-F]{8})|.)/#) {
      value += body[cursor..<match.range.lowerBound]
      if let hex = match.output.1 ?? match.output.2 {
        guard let code = UInt32(hex, radix: 16),
          let scalar = Unicode.Scalar(code)
        else { return nil }
        value.unicodeScalars.append(scalar)
      } else {
        guard let decoded = commandLiteral("\"" + match.output.0 + "\"") else { return nil }
        value += decoded
      }
      cursor = match.range.upperBound
    }
    return value + body[cursor...]
  }

  private static func readTOMLKeyPath(_ rest: inout Substring) -> [String]? {
    var key: [String] = []
    repeat {
      rest = rest.drop(while: { $0 == " " || $0 == "\t" })
      if let match = rest.prefixMatch(of: tomlString) {
        guard let component = tomlStringValue(match.output) else { return nil }
        key.append(component)
        rest = rest[match.range.upperBound...]
      } else if let match = rest.prefixMatch(of: #/[A-Za-z0-9_-]+/#) {
        key.append(String(match.output))
        rest = rest[match.range.upperBound...]
      } else {
        return nil
      }
      rest = rest.drop(while: { $0 == " " || $0 == "\t" })
      if rest.first != "." { return key }
      rest = rest.dropFirst()
    } while true
  }

  private static func inlineServers(
    _ line: Substring, installing command: String?, error: EditorError
  ) throws -> (value: String, command: String?) {
    let scalar =
      #/true|false|0x[0-9a-fA-F](?:_?[0-9a-fA-F])*|0o[0-7](?:_?[0-7])*|0b[01](?:_?[01])*|[+-]?(?:inf|nan|(?:0|[1-9](?:_?[0-9])*)(?:\.[0-9](?:_?[0-9])*)?(?:[eE][+-]?[0-9](?:_?[0-9])*)?)/#
    var rest = line

    func skipSpaces() {
      rest = rest.drop(while: { $0 == " " || $0 == "\t" })
    }

    func take(_ character: Character) -> Bool {
      skipSpaces()
      guard rest.first == character else { return false }
      rest = rest.dropFirst()
      return true
    }

    func readString(_ literal: Substring) throws -> String {
      guard let value = tomlStringValue(literal) else { throw error }
      return value
    }

    // shortcut: edits single-line inline tables with common MCP values,
    // use a lossless TOML parser if additional TOML syntax needs automatic editing.
    func readValue(depth: Int) throws {
      guard depth < 64 else { throw error }
      skipSpaces()
      if rest.first == "{" {
        _ = try readTable(depth: depth + 1)
      } else if take("[") {
        while !take("]") {
          try readValue(depth: depth + 1)
          if !take(",") {
            guard take("]") else { throw error }
            break
          }
        }
      } else if let match = rest.prefixMatch(of: tomlString) {
        _ = try readString(match.output)
        rest = rest[match.range.upperBound...]
      } else if let match = rest.prefixMatch(of: scalar) {
        rest = rest[match.range.upperBound...]
      } else {
        throw error
      }
    }

    func readTable(depth: Int) throws -> [(key: [String], entry: Substring, value: Substring)] {
      guard take("{") else { throw error }
      if take("}") { return [] }
      var keys: Set<[String]> = []
      var implicitTables: Set<[String]> = []
      var entries: [(key: [String], entry: Substring, value: Substring)] = []
      repeat {
        skipSpaces()
        let start = rest.startIndex
        guard let key = readTOMLKeyPath(&rest), !implicitTables.contains(key),
          keys.insert(key).inserted, take("=")
        else {
          throw error
        }
        for count in 1..<key.count {
          let prefix = Array(key.prefix(count))
          guard !keys.contains(prefix) else { throw error }
          implicitTables.insert(prefix)
        }
        skipSpaces()
        let valueStart = rest.startIndex
        try readValue(depth: depth)
        entries.append((key, line[start..<rest.startIndex], line[valueStart..<rest.startIndex]))
      } while take(",")
      guard take("}") else { throw error }
      return entries
    }

    let entries = try readTable(depth: 0)
    let end = rest.startIndex
    skipSpaces()
    guard rest.isEmpty || rest.first == "#" else { throw error }

    let owned = entries.filter { $0.key.first == serverName }
    if owned.isEmpty && command == nil { return (String(line), nil) }

    let commandValue: Substring?
    if let table = owned.first(where: { $0.key == [serverName] }) {
      rest = table.value
      commandValue = try readTable(depth: 1).first(where: { $0.key == ["command"] })?.value
    } else {
      commandValue = owned.first(where: { $0.key == [serverName, "command"] })?.value
    }
    var configured: String?
    if let match = commandValue?.wholeMatch(of: tomlString) {
      configured = try readString(match.output)
    }

    var kept = entries.filter { $0.key.first != serverName }.map { String($0.entry) }
    if let command {
      let literal = MCPJSONValue.string(command).compactText.replacingOccurrences(
        of: "\u{7f}", with: "\\u007f")
      kept.append("\(serverName) = { command = \(literal), args = [] }")
    }
    let leading = line.prefix(while: { $0 == " " || $0 == "\t" })
    let table = kept.isEmpty ? "{}" : "{ " + kept.joined(separator: ", ") + " }"
    return (leading + table + line[end...], configured)
  }

  // Read statement boundaries outside strings and multiline arrays.
  private static func tomlSections(
    _ text: String, path: String, installing newCommand: String? = nil
  ) throws -> (withoutServer: String, command: String?, inline: Bool) {
    let key = #/[A-Za-z0-9_-]+|"(?:\\.|[^"\\\r\n])*"|'[^'\r\n]*'/#
    let tokens =
      #/(?m)(^[\t ]*\[)|^[\t ]*((?:[A-Za-z0-9_-]+|"(?:\\.|[^"\\\r\n])*"|'[^'\r\n]*')(?:[\t ]*\.[\t ]*(?:[A-Za-z0-9_-]+|"(?:\\.|[^"\\\r\n])*"|'[^'\r\n]*'))*)[\t ]*=|"""(?:\\[\s\S]|"(?!"")|[^"\\])*"""|'''(?:'(?!'')|[^'])*'''|"(?:\\.|[^"\\\r\n])*"|'[^'\r\n]*'|#[^\r\n]*|[\[\]{}]|\R/#
    let serverPath = ["mcp_servers", serverName]
    var section: [String] = []
    var discard = false
    var depth = 0
    var output = ""
    var command: String?
    var cursor = text.startIndex
    var inlineEnd: String.Index?
    var headerEnd = text.startIndex
    var hasOtherServersDefinition = false
    let inlineError = EditorError.ioError(
      "Malformed or unsupported mcp_servers inline table at \(path).")

    for match in text.matches(of: tokens) {
      if let inlineEnd, match.range.lowerBound < inlineEnd { continue }
      if match.range.lowerBound < headerEnd { continue }
      let (token, headerStart, assignmentKey) = match.output
      if depth == 0, let assignmentKey {
        let path = section + tomlKeyPath(assignmentKey, matching: key)
        if path == ["mcp_servers"] {
          guard inlineEnd == nil, !hasOtherServersDefinition else { throw inlineError }
          let valueStart = match.range.upperBound
          let line = text[valueStart...].prefix(while: { !$0.isNewline })
          let updated = try inlineServers(line, installing: newCommand, error: inlineError)
          output += text[cursor..<valueStart] + updated.value
          command = updated.command
          inlineEnd = line.endIndex
          cursor = line.endIndex
        } else if path.first == "mcp_servers" {
          guard inlineEnd == nil else { throw inlineError }
          hasOtherServersDefinition = true
        }
        discard = path.starts(with: serverPath)
        if command == nil, path == serverPath + ["command"] {
          let value = text[match.range.upperBound...].prefix(while: { !$0.isNewline })
          command = commandLiteral(value)
        }
      } else if depth == 0, headerStart != nil {
        let line = text[match.range.lowerBound...].prefix(while: { !$0.isNewline })
        var rest = line.drop(while: { $0 == " " || $0 == "\t" }).dropFirst()
        let isArray = rest.first == "["
        if isArray { rest = rest.dropFirst() }
        let headerPath = readTOMLKeyPath(&rest)
        let closing = isArray ? "]]" : "]"
        let trailing = rest.dropFirst(closing.count).drop(while: { $0 == " " || $0 == "\t" })
        guard let headerPath, rest.hasPrefix(closing), trailing.isEmpty || trailing.first == "#" else {
          throw EditorError.ioError("Malformed TOML table header at \(path).")
        }
        headerEnd = line.endIndex
        section = headerPath
        if section.first == "mcp_servers" {
          guard inlineEnd == nil else { throw inlineError }
          hasOtherServersDefinition = true
        }
        discard = section.starts(with: serverPath)
      } else if headerStart != nil || token == "[" || token == "{" {
        depth += 1
      } else if token == "]" || token == "}" {
        depth = max(0, depth - 1)
      } else if depth == 0 && token.first == "#"
        && text[cursor..<match.range.lowerBound].allSatisfy({ $0 == " " || $0 == "\t" })
      {
        discard = false
      } else if depth == 0 && token.first?.isNewline == true {
        if !discard { output += text[cursor..<match.range.upperBound] }
        cursor = match.range.upperBound
        discard = section.starts(with: serverPath)
      }
    }
    if !discard { output += text[cursor...] }
    return (output, command, inlineEnd != nil)
  }

  private static func tomlKeyPath(_ text: Substring, matching key: Regex<Substring>) -> [String] {
    text.matches(of: key).map { match in
      let component = match.output
      if component.first == "'" {
        return String(component.dropFirst().dropLast())
      }
      return commandLiteral(component) ?? String(component)
    }
  }
}
