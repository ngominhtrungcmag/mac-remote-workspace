import Darwin
import Foundation

private let frameLimit = 65_536
private let byteLimit = 1_048_576
private let timeout: UInt64 = 5_000_000_000
private let reconnectInterval: UInt64 = 300_000_000
private let versions = ["2025-06-18", "2025-03-26", "2024-11-05"]
private let replayID = "mrw-helper-replay-init"
private let guidance = "Mac Remote Workspace is not running, or AI Agents are turned off. Open Mac Remote Workspace › Settings › AI Agents."

private func now() -> UInt64 { DispatchTime.now().uptimeNanoseconds }

private func canonical(_ path: String) -> String? {
  guard !path.utf8.contains(0), let resolved = realpath(path, nil) else { return nil }
  defer { free(resolved) }
  return String(validatingCString: resolved)
}

private func nonblocking(_ fd: Int32) -> Bool {
  let flags = fcntl(fd, F_GETFL)
  return flags >= 0 && fcntl(fd, F_SETFL, flags | O_NONBLOCK) == 0
}

private struct Options {
  var path = ProcessInfo.processInfo.environment["MRW_MCP_SOCKET_PATH"] ??
    FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(
      "Library/Application Support/MacRemoteWorkspace/mcp/mcp.sock").path
  #if DEBUG
  var expected = ProcessInfo.processInfo.environment["MRW_MCP_EXPECTED_SERVER_PATH"]
  #else
  var expected: String?
  #endif
  var writeTimeout = timeout
  var queueLimit = 16

  init?(_ arguments: [String]) {
    var arguments = arguments.makeIterator()
    while let flag = arguments.next() {
      guard let value = arguments.next() else { return nil }
      switch flag {
      case "--socket": path = value
      #if DEBUG
      case "--expected-server": expected = value
      #endif
      case "--stdout-write-timeout-ms":
        guard let ms = UInt64(value), (1...5000).contains(ms) else { return nil }
        writeTimeout = ms * 1_000_000
      case "--max-stdout-queue":
        guard let count = Int(value), (1...16).contains(count) else { return nil }
        queueLimit = count
      default: return nil
      }
    }
    if expected == nil, let executable = executablePath(getpid()) {
      expected = (executable as NSString).deletingLastPathComponent + "/MacRemoteWorkspace"
    }
    guard path.hasPrefix("/"), !path.hasSuffix("/"), !path.utf8.contains(0),
          expected?.hasPrefix("/") == true, expected?.utf8.contains(0) == false else { return nil }
  }
}

private func executablePath(_ pid: pid_t) -> String? {
  var bytes = [CChar](repeating: 0, count: 4 * Int(MAXPATHLEN))
  guard pid > 0, proc_pidpath(pid, &bytes, UInt32(bytes.count)) > 0 else { return nil }
  return bytes.withUnsafeBufferPointer { String(validatingCString: $0.baseAddress!) }
}

private func connectVerified(_ options: Options) -> Int32? {
  let parent = (options.path as NSString).deletingLastPathComponent
  var directory = stat()
  var endpoint = stat()
  guard lstat(parent, &directory) == 0, directory.st_uid == getuid(),
        directory.st_mode & S_IFMT == S_IFDIR, directory.st_mode & 0o7777 == 0o700,
        lstat(options.path, &endpoint) == 0, endpoint.st_uid == getuid(),
        endpoint.st_mode & S_IFMT == S_IFSOCK, endpoint.st_mode & 0o777 == 0o600 else { return nil }

  var address = sockaddr_un()
  let bytes = options.path.utf8CString
  guard bytes.count <= MemoryLayout.size(ofValue: address.sun_path) else { return nil }
  address.sun_len = UInt8(MemoryLayout<sockaddr_un>.size)
  address.sun_family = sa_family_t(AF_UNIX)
  withUnsafeMutableBytes(of: &address.sun_path) { destination in
    bytes.withUnsafeBytes { destination.copyBytes(from: $0) }
  }
  let fd = socket(AF_UNIX, SOCK_STREAM, 0)
  guard fd >= 0 else { return nil }
  var verified = false
  defer { if !verified { close(fd) } }
  var noSignal: Int32 = 1
  guard nonblocking(fd),
        setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &noSignal, socklen_t(MemoryLayout<Int32>.size)) == 0,
        withUnsafePointer(to: &address, {
          $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
            Darwin.connect(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
          }
        }) == 0 else { return nil }

  var uid: uid_t = 0
  var gid: gid_t = 0
  var pid: pid_t = 0
  var size = socklen_t(MemoryLayout<pid_t>.size)
  guard getpeereid(fd, &uid, &gid) == 0, uid == getuid(),
        getsockopt(fd, SOL_LOCAL, LOCAL_PEERPID, &pid, &size) == 0,
        size == MemoryLayout<pid_t>.size,
        let peer = executablePath(pid).flatMap(canonical),
        let expected = options.expected.flatMap(canonical), peer.utf8.elementsEqual(expected.utf8) else { return nil }
  verified = true
  return fd
}

