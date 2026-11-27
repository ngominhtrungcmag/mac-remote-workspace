import Darwin
import Foundation
import os

struct AgentCLIProcess: Sendable {
  let executable: URL
  let workingDirectory: URL
  let kind: AIProviderKind

  static func withStagedExecutable<T: Sendable>(
    profile: AIProviderProfile, discovery: AgentCLIDiscovery, trustCustomExecutable: Bool,
    operation: @escaping @Sendable (Self, URL) async throws -> T
  ) async throws -> T {
    let task = Task.detached {
      try Task.checkCancellation()
      let original = try discovery.resolve(profile: profile, trustCustomExecutable: trustCustomExecutable)
      let directory = try privateDirectory()
      defer { try? FileManager.default.removeItem(at: directory) }
      let cwd = directory.appendingPathComponent("work", isDirectory: true)
      try FileManager.default.createDirectory(at: cwd, withIntermediateDirectories: false,
        attributes: [.posixPermissions: 0o700])

      let staged = directory.appendingPathComponent(profile.kind == .codexCLI ? "codex" : "claude")
      try stage(original, at: staged)
      try discovery.verifier.verify(executable: staged, kind: profile.kind)
      try Task.checkCancellation()
      return try await operation(Self(executable: staged, workingDirectory: cwd, kind: profile.kind), original)
    }
    return try await withTaskCancellationHandler { try await task.value } onCancel: { task.cancel() }
  }

  private static func privateDirectory() throws -> URL {
    var template = Array((NSTemporaryDirectory() as NSString).appendingPathComponent("mrw-agent.XXXXXX").utf8CString)
    let path = template.withUnsafeMutableBufferPointer { buffer in
      mkdtemp(buffer.baseAddress!).map { String(cString: $0) }
    }
    guard let path else { throw AIProviderError.unavailable }
    return URL(fileURLWithPath: path, isDirectory: true)
  }

  private static func stage(_ source: URL, at destination: URL) throws {
    let input = open(source.path, O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC)
    guard input >= 0 else { throw AIProviderError.unavailable }
    defer { close(input) }
    var entry = stat()
    guard fstat(input, &entry) == 0, AgentCLIDiscovery.safeExecutable(entry) else {
      throw AIProviderError.unavailable
    }
    let output = open(destination.path, O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC, 0o600)
    guard output >= 0 else { throw AIProviderError.unavailable }
    defer { close(output) }
    guard fcopyfile(input, output, nil, copyfile_flags_t(COPYFILE_DATA)) == 0,
          fchmod(output, 0o500) == 0 else { throw AIProviderError.unavailable }
  }

  func run(_ arguments: [String], input: String? = nil,
           onLine: (@Sendable (Data) throws -> Void)? = nil) async throws -> Data {
    let invocation = Invocation(executable: executable, cwd: workingDirectory, kind: kind,
      arguments: arguments, onLine: onLine)
    return try await withTaskCancellationHandler {
      try await withCheckedThrowingContinuation { continuation in
        DispatchQueue.global(qos: .userInitiated).async {
          invocation.run(input: input, continuation: continuation)
        }
      }
    } onCancel: { invocation.stop(with: CancellationError()) }
  }

  static func environment(kind: AIProviderKind, cwd: URL, inherited: [String: String]) -> [String: String] {
    let home = FileManager.default.homeDirectoryForCurrentUser.path
    var environment = inherited.filter { ["LANG", "LC_ALL"].contains($0.key) || (kind == .codexCLI && $0.key == "CODEX_HOME") }
    environment["PATH"] = "/usr/bin:/bin"
    environment["HOME"] = home
    environment["USER"] = NSUserName()
    environment["TMPDIR"] = cwd.deletingLastPathComponent().path
    return environment
  }

  private final class Invocation: @unchecked Sendable {
    private struct State {
      var error: Error?
      var output = Data()
      var line = Data()
      var eof = false
      var pid: pid_t?
      var stdinWriter: Int32?
      var terminating = false
      var outputSource: (any DispatchSourceRead)?
      var continuation: CheckedContinuation<Data, Error>?
    }

    private let state = OSAllocatedUnfairLock(initialState: State())
    private let executable: URL
    private let cwd: URL
    private let arguments: [String]
    private let environment: [String: String]
    private let output = Pipe()
    private let outputQueue = DispatchQueue(label: "mrw.agent.stdout")
    private let escalation = DispatchSemaphore(value: 0)
    private let onLine: (@Sendable (Data) throws -> Void)?

