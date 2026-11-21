import AppCore
import SwiftUI
import Network

@MainActor
final class RdpSessionWindowRegistry: ObservableObject {
  static let shared = RdpSessionWindowRegistry()

  struct Entry {
    let host: HostRecord
    let session: NativeRdpSession
    let makeSession: () -> NativeRdpSession
    var attempts = 0
    var hadConnected = false
    var connectedAt: Date?
    var retry: Retry?
    var cancelled = false
  }

  struct Retry: Equatable {
    let attempt: Int
    var secondsRemaining: Int
  }

  private let now: () -> Date
  private let sleep: @Sendable (TimeInterval) async throws -> Void
  private var tasks: [String: Task<Void, Never>] = [:]
  private var observers: [NSObjectProtocol] = []
  private let monitor = NWPathMonitor()
  private var quitting = false

  init(now: @escaping () -> Date = Date.init,
       sleep: @escaping @Sendable (TimeInterval) async throws -> Void = { seconds in
         try await Task.sleep(for: .seconds(seconds))
       }, observeRecovery: Bool = true) {
    self.now = now
    self.sleep = sleep
    if observeRecovery {
      observers.append(NSWorkspace.shared.notificationCenter.addObserver(
        forName: NSWorkspace.didWakeNotification, object: nil, queue: .main
      ) { [weak self] _ in Task { @MainActor in self?.recoverPending() } })
      observers.append(NotificationCenter.default.addObserver(
        forName: NSApplication.willTerminateNotification, object: nil, queue: .main
      ) { [weak self] _ in MainActor.assumeIsolated { self?.cancelAll() } })
      monitor.pathUpdateHandler = { [weak self] path in
        if path.status == .satisfied { Task { @MainActor in self?.recoverPending() } }
      }
      monitor.start(queue: DispatchQueue(label: "mrw.rdp.recovery"))
    }
  }

  isolated deinit {
    monitor.cancel()
    for observer in observers {
      NotificationCenter.default.removeObserver(observer)
      NSWorkspace.shared.notificationCenter.removeObserver(observer)
    }
    for task in tasks.values { task.cancel() }
  }

  @Published private(set) var entries: [String: Entry] = [:]

  func open(windowID: String, host: HostRecord, makeSession: @escaping () -> NativeRdpSession) {
    cancelRetry(windowID: windowID)
    let session = makeSession()
    entries[windowID] = Entry(host: host, session: session, makeSession: makeSession)
    AppLifecycle.shared.register(session)
  }

  func entry(for windowID: String) -> Entry? { entries[windowID] }

  func reconnect(windowID: String) {
    cancelRetry(windowID: windowID)
    guard var entry = entries[windowID], !quitting else { return }
    entry.attempts = 0
    entry.hadConnected = false
    entry.connectedAt = nil
    entry.cancelled = false
    entries[windowID] = entry
    replaceSession(windowID: windowID)
  }

  private func replaceSession(windowID: String) {
    guard let previous = entries[windowID], !quitting else { return }
    let session = previous.makeSession()
    var replacement = Entry(host: previous.host, session: session, makeSession: previous.makeSession)
    replacement.attempts = previous.attempts
    replacement.hadConnected = previous.hadConnected
    replacement.retry = previous.retry.map { Retry(attempt: $0.attempt, secondsRemaining: 0) }
    entries[windowID] = replacement
    AppLifecycle.shared.register(session)
    Task { await previous.session.disconnect() }
  }

  func cancelRetry(windowID: String) {
    if let entry = entries[windowID], entry.retry != nil {
      Task { await entry.session.disconnect() }
    }
    tasks.removeValue(forKey: windowID)?.cancel()
    entries[windowID]?.retry = nil
    entries[windowID]?.cancelled = true
  }

  func cancelAll() {
    quitting = true
    for id in Array(entries.keys) { cancelRetry(windowID: id) }
  }