private struct Output {
  var frames: [(data: Data, deadline: UInt64)] = []
  var bytes = 0
  var offset = 0
  var deadline: UInt64? { frames.first?.deadline }

  mutating func enqueue(_ line: Data, limit: Int, duration: UInt64) -> Bool {
    guard frames.count < limit, line.count + 1 <= byteLimit - bytes else { return false }
    var frame = line
    frame.append(10)
    bytes += frame.count
    frames.append((frame, now() + duration))
    return true
  }

  mutating func flush(_ fd: Int32) -> Bool {
    guard let frame = frames.first else { return true }
    guard now() < frame.deadline else { return false }
    let count = frame.data.withUnsafeBytes {
      write(fd, $0.baseAddress!.advanced(by: offset), $0.count - offset)
    }
    if count < 0 { return errno == EAGAIN || errno == EINTR }
    offset += count
    if offset == frame.data.count {
      frames.removeFirst()
      bytes -= frame.data.count
      offset = 0
    }
    return true
  }
}

private struct Input {
  var partial = Data()
  var deadline: UInt64?

  mutating func consume(_ bytes: ArraySlice<UInt8>, limit: Int) -> [Data]? {
    var lines: [Data] = []
    for byte in bytes {
      if byte == 10 {
        lines.append(partial)
        partial = Data()
        deadline = nil
      } else {
        guard partial.count < limit else { return nil }
        if deadline == nil { deadline = now() + timeout }
        partial.append(byte)
      }
    }
    return lines
  }
}

private typealias Object = [String: Any]

private func decode(_ line: Data) -> Object? {
  (try? JSONSerialization.jsonObject(with: line)) as? Object
}

private func encode(_ object: Object) -> Data? {
  try? JSONSerialization.data(withJSONObject: object, options: [.withoutEscapingSlashes])
}

private final class Relay {
  let options: Options
  var socket: Int32 = -1
  var stdin = Input()
  var inbound = Input()
  var stdout = Output()
  var outbound = Output()
  var offlineInitialize: Object?
  var negotiatedVersion: String?
  var initialized = false
  var replayDeadline: UInt64?
  var reconnectDeadline: UInt64?
  var pending: [Data] = []
  var pendingBytes = 0
  var stdinClosed = false
  var stop = false

  init(options: Options) { self.options = options }
  deinit { disconnect() }

  func disconnect() {
    if socket >= 0 { close(socket) }
    socket = -1
    reconnectDeadline = nil
    inbound = Input()
    outbound = Output()
  }

  func emit(_ line: Data?) {
    guard let line, stdout.enqueue(line, limit: options.queueLimit, duration: options.writeTimeout) else {
      stop = true
      return
    }
  }

  func forward(_ line: Data?) {
    guard let line, outbound.enqueue(line, limit: 16, duration: timeout) else {
      stop = true
      return
    }
  }

  func reply(_ id: Any, result: Object) {
    emit(encode(["jsonrpc": "2.0", "id": id, "result": result]))
  }

  func error(_ id: Any, _ code: Int, _ message: String) {
    emit(encode(["jsonrpc": "2.0", "id": id, "error": ["code": code, "message": message]]))
  }

  func connectBackend() -> Bool {
    guard let fd = connectVerified(options) else { return false }
    socket = fd
    reconnectDeadline = nil
    if var replay = offlineInitialize {
      replay["id"] = replayID
      replayDeadline = now() + timeout
      forward(encode(replay))
    }
    return true
  }

  func clientLine(_ line: Data) {
    if replayDeadline != nil {
      let reserved = initialized ? 1 : 0
      guard pending.count < 16 - reserved, line.count + 1 <= byteLimit - pendingBytes else {
        stop = true
        return
      }
      pending.append(line)
      pendingBytes += line.count + 1
      return
    }
    if socket >= 0 { forward(line); return }
    guard let request = decode(line), request["jsonrpc"] as? String == "2.0",
          let method = request["method"] as? String else {
      error(NSNull(), -32600, "Invalid Request")
      return
    }
    if method == "notifications/initialized", request["id"] == nil {
      if offlineInitialize != nil, !initialized {
        initialized = true
        reconnectDeadline = now() + reconnectInterval
      }
      return
    }
    guard let id = request["id"] else { return }
    if (method != "initialize" || offlineInitialize == nil), connectBackend() {
      if replayDeadline != nil {
        pending = [line]
        pendingBytes = line.count + 1
      } else {
        forward(line)
      }
      return
    }
    switch method {
    case "initialize":
      guard offlineInitialize == nil else {
        error(id, -32002, "Already initialized")
        return
      }
      guard let params = request["params"] as? Object,
            let requested = params["protocolVersion"] as? String, !requested.isEmpty,
            let client = params["clientInfo"] as? Object,
            let name = client["name"] as? String, !name.isEmpty,
            client["version"] is String, params["capabilities"] is Object else {
        error(id, -32602, "Invalid initialization parameters")
        return
      }
      let version = versions.contains(requested) ? requested : versions[0]
      offlineInitialize = request
      negotiatedVersion = version
      reply(id, result: [
        "protocolVersion": version,
        "capabilities": ["tools": ["listChanged": true]],
        "serverInfo": ["name": "mac-remote-workspace", "title": "Mac Remote Workspace", "version": "helper"],
        "instructions": guidance,
      ])
    case "ping": reply(id, result: [:])
    default: error(id, -32000, guidance)
    }
  }