    init(executable: URL, cwd: URL, kind: AIProviderKind, arguments: [String],
         onLine: (@Sendable (Data) throws -> Void)?) {
      self.onLine = onLine
      self.executable = executable
      self.cwd = cwd
      self.arguments = arguments
      environment = AgentCLIProcess.environment(kind: kind, cwd: cwd,
        inherited: ProcessInfo.processInfo.environment)
    }

    func run(input: String?, continuation: CheckedContinuation<Data, Error>) {
      do {
        if let input {
          var sockets: [Int32] = [-1, -1]
          guard socketpair(AF_UNIX, SOCK_STREAM, 0, &sockets) == 0 else { throw AIProviderError.unavailable }
          let reader = FileHandle(fileDescriptor: sockets[0], closeOnDealloc: true)
          let writer = FileHandle(fileDescriptor: sockets[1], closeOnDealloc: true)
          var enabled: Int32 = 1
          guard setsockopt(sockets[1], SOL_SOCKET, SO_NOSIGPIPE, &enabled, socklen_t(MemoryLayout<Int32>.size)) == 0,
                fcntl(sockets[0], F_SETFD, FD_CLOEXEC) != -1,
                fcntl(sockets[1], F_SETFD, FD_CLOEXEC) != -1 else { throw AIProviderError.unavailable }
          try launch(stdin: reader.fileDescriptor, writer: writer.fileDescriptor, continuation: continuation)
          try? reader.close()
          defer {
            state.withLock { $0.stdinWriter = nil }
            try? writer.close()
          }
          do {
            try writer.write(contentsOf: Data(input.utf8))
          } catch {
            stop(with: AIProviderError.requestFailed)
          }
        } else {
          try launch(stdin: nil, continuation: continuation)
        }
      } catch {
        continuation.resume(throwing: AIProviderHTTP.safeError(error))
      }
    }

    private func launch(stdin: Int32?, writer: Int32? = nil, continuation: CheckedContinuation<Data, Error>) throws {
      let fd = output.fileHandleForReading.fileDescriptor
      guard fcntl(fd, F_SETFL, O_NONBLOCK) != -1 else { throw AIProviderError.unavailable }
      let pid = try state.withLock { state in
        if let error = state.error { throw error }
        let pid = try spawn(stdin: stdin)
        state.pid = pid
        state.stdinWriter = writer
        state.continuation = continuation
        let source = DispatchSource.makeReadSource(fileDescriptor: fd, queue: outputQueue)
        source.setEventHandler { [weak self] in self?.drainOutput() }
        source.setCancelHandler { [output] in try? output.fileHandleForReading.close() }
        state.outputSource = source
        source.resume()
        return pid
      }
      try? output.fileHandleForWriting.close()

      DispatchQueue.global().async { [self] in
        // Keep the leader waitable so its group ID cannot be reused before the final signal.
        var info = siginfo_t()
        var result: Int32
        repeat { result = waitid(P_PID, id_t(pid), &info, WEXITED | WNOWAIT) }
        while result == -1 && errno == EINTR
        let observedExit = result == 0
        state.withLock { state in
          if !observedExit, state.error == nil { state.error = AIProviderError.requestFailed }
          terminateGroup(&state)
        }
        escalation.wait()
        var status: Int32 = -1
        repeat { result = waitpid(pid, &status, 0) }
        while result == -1 && errno == EINTR
        let exitStatus = result == pid ? status : -1
        outputQueue.async { [self] in
          if state.withLock({ $0.error == nil && !$0.eof }) {
            drainOutput()
            if state.withLock({ !$0.eof }) { received(Data()) }
          }
          closeOutput()
          state.withLock { state in
            state.pid = nil
            let continuation = state.continuation
            state.continuation = nil
            if let error = state.error { continuation?.resume(throwing: error) }
            else if exitStatus != 0 { continuation?.resume(throwing: AIProviderError.requestFailed) }
            else { continuation?.resume(returning: state.output) }
          }
        }
      }
      DispatchQueue.global().asyncAfter(deadline: .now() + 120) { [weak self] in
        self?.stop(with: AIProviderError.requestFailed)
      }
    }