  func stateChanged(windowID: String, sessionID: UUID, state: NativeRdpSessionState) {
    guard var entry = entries[windowID], entry.session.id == sessionID, !quitting else { return }
    if state == .connected {
      tasks.removeValue(forKey: windowID)?.cancel()
      entry.hadConnected = true
      entry.cancelled = false
      entry.connectedAt = now()
      entry.retry = nil
      entries[windowID] = entry
      return
    }
    if let connectedAt = entry.connectedAt {
      if RdpAutoReconnectPolicy().shouldReset(connectedFor: now().timeIntervalSince(connectedAt)) { entry.attempts = 0 }
      entry.connectedAt = nil
    }
    switch state {
    case .verifyingCertificate, .disconnecting, .disconnected(reason: .userInitiated):
      entry.retry = nil
      entries[windowID] = entry
      cancelRetry(windowID: windowID)
      return
    default: break
    }
    guard !entry.cancelled else { return }
    guard let delay = RdpAutoReconnectPolicy().delay(
      for: state, attempt: entry.attempts + 1, hadConnected: entry.hadConnected
    ) else {
      switch state {
      case .failed, .disconnected, .interrupted:
        entry.retry = nil
        entries[windowID] = entry
        cancelRetry(windowID: windowID)
      default: break
      }
      return
    }
    // A repeated terminal callback must not schedule or consume another attempt.
    guard tasks[windowID] == nil else { return }
    entry.retry = Retry(attempt: entry.attempts + 1, secondsRemaining: Int(ceil(delay)))
    entries[windowID] = entry
    let deadline = now().addingTimeInterval(delay)
    tasks[windowID] = Task { [weak self, sleep] in
      do {
        while !Task.isCancelled {
          guard let self else { return }
          let remaining = deadline.timeIntervalSince(self.now())
          if remaining <= 0 { self.attemptPending(windowID: windowID); return }
          self.entries[windowID]?.retry?.secondsRemaining = Int(ceil(remaining))
          try await sleep(min(1, remaining))
        }
      } catch { return }
    }
  }

  func recoverPending() {
    for id in Array(entries.keys) where tasks[id] != nil { attemptPending(windowID: id) }
  }

  private func attemptPending(windowID: String) {
    guard let entry = entries[windowID], let retry = entry.retry,
      tasks[windowID] != nil, !entry.cancelled, !quitting,
      retry.attempt <= RdpAutoReconnectPolicy.maximumAttempts else { return }
    tasks.removeValue(forKey: windowID)?.cancel()
    entries[windowID]?.attempts = retry.attempt
    replaceSession(windowID: windowID)
  }

  func close(windowID: String, sessionID: UUID) {
    guard entries[windowID]?.session.id == sessionID else { return }
    cancelRetry(windowID: windowID)
    entries.removeValue(forKey: windowID)
  }
}

struct RdpSessionWindowView: View {
  @ObservedObject private var registry = RdpSessionWindowRegistry.shared
  let windowID: String

  var body: some View {
    Group {
      if let entry = registry.entry(for: windowID) {
        RdpEmbeddedSessionView(
          host: entry.host,
          session: entry.session,
          onReconnect: { registry.reconnect(windowID: windowID) },
          autoReconnect: entry.retry,
          onCancelReconnect: { registry.cancelRetry(windowID: windowID) },
          onSessionState: { registry.stateChanged(windowID: windowID, sessionID: entry.session.id, state: $0) }
        )
        .id(entry.session.id)
        .onDisappear { registry.close(windowID: windowID, sessionID: entry.session.id) }
      } else {
        UnavailableSessionView(title: AppLocalization.string("Remote desktop session ended"), symbol: "display")
      }
    }
    .background(RdpDefaultFullscreen())
  }
}

#if DEBUG
#Preview("RdpSessionWindowView") {
  RdpSessionWindowView(windowID: "preview-disconnected").frame(width: 800, height: 600)
}
#endif
