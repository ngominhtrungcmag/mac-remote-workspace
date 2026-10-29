import AppCore
import Combine
import Foundation
import SwiftUI

/// View model managing an interactive native SSH session lifecycle and terminal I/O.
@MainActor
public final class SSHSessionViewModel: ObservableObject {
  public enum SessionStatus: Equatable {
    case idle
    case connecting
    case running
    case disconnected(exitCode: Int32?)
    case failed(String)
  }

  @Published public private(set) var status: SessionStatus = .idle
  @Published public private(set) var terminalOutput: String = ""
  @Published public var inputBuffer: String = ""

  public let host: HostRecord
  private var session: NativeSSHSession?
  private var sessionID = UUID()

  private var outputBuffer = SSHOutputBuffer(capacity: 102400) // 100 KB bounded buffer
  private final class DrainTimerHolder: @unchecked Sendable {
    private var timer: Timer?

    func setTimer(_ t: Timer) {
      timer?.invalidate()
      timer = t
    }

    func invalidate() {
      timer?.invalidate()
      timer = nil
    }
  }

  private let drainTimerHolder = DrainTimerHolder()
  private let maxTerminalCharacters: Int = 100_000

  private let ioQueue = DispatchQueue(label: "com.macremoteworkspace.ssh.io", qos: .userInitiated)

  public init(host: HostRecord) {
    self.host = host
    startDrainTimer()
  }

  deinit {
    drainTimerHolder.invalidate()
    let currentSession = session
    if let currentSession {
      DispatchQueue.global(qos: .utility).async {
        currentSession.close()
      }
    }
  }

  private func startDrainTimer() {
    let t = Timer.scheduledTimer(withTimeInterval: 0.05, repeats: true) { [weak self] _ in
      Task { @MainActor [weak self] in
        self?.drainOutput()
      }
    }
    drainTimerHolder.setTimer(t)
  }

  private func drainOutput() {
    let drained = outputBuffer.drainDecodableString()
    guard !drained.isEmpty else { return }
    appendOutput(drained)
  }

  /// Connect to the host using NativeSSHTransport with ssh-agent authentication.
  public func connect(
    username: String = NSUserName(),
    port: Int = 22,
    knownHostsURL: URL? = nil,
    agentSocketURL: URL? = nil
  ) {
    guard status == .idle || isTerminalState else { return }

    // Invalidate sessionID at START of connect before closing old session or any prerequisite validation.
    // Stale state/error callbacks from previous session cannot overwrite failed/disconnected.
    let thisSessionID = UUID()
    self.sessionID = thisSessionID

    // Replace with fresh isolated SSHOutputBuffer before new connection;
    // closures from any old session retain their old isolated buffer.
    self.outputBuffer = SSHOutputBuffer(capacity: 102400)
    terminalOutput = ""
    inputBuffer = ""

    // Close any previous session safely off main thread
    if let oldSession = self.session {
      self.session = nil
      DispatchQueue.global(qos: .utility).async {
        oldSession.close()
      }
    }

    let defaultKnownHosts = FileManager.default.homeDirectoryForCurrentUser
      .appendingPathComponent(".ssh")
      .appendingPathComponent("known_hosts")
    let hostsURL = knownHostsURL ?? defaultKnownHosts

    guard FileManager.default.fileExists(atPath: hostsURL.path) else {
      status = .failed("Known hosts file not found at \(hostsURL.path). Strict host key verification requires an explicit known_hosts file.")
      return
    }

    let sockPath = agentSocketURL?.path ?? ProcessInfo.processInfo.environment["SSH_AUTH_SOCK"] ?? ""
    guard !sockPath.isEmpty, FileManager.default.fileExists(atPath: sockPath) else {
      status = .failed("No active SSH agent found (SSH_AUTH_SOCK is missing or invalid). Please start an agent or add your keys.")
      return
    }
    let agentURL = URL(fileURLWithPath: sockPath)

    let config = NativeSSHConfiguration(
      host: host.address,
      port: port,
      username: username,
      knownHostsFileURL: hostsURL,
      authentication: .agent(socketURL: agentURL),
      initialTerminalSize: NativeSSHTerminalSize(rows: 24, columns: 80),
      termEnvironment: "xterm-256color"
    )

    do {
      try NativeSSHSession.validate(configuration: config)
    } catch {
      status = .failed(error.localizedDescription)
      return
    }

    let newSession = NativeSSHSession(configuration: config)
    self.session = newSession
    self.status = .connecting

    let buf = self.outputBuffer
    newSession.onOutput = { data in
      buf.append(data)
    }

    newSession.onStateChange = { [weak self, weak newSession] state in
      DispatchQueue.main.async { [weak self] in
        guard let self = self, self.sessionID == thisSessionID else { return }
        // Verify current live state of the session object
        let currentState = newSession?.state ?? state
        switch currentState {
        case .idle:
          self.status = .idle
        case .connecting:
          self.status = .connecting
        case .running:
          self.status = .running
        case .disconnected(let code):
          self.drainOutput()
          self.status = .disconnected(exitCode: code)
        case .failed(let msg):
          self.drainOutput()
          self.status = .failed(msg)
        }
      }
    }

    DispatchQueue.global(qos: .userInitiated).async { [weak self] in
      do {
        try newSession.start()
      } catch {
        DispatchQueue.main.async { [weak self] in
          guard let self = self, self.sessionID == thisSessionID else { return }
          self.status = .failed(error.localizedDescription)
        }
      }
    }
  }