    private func spawn(stdin: Int32?) throws -> pid_t {
      var actions: posix_spawn_file_actions_t?
      guard posix_spawn_file_actions_init(&actions) == 0 else { throw AIProviderError.unavailable }
      defer { posix_spawn_file_actions_destroy(&actions) }
      var attributes: posix_spawnattr_t?
      guard posix_spawnattr_init(&attributes) == 0 else { throw AIProviderError.unavailable }
      defer { posix_spawnattr_destroy(&attributes) }

      let chdir: Int32
      if #available(macOS 26, *) {
        chdir = posix_spawn_file_actions_addchdir(&actions, cwd.path)
      } else {
        chdir = posix_spawn_file_actions_addchdir_np(&actions, cwd.path)
      }
      var mask = sigset_t()
      sigemptyset(&mask)
      var defaults = sigset_t()
      sigemptyset(&defaults)
      sigaddset(&defaults, SIGTERM)
      let flags = POSIX_SPAWN_SETPGROUP | POSIX_SPAWN_CLOEXEC_DEFAULT |
        POSIX_SPAWN_SETSIGMASK | POSIX_SPAWN_SETSIGDEF
      let inputAction: Int32
      if let stdin {
        inputAction = posix_spawn_file_actions_adddup2(&actions, stdin, STDIN_FILENO)
      } else {
        inputAction = posix_spawn_file_actions_addopen(&actions, STDIN_FILENO, "/dev/null", O_RDONLY, 0)
      }
      guard chdir == 0, inputAction == 0,
            posix_spawn_file_actions_adddup2(&actions, output.fileHandleForWriting.fileDescriptor, STDOUT_FILENO) == 0,
            posix_spawn_file_actions_addopen(&actions, STDERR_FILENO, "/dev/null", O_WRONLY, 0) == 0,
            posix_spawnattr_setflags(&attributes, Int16(flags)) == 0,
            posix_spawnattr_setpgroup(&attributes, 0) == 0,
            posix_spawnattr_setsigmask(&attributes, &mask) == 0,
            posix_spawnattr_setsigdefault(&attributes, &defaults) == 0 else { throw AIProviderError.unavailable }

      var argv = ([executable.path] + arguments).map { strdup($0) }
      var envp = environment.map { strdup("\($0.key)=\($0.value)") }
      defer {
        argv.forEach { free($0) }
        envp.forEach { free($0) }
      }
      guard !argv.contains(nil), !envp.contains(nil) else { throw AIProviderError.unavailable }
      argv.append(nil)
      envp.append(nil)
      var pid: pid_t = 0
      guard posix_spawn(&pid, executable.path, &actions, &attributes, &argv, &envp) == 0 else {
        throw AIProviderError.unavailable
      }
      return pid
    }

    private func drainOutput() {
      guard state.withLock({ $0.error == nil && !$0.eof }) else { return }
      let fd = output.fileHandleForReading.fileDescriptor
      var buffer = [UInt8](repeating: 0, count: 16 * 1024)
      while state.withLock({ $0.error == nil }) {
        let count = Darwin.read(fd, &buffer, buffer.count)
        if count > 0 {
          received(Data(buffer.prefix(count)))
        } else if count == 0 {
          received(Data())
          closeOutput()
          return
        } else if errno == EAGAIN {
          return
        } else if errno != EINTR {
          stop(with: AIProviderError.requestFailed)
          return
        }
      }
    }

    private func closeOutput() {
      state.withLock { state in
        guard let source = state.outputSource else { return }
        source.cancel()
        state.outputSource = nil
      }
    }

    private func received(_ data: Data) {
      do {
        try state.withLock { state in
          guard state.error == nil else { return }
          guard state.output.count + data.count <= 1024 * 1024 else { throw AIProviderError.responseTooLarge }
          state.output.append(data)
          if let onLine {
            state.line.append(data)
            var start = state.line.startIndex
            while let newline = state.line[start...].firstIndex(of: 0x0A) {
              try onLine(state.line[start..<newline])
              start = newline + 1
            }
            if start != state.line.startIndex { state.line = Data(state.line[start...]) }
            if data.isEmpty, !state.line.isEmpty { try onLine(state.line) }
          }
          if data.isEmpty { state.eof = true }
        }
      } catch {
        stop(with: AIProviderHTTP.safeError(error))
      }
    }

    func stop(with error: Error) {
      state.withLock { state in
        guard state.error == nil else { return }
        state.error = error
        guard state.continuation != nil else { return }
        if let writer = state.stdinWriter { shutdown(writer, SHUT_WR) }
        outputQueue.async { [self] in closeOutput() }
        terminateGroup(&state)
      }
    }

    private func terminateGroup(_ state: inout State) {
      guard let pid = state.pid, !state.terminating else { return }
      state.terminating = true
      if kill(-pid, SIGTERM) == -1, errno == ESRCH {
        escalation.signal()
        return
      }
      DispatchQueue.global().asyncAfter(deadline: .now() + .milliseconds(750)) { [self] in
        kill(-pid, SIGKILL)
        escalation.signal()
      }
    }
  }
}
