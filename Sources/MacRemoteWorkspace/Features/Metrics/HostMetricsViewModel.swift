import AppCore
import Foundation
import SwiftUI

/// Polling choices are bounded: off (manual) or no faster than every 15 seconds.
public enum HostMetricsPollInterval: Int, CaseIterable, Identifiable, Sendable {
  case off = 0
  case seconds15 = 15
  case seconds30 = 30
  case seconds60 = 60

  public var id: Int { rawValue }
  public var label: String {
    self == .off
      ? AppLocalization.string("Manual")
      : AppLocalization.format("Every %1$@ seconds", String(rawValue))
  }
}

/// Authentication method for host metrics polling.
public enum HostMetricsAuthMethod: String, CaseIterable, Identifiable, Sendable {
  case agent = "SSH Agent"
  case keychain = "Keychain Credential"

  public var id: Self { self }
  public var localizedTitle: String { AppLocalization.string(rawValue) }
}

@MainActor
public final class HostMetricsViewModel: ObservableObject {
  public let host: HostRecord

  @Published public var username = NSUserName()
  @Published public var portString = "22"
  @Published public var authMethod: HostMetricsAuthMethod = .agent
  @Published public var selectedCredentialID: String?
  @Published public private(set) var availableCredentials: [CredentialRefRecord] = []
  @Published public var pollInterval: HostMetricsPollInterval = .off {
    didSet { restartPolling() }
  }

  @Published public private(set) var metrics: RemoteHostMetrics?
  @Published public private(set) var lastUpdated: Date?
  @Published public private(set) var isLoading = false
  @Published public private(set) var trustChallenge: SSHHostTrustChallenge?
  @Published public private(set) var mismatchBlocked: (recorded: [SSHHostKeyRecord], presented: SSHHostKeyRecord)?
  @Published public var errorMessage: String?

  private let trustService: NativeSSHHostTrustService
  private let evaluateEndpoint: @Sendable (String, Int, @escaping @Sendable () -> Bool) throws -> SSHHostTrustStatus
  private let fetchMetrics: @Sendable (NativeSSHConfiguration, @escaping @Sendable () -> Bool) throws -> RemoteHostMetrics
  private let sleep: @Sendable (UInt64) async throws -> Void
  private var pollTask: Task<Void, Never>?
  private var fetchTask: Task<Void, Never>?
  private let workCoordinator = NativeSSHSessionCoordinator()

  public init(
    host: HostRecord,
    trustService: NativeSSHHostTrustService = NativeSSHHostTrustService(
      knownHostsFileURL: NativeSSHHostTrustService.defaultKnownHostsURL,
      audit: NativeSSHHostTrustService.appAuditSink),
    evaluateEndpoint: (@Sendable (String, Int, @escaping @Sendable () -> Bool) throws -> SSHHostTrustStatus)? = nil,
    fetchMetrics: @escaping @Sendable (NativeSSHConfiguration, @escaping @Sendable () -> Bool) throws -> RemoteHostMetrics = { config, isCancelled in
      try NativeSSHMetricsClient(configuration: config).fetch(isCancelled: isCancelled)
    },
    sleep: @escaping @Sendable (UInt64) async throws -> Void = { try await Task.sleep(nanoseconds: $0) }
  ) {
    self.host = host
    self.trustService = trustService
    self.evaluateEndpoint = evaluateEndpoint ?? { host, port, isCancelled in
      try trustService.evaluateEndpoint(host: host, port: port, isCancelled: isCancelled)
    }
    self.fetchMetrics = fetchMetrics
    self.sleep = sleep
    if let preset = SSHConnectionPreset.load(hostID: host.id) {
      username = preset.username
      portString = String(preset.port)
      authMethod = preset.auth == .keychainCredential ? .keychain : .agent
      selectedCredentialID = preset.credentialID
    }
    if let repo = try? SQLiteHostRepository.openApplicationRepository() {
      defer { try? repo.close() }
      availableCredentials = (try? repo.listCredentialRefs()) ?? []
      if selectedCredentialID == nil { selectedCredentialID = availableCredentials.first?.id }
    }
  }

  public var port: Int { Int(portString) ?? 22 }

  /// Evaluates trust first (explicit decision for unknown keys; mismatch blocks), then fetches.
  public func refresh() {
    guard !isLoading else { return }
    isLoading = true
    errorMessage = nil
    trustChallenge = nil
    mismatchBlocked = nil
    let address = host.address
    let targetPort = port
    let coordinator = workCoordinator
    let workID = coordinator.reset()
    let isCancelled: @Sendable () -> Bool = { !coordinator.isValid(workID) }
    let evaluateEndpoint = self.evaluateEndpoint
    fetchTask = Task {
      do {
        let status = try await Task.detached {
          try evaluateEndpoint(address, targetPort, isCancelled)
        }.value
        guard !isCancelled() else { return }
        switch status {
        case .trusted: await fetch(isCancelled: isCancelled)
        case .unknown(let challenge):
          isLoading = false
          trustChallenge = challenge
        case .mismatch(let recorded, let presented):
          isLoading = false
          mismatchBlocked = (recorded, presented)
          stopPolling()
        }
      } catch {
        guard !isCancelled() else { return }
        isLoading = false
        errorMessage = error.localizedDescription
        stopPolling()
      }
    }
  }