  /// Disconnect and terminate the underlying session process safely off main thread.
  public func disconnect() {
    self.sessionID = UUID()
    let currentSession = session
    session = nil
    if let currentSession {
      DispatchQueue.global(qos: .utility).async {
        currentSession.close()
      }
    }
    drainOutput()
    status = .disconnected(exitCode: nil)
  }

  /// Synchronous bounded close for application termination ONLY (caller is NSApplication.willTerminateNotification).
  /// Normal disconnect/deinit may remain asynchronous.
  public func terminateSync() {
    self.sessionID = UUID()
    drainTimerHolder.invalidate()
    let currentSession = session
    session = nil
    currentSession?.close()
    drainOutput()
    status = .disconnected(exitCode: nil)
  }

  /// Send terminal input string over PTY.
  public func sendInput() {
    guard !inputBuffer.isEmpty else { return }
    let toSend = inputBuffer
    inputBuffer = ""
    send(toSend)
  }

  /// Send raw string to the PTY serially with error handling.
  public func send(_ text: String) {
    guard let session = session else { return }
    let currentID = self.sessionID
    ioQueue.async { [weak self, weak session] in
      guard let session = session else { return }
      do {
        try session.write(string: text)
      } catch {
        DispatchQueue.main.async { [weak self] in
          guard let self = self, self.sessionID == currentID else { return }
          self.appendOutput("\n[I/O error: \(error.localizedDescription)]\n")
        }
      }
    }
  }

  /// Send common control characters serially with error handling.
  public func sendControlCharacter(_ char: Character) {
    guard let ascii = char.asciiValue else { return }
    let ctrlCode = ascii & 0x1F
    let data = Data([ctrlCode])
    guard let session = session else { return }
    let currentID = self.sessionID
    ioQueue.async { [weak self, weak session] in
      guard let session = session else { return }
      do {
        try session.write(data: data)
      } catch {
        DispatchQueue.main.async { [weak self] in
          guard let self = self, self.sessionID == currentID else { return }
          self.appendOutput("\n[I/O error: \(error.localizedDescription)]\n")
        }
      }
    }
  }

  /// Resize remote terminal dimensions.
  public func resize(rows: UInt16, columns: UInt16) {
    guard let session = session else { return }
    let currentID = self.sessionID
    ioQueue.async { [weak self, weak session] in
      guard let session = session else { return }
      do {
        try session.resize(rows: rows, columns: columns)
      } catch {
        DispatchQueue.main.async { [weak self] in
          guard let self = self, self.sessionID == currentID else { return }
          self.appendOutput("\n[Resize error: \(error.localizedDescription)]\n")
        }
      }
    }
  }

  private func appendOutput(_ newText: String) {
    terminalOutput.append(newText)
    if terminalOutput.count > maxTerminalCharacters {
      let excess = terminalOutput.count - maxTerminalCharacters
      terminalOutput.removeFirst(excess)
    }
  }

  private var isTerminalState: Bool {
    switch status {
    case .disconnected, .failed:
      return true
    default:
      return false
    }
  }
}