  func replayFailed() {
    disconnect()
    replayDeadline = nil
    for line in pending {
      if let id = decode(line)?["id"] {
        error(id, -32000, "Backend protocol negotiation failed; please reconnect.")
      }
    }
    pending.removeAll()
    pendingBytes = 0
    stdinClosed = true
  }

  func serverLine(_ line: Data) {
    guard replayDeadline != nil else { emit(line); return }
    guard let response = decode(line), response["jsonrpc"] as? String == "2.0",
          response["id"] as? String == replayID, response["error"] == nil,
          let result = response["result"] as? Object,
          let version = result["protocolVersion"] as? String, version == negotiatedVersion else {
      replayFailed()
      return
    }
    replayDeadline = nil
    if initialized {
      forward(Data(#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#.utf8))
    }
    emit(Data(#"{"jsonrpc":"2.0","method":"notifications/tools/list_changed"}"#.utf8))
    for request in pending { forward(request) }
    pending.removeAll()
    pendingBytes = 0
    offlineInitialize = nil
  }

  func run() {
    var buffer = [UInt8](repeating: 0, count: 4096)
    while !stop {
      let time = now()
      if stdout.deadline.map({ $0 <= time }) == true { return }
      if stdin.deadline.map({ $0 <= time }) == true { return }
      if [outbound.deadline, inbound.deadline, replayDeadline].contains(where: { ($0 ?? .max) <= time }) {
        if replayDeadline != nil { replayFailed() } else { return }
      }
      if stdinClosed, socket < 0, stdout.frames.isEmpty { return }

      let polledSocket = socket
      var descriptors = [
        pollfd(fd: stdinClosed ? -1 : STDIN_FILENO, events: Int16(POLLIN), revents: 0),
        pollfd(fd: stdout.frames.isEmpty ? -1 : STDOUT_FILENO, events: Int16(POLLOUT), revents: 0),
        pollfd(fd: polledSocket, events: Int16(POLLIN | (outbound.frames.isEmpty ? 0 : POLLOUT)), revents: 0),
      ]
      let deadline = [stdout.deadline, stdin.deadline, outbound.deadline, inbound.deadline, replayDeadline]
        .compactMap { $0 }.min()
      let wake = [deadline, reconnectDeadline].compactMap { $0 }.min()
      let wait = wake.map { Int32((max($0, time) - time + 999_999) / 1_000_000) } ?? -1
      if poll(&descriptors, nfds_t(descriptors.count), wait) < 0 {
        if errno == EINTR { continue }
        return
      }
      if deadline.map({ $0 <= now() }) == true { continue }
      if descriptors[1].revents != 0, !stdout.flush(STDOUT_FILENO) { return }
      if descriptors[2].revents & Int16(POLLOUT) != 0, !outbound.flush(polledSocket) {
        if replayDeadline != nil { replayFailed() } else { return }
      }
      if polledSocket >= 0, socket == polledSocket, descriptors[2].revents & ~Int16(POLLOUT) != 0 {
        let count = read(polledSocket, &buffer, buffer.count)
        if count > 0, let lines = inbound.consume(buffer.prefix(count), limit: byteLimit - 1) {
          for line in lines where !stop && socket == polledSocket { serverLine(line) }
        } else if count >= 0 || (errno != EAGAIN && errno != EINTR) {
          if replayDeadline != nil { replayFailed() } else { disconnect(); stdinClosed = true }
        }
      }
      if !stdinClosed, descriptors[0].revents != 0 {
        let count = read(STDIN_FILENO, &buffer, buffer.count)
        if count > 0 {
          guard let lines = stdin.consume(buffer.prefix(count), limit: frameLimit) else { return }
          for line in lines where !stop && !stdinClosed { clientLine(line) }
        } else if count == 0 {
          stdinClosed = true
          disconnect()
        } else if errno != EAGAIN && errno != EINTR {
          return
        }
      }
      if !stop, let reconnectDeadline, reconnectDeadline <= now() {
        self.reconnectDeadline = now() + reconnectInterval
        _ = connectBackend()
      }
    }
  }
}

let arguments = Array(CommandLine.arguments.dropFirst())
if arguments == ["--version"] {
  print("mrw-mcp 1")
  exit(0)
}
guard let options = Options(arguments) else {
  FileHandle.standardError.write(Data("Invalid mrw-mcp arguments or environment.\n".utf8))
  exit(2)
}
signal(SIGPIPE, SIG_IGN)
guard nonblocking(STDOUT_FILENO), nonblocking(STDIN_FILENO) else { exit(1) }
Relay(options: options).run()