  public func approveTrustChallengeAndRefresh() {
    guard let challenge = trustChallenge else { return }
    let coordinator = workCoordinator
    let workID = coordinator.reset()
    let isCancelled: @Sendable () -> Bool = { !coordinator.isValid(workID) }
    fetchTask = Task { [trustService] in  // ssh-keygen runs off the main thread
      do {
        try await Task.detached {
          try trustService.approveChallenge(challenge, expectedHost: challenge.host, expectedPort: challenge.port, isCancelled: isCancelled)
        }.value
        guard !isCancelled() else { return }
        trustChallenge = nil
        refresh()
      } catch {
        guard !isCancelled() else { return }
        errorMessage = AppLocalization.format("Failed to trust host key: %1$@", error.localizedDescription)
      }
    }
  }

  /// Explicit, user-confirmed replacement of the recorded key after a mismatch (audited as ssh.hostkey.rotated).
  public func rotateTrustAndRefresh() {
    guard let mismatch = mismatchBlocked else { return }
    let challenge = SSHHostTrustChallenge(host: host.address, port: port, presentedKey: mismatch.presented)
    let coordinator = workCoordinator
    let workID = coordinator.reset()
    let isCancelled: @Sendable () -> Bool = { !coordinator.isValid(workID) }
    fetchTask = Task { [trustService] in
      do {
        try await Task.detached {
          try trustService.rotateKnownHostKey(challenge, expectedHost: challenge.host, expectedPort: challenge.port, isCancelled: isCancelled)
        }.value
        guard !isCancelled() else { return }
        mismatchBlocked = nil
        refresh()
      } catch {
        guard !isCancelled() else { return }
        errorMessage = AppLocalization.format("Failed to rotate host key: %1$@", error.localizedDescription)
      }
    }
  }

  public func cancelTrust() { trustChallenge = nil }

  public func stop() {
    stopPolling()
    workCoordinator.invalidate()
    fetchTask?.cancel()
    fetchTask = nil
    isLoading = false
  }

  private func fetch(isCancelled: @escaping @Sendable () -> Bool) async {
    do {
      let config = NativeSSHConfiguration(
        host: host.address, port: port, username: username,
        knownHostsFileURL: trustService.knownHostsFileURL, authentication: try buildAuthentication())
      let fetchMetrics = self.fetchMetrics
      let result = try await Task.detached {
        try fetchMetrics(config, isCancelled)
      }.value
      guard !isCancelled() else { return }
      metrics = result
      lastUpdated = Date()
    } catch is CancellationError {
    } catch {
      guard !isCancelled() else { return }
      errorMessage = error.localizedDescription
      // A trust failure must not keep polling.
      if case NativeSSHError.hostVerificationFailed = error { stopPolling() }
    }
    isLoading = false
  }

  private func restartPolling() {
    stopPolling()
    guard pollInterval != .off else { return }
    let seconds = max(15, pollInterval.rawValue)
    let sleep = self.sleep
    pollTask = Task { [weak self] in
      while !Task.isCancelled {
        do { try await sleep(UInt64(seconds) * 1_000_000_000) }
        catch { return }
        guard !Task.isCancelled, let self else { return }
        // Polling only runs against an already-trusted endpoint; unknown/mismatch stops it.
        if self.trustChallenge == nil { self.refresh() } else { return }
      }
    }
  }

  private func stopPolling() {
    pollTask?.cancel()
    pollTask = nil
  }

  private func buildAuthentication() throws -> NativeSSHAuthentication {
    switch authMethod {
    case .agent:
      guard let sock = ProcessInfo.processInfo.environment["SSH_AUTH_SOCK"], !sock.isEmpty,
        FileManager.default.fileExists(atPath: sock)
      else {
        throw NativeSSHError.missingAgentSocket(AppLocalization.string("No active SSH agent found (SSH_AUTH_SOCK missing or invalid)."))
      }
      return .agent(socketURL: URL(fileURLWithPath: sock))
    case .keychain:
      guard let id = selectedCredentialID,
        let cred = availableCredentials.first(where: { $0.id == id }),
        let reference = KeychainCredentialReference.decode(cred.keychainItemID)
      else { throw NativeSSHError.invalidAskpassReference }
      return .keychainAskpass(service: reference.service, account: reference.account, identityFile: nil)
    }
  }
}
