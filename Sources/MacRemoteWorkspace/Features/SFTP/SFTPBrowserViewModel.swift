import AppCore
import AppKit
import CryptoKit
import Observation
import os
import Foundation
import SwiftUI

public enum SFTPAuthMethod: String, CaseIterable, Identifiable, Sendable {
  case password = "Password"
  case keychain = "Keychain Credential"
  case agent = "SSH Agent"

  public var id: Self { self }
}

public struct SFTPPendingRemoteEdit: Identifiable, Sendable {
  public let id: UUID
  public let remotePath: String
  public let localURL: URL
  public var baselineSHA256: SHA256.Digest
  public var isModified: Bool
}

@MainActor
@Observable
public final class SFTPBrowserViewModel {
  public let host: HostRecord

  public var username: String
  public var portString: String
  public var authMethod: SFTPAuthMethod
  public var password: String = ""
  public var savePasswordToKeychain: Bool = false
  public var passwordCredentialLabel: String = ""
  public var selectedCredentialID: String? = nil
  public var availableCredentials: [CredentialRefRecord] = []
  public var keyFilePath: String = ""
  public var privateKeyFileURL: URL? = nil
  public var validationError: String? = nil
  public var isDiagnosing: Bool = false
  public var diagnosticsReport: SSHConnectionDiagnosticReport? = nil

  // Connection & Trust State
  public private(set) var isConnected: Bool = false
  public private(set) var isConnecting: Bool = false
  public private(set) var trustChallenge: SSHHostTrustChallenge? = nil
  public private(set) var mismatchBlocked: (recorded: [SSHHostKeyRecord], presented: SSHHostKeyRecord)? = nil
  public var errorMessage: String? = nil

  // Browsing State
  public private(set) var currentPath: String = "/"
  public private(set) var entries: [SFTPFileEntry] = []
  public private(set) var isLoadingDirectory: Bool = false
  private(set) var failedPinnedDirectory: String?
  var canBrowseDirectory: Bool { requestedPinnedDirectory == nil }
  private var requestedPinnedDirectory: String?
  @ObservationIgnored private var pinnedSettings: SSHConnectionSettings?
  private(set) var hasLoadedDirectory = false
  public var searchQuery: String = ""
  public var showsHiddenFiles = true {
    didSet {
      selectedEntryIDs.formIntersection(filteredEntries.map(\.id))
    }
  }
  public var selectedEntryIDs: Set<String> = []

  public func entries(for selection: Set<String>) -> [SFTPFileEntry] {
    Self.entries(filteredEntries, matching: selection)
  }

  static func entries(_ entries: [SFTPFileEntry], matching selection: Set<String>) -> [SFTPFileEntry] {
    entries.filter { selection.contains($0.id) }
  }

  // Navigation History
  public private(set) var history: [String] = ["/"]
  public private(set) var historyIndex: Int = 0

  // Action targets
  public var entriesPendingDeletion: [SFTPFileEntry] = []
  public var entryPendingRename: SFTPFileEntry? = nil
  public var permissionsTarget: SFTPFileEntry? = nil
  public var newFolderName: String = ""
  public var isShowingNewFolderSheet: Bool = false

  let remoteEdits = SFTPRemoteEditCoordinator()
  public var pendingRemoteEdits: [SFTPPendingRemoteEdit] { remoteEdits.edits }
  public var hasUnsavedRemoteEdits: Bool { remoteEdits.refreshModified(); return pendingRemoteEdits.contains(where: \.isModified) }
  public var showingUnsavedEditsDisconnectAlert = false
  public var pendingUploadDecision: SFTPRemoteUploadDecision? { remoteEdits.pendingUploadDecision }
  public var uploadingEditIDs: Set<UUID> { remoteEdits.uploadingEditIDs }
  @ObservationIgnored private var proxyJump: NativeSSHProxyJumpEndpoint?
  @ObservationIgnored private var trustIsJump = false
  @ObservationIgnored private var sftpClient: NativeSFTPClient?
  /// Bumped on connect/cancel/disconnect so a trust check finishing late cannot (re)connect.
  @ObservationIgnored private var connectEpoch = 0
  /// Bumped per listing request and on disconnect so stale listings are dropped.
  @ObservationIgnored private var listGeneration = 0
  @ObservationIgnored private var aiPreview: (task: Task<Data, Error>, temp: SFTPRemoteEditSession)?
  @ObservationIgnored private var directoryTask: Task<[SFTPFileEntry], Error>?
  @ObservationIgnored private var mutationTasks: [UUID: Task<Void, Never>] = [:]
  /// Queue that may still need the ephemeral Keychain secret after `disconnect()`.
  @ObservationIgnored private weak var transferQueue: SFTPTransferQueue?
  private let trustService: NativeSSHHostTrustService
  private let repositoryOpener: @Sendable () throws -> SQLiteHostRepository
  private let passwordAuthService: SSHPasswordAuthenticationServiceProtocol
  private let inheritsSSHSettings: Bool
  @ObservationIgnored private var directoryListerOverride: (@Sendable (String) throws -> [SFTPFileEntry])?

  private final class EphemeralHolder: @unchecked Sendable {
    private let lock = NSLock()
    private var reference: KeychainCredentialReference?

    func set(_ ref: KeychainCredentialReference?) {
      lock.lock()
      defer { lock.unlock() }
      reference = ref
    }

    func take() -> KeychainCredentialReference? {
      lock.lock()
      defer { lock.unlock() }
      let ref = reference
      reference = nil
      return ref
    }
  }
  private let ephemeralHolder = EphemeralHolder()

  public init(
    host: HostRecord,
    trustService: NativeSSHHostTrustService = NativeSSHHostTrustService(
      knownHostsFileURL: NativeSSHHostTrustService.defaultKnownHostsURL,
      audit: NativeSSHHostTrustService.appAuditSink
    ),
    repositoryOpener: @escaping @Sendable () throws -> SQLiteHostRepository = {
      try SQLiteHostRepository.openApplicationRepository()
    },
    initialSettings: SSHConnectionSettings? = nil,
    passwordAuthService: SSHPasswordAuthenticationServiceProtocol = SSHPasswordAuthenticationService(),
    directoryLister: (@Sendable (String) throws -> [SFTPFileEntry])? = nil
  ) {
    self.host = host
    self.trustService = trustService
    self.repositoryOpener = repositoryOpener
    self.passwordAuthService = passwordAuthService
    self.directoryListerOverride = directoryLister
    self.inheritsSSHSettings = initialSettings != nil
    if directoryLister != nil {
      self.isConnected = true
    }

    pinnedSettings = initialSettings
    let preset = initialSettings ?? Self.loadSavedPreset(hostID: host.id, repositoryOpener: repositoryOpener)
    let defaults = SSHConnectionPreset()
    self.username = defaults.username
    self.portString = String(defaults.port)
    self.authMethod = .agent
    if let preset {
      applyPreset(preset)
      if username.isEmpty { username = NSUserName() }
    }

    self.loadCredentials()
    if let credID = preset?.credentialID, availableCredentials.contains(where: { $0.id == credID }) {
      selectedCredentialID = credID
    } else if initialSettings?.auth == .keychainCredential {
      selectedCredentialID = nil
    }
  }

  private func applyPreset(_ preset: SSHConnectionSettings) {
    username = preset.username
    portString = String(preset.port)
    keyFilePath = preset.keyFilePath
    selectedCredentialID = preset.credentialID
    authMethod = switch preset.auth {
    case .password: .password
    case .keychainCredential: .keychain
    case .sshAgent: .agent
    }
  }

  private static func loadSavedPreset(
    hostID: String,
    repositoryOpener: () throws -> SQLiteHostRepository
  ) -> SSHConnectionPreset? {
    guard let repository = try? repositoryOpener() else { return nil }
    defer { try? repository.close() }
    return try? repository.sshConnectionSettings(hostID: hostID)
  }

  private func withRepository<T>(_ body: (SQLiteHostRepository) throws -> T) throws -> T {
    let repository = try repositoryOpener()
    defer { try? repository.close() }
    return try body(repository)
  }

  deinit {
    directoryTask?.cancel()
    mutationTasks.values.forEach { $0.cancel() }
    cleanupEphemeralCredential()
  }

  nonisolated private func cleanupEphemeralCredential() {
    guard let ref = ephemeralHolder.take() else { return }
    passwordAuthService.cleanupEphemeralCredential(ref)
  }

  public func requestDisconnect() {
    if hasUnsavedRemoteEdits { showingUnsavedEditsDisconnectAlert = true }
    else { disconnect() }
  }

  public func forceDisconnectDiscardingEdits() {
    showingUnsavedEditsDisconnectAlert = false
    remoteEdits.discardAll()
    disconnect()
  }

  public func disconnect() {
    guard !hasUnsavedRemoteEdits else { showingUnsavedEditsDisconnectAlert = true; return }
    remoteEdits.discardAll()
    cancelConfigPreview()
    connectEpoch += 1
    listGeneration += 1
    directoryTask?.cancel()
    isConnected = false
    isConnecting = false
    isLoadingDirectory = false
    sftpClient = nil
    entries = []
    currentPath = "/"
    hasLoadedDirectory = false
    failedPinnedDirectory = nil
    // Queued transfers still authenticate through the ephemeral Keychain item; keep it until they finish.
    if let ref = ephemeralHolder.take() {
      let service = passwordAuthService
      if let queue = transferQueue {
        queue.runWhenIdle { service.cleanupEphemeralCredential(ref) }
      } else {
        service.cleanupEphemeralCredential(ref)
      }
    }
  }

  public func loadCredentials() {
    do {
      self.availableCredentials = try withRepository { try $0.listCredentialRefs() }
      if selectedCredentialID == nil || !availableCredentials.contains(where: { $0.id == selectedCredentialID }) {
        self.selectedCredentialID = availableCredentials.first?.id
      }
    } catch {
      self.availableCredentials = []
    }
  }

  public var port: Int {
    Int(portString) ?? 22
  }

  public var resolvedKeyFileURL: URL? {
    let trimmed = keyFilePath.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !trimmed.isEmpty else { return privateKeyFileURL }
    return URL(fileURLWithPath: (trimmed as NSString).expandingTildeInPath)
  }

  public func performDiagnostics() {
    guard let port = Int(portString), (1...65535).contains(port) else {
      validationError = AppLocalization.string("Port must be a valid integer between 1 and 65535.")
      return
    }
    validationError = nil
    diagnosticsReport = nil
    isDiagnosing = true
    let targetHost = host.address
    Task.detached(priority: .userInitiated) {
      let report = SSHConnectionDiagnosticProbe.run(host: targetHost, port: port)
      await MainActor.run {
        self.diagnosticsReport = report
        self.isDiagnosing = false
      }
    }
  }

  public var filteredEntries: [SFTPFileEntry] {
    Self.filterEntries(entries, query: searchQuery, showsHiddenFiles: showsHiddenFiles)
  }

  static func filterEntries(_ entries: [SFTPFileEntry], query: String, showsHiddenFiles: Bool) -> [SFTPFileEntry] {
    let query = query.trimmingCharacters(in: .whitespacesAndNewlines)
    return entries.filter { entry in
      (showsHiddenFiles || !entry.name.hasPrefix(".")) &&
        (query.isEmpty || entry.name.localizedStandardContains(query))
    }
  }

  public var canNavigateUp: Bool {
    currentPath != "/" && !currentPath.isEmpty
  }

  public var canNavigateBack: Bool {
    historyIndex > 0
  }

  public var canNavigateForward: Bool {
    historyIndex < history.count - 1
  }

  // MARK: - Connection & Trust Flow

  func connectToPinnedDirectory(_ path: String, settings: SSHConnectionSettings? = nil) {
    requestedPinnedDirectory = path
    if let settings {
      pinnedSettings = settings
      applyPreset(settings)
    }
    if isConnected {
      restorePinnedDirectory()
      return
    }
    do {
      let preset = try pinnedSettings ?? withRepository { try $0.sshConnectionSettings(hostID: host.id) }
      if let preset, preset.auth == .keychainCredential,
         (preset.credentialID == nil || preset.credentialID != selectedCredentialID) {
        validationError = AppLocalization.string("Choose a saved Keychain credential, or manage credentials in Security → Credentials.")
        return
      }
      connect()
    } catch {
      validationError = error.localizedDescription
    }
  }

  private func restorePinnedDirectory() {
    guard let path = requestedPinnedDirectory else { return }
    loadDirectory(path: path, restoringPin: true)
  }

  public func connect() {
    guard !isConnecting else { return }
    validationError = nil
    errorMessage = nil
    diagnosticsReport = nil

    let trimmedUsername = username.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !trimmedUsername.isEmpty, !trimmedUsername.hasPrefix("-") else {
      validationError = AppLocalization.string("Username is required and cannot start with '-'.")
      return
    }

    guard let targetPort = Int(portString), (1...65535).contains(targetPort) else {
      validationError = AppLocalization.string("Port must be an integer between 1 and 65535.")
      return
    }

    let savedJump: String?
    do {
      if let pinnedSettings {
        savedJump = pinnedSettings.proxyJump
      } else {
        savedJump = try withRepository { try $0.sshConnectionSettings(hostID: host.id)?.proxyJump }
      }
    } catch {
      validationError = error.localizedDescription
      return
    }
    if let value = savedJump, !value.isEmpty {
      guard let parts = SSHConnectionFormState.jumpComponents(value, defaultUser: NSUserName()),
            (try? SSHConnectionSettings.validateProxyJump(value)) != nil else {
        validationError = AppLocalization.string("Invalid ProxyJump configuration.")
        return
      }
      guard authMethod == .agent else {
        validationError = AppLocalization.string("ProxyJump requires SSH agent authentication.")
        return
      }
      proxyJump = NativeSSHProxyJumpEndpoint(host: parts.host, port: parts.port, username: parts.user)
    } else {
      proxyJump = nil
    }

    switch authMethod {
    case .password:
      guard !password.isEmpty else {
        validationError = AppLocalization.string("Password cannot be empty.")
        return
      }
    case .keychain:
      guard let selectedCredentialID,
            availableCredentials.contains(where: { $0.id == selectedCredentialID }) else {
        validationError = AppLocalization.string("Choose a saved Keychain credential, or manage credentials in Security → Credentials.")
        return
      }
    case .agent:
      guard let sock = ProcessInfo.processInfo.environment["SSH_AUTH_SOCK"], !sock.isEmpty,
            FileManager.default.fileExists(atPath: sock) else {
        validationError = AppLocalization.string("No active SSH agent found (SSH_AUTH_SOCK missing or invalid).")
        return
      }
    }

    isConnecting = true
    trustChallenge = nil
    mismatchBlocked = nil
    connectEpoch += 1
    let epoch = connectEpoch

    evaluateTrust(jump: proxyJump != nil, epoch: epoch)
  }

  private func evaluateTrust(jump: Bool, epoch: Int) {
    trustIsJump = jump
    let endpointHost = jump ? proxyJump!.host : host.address
    let endpointPort = jump ? proxyJump!.port : port
    let jumpEndpoint = proxyJump
    let targetUser = username.trimmingCharacters(in: .whitespacesAndNewlines)
    let socket = ProcessInfo.processInfo.environment["SSH_AUTH_SOCK"]
    Task.detached(priority: .userInitiated) { [trustService] in
      do {
        let status: SSHHostTrustStatus
        if !jump, let jumpEndpoint, let socket {
          let config = NativeSSHConfiguration(host: endpointHost, port: endpointPort, username: targetUser,
            knownHostsFileURL: trustService.knownHostsFileURL,
            authentication: .agent(socketURL: URL(fileURLWithPath: socket)), proxyJump: jumpEndpoint)
          status = try NativeSSHProxyJumpProbe.evaluateTargetHost(configuration: config, trustService: trustService)
        } else {
          status = try trustService.evaluateEndpoint(host: endpointHost, port: endpointPort)
        }
        await MainActor.run {
          guard epoch == self.connectEpoch else { return }
          switch status {
          case .trusted: self.continueAfterTrust(epoch: epoch)
          case .unknown(let challenge): self.isConnecting = false; self.trustChallenge = challenge
          case .mismatch(let recorded, let presented):
            self.isConnecting = false; self.mismatchBlocked = (recorded, presented)
          }
        }
      } catch {
        await MainActor.run {
          guard epoch == self.connectEpoch else { return }
          self.isConnecting = false
          self.errorMessage = error.localizedDescription
        }
      }
    }
  }

  private func continueAfterTrust(epoch: Int) {
    if trustIsJump { evaluateTrust(jump: false, epoch: epoch) }
    else { proceedWithSFTPConnection() }
  }

  public func approveTrustChallengeAndConnect() {
    guard let challenge = trustChallenge else { return }
    isConnecting = true
    let epoch = connectEpoch

    Task.detached(priority: .userInitiated) { [trustService] in
      do {
        try trustService.approveChallenge(challenge, expectedHost: challenge.host, expectedPort: challenge.port)
        await MainActor.run {
          guard epoch == self.connectEpoch else { return }
          self.trustChallenge = nil
          self.continueAfterTrust(epoch: epoch)
        }
      } catch {
        await MainActor.run {
          guard epoch == self.connectEpoch else { return }
          self.isConnecting = false
          self.errorMessage = AppLocalization.format("Failed to trust host key: %1$@", error.localizedDescription)
        }
      }
    }
  }

  /// Explicit, user-confirmed replacement of the recorded key after a mismatch (audited as ssh.hostkey.rotated).
  public func rotateTrustAndConnect() {
    guard let mismatch = mismatchBlocked else { return }
    let challenge = SSHHostTrustChallenge(host: trustIsJump ? proxyJump!.host : host.address, port: trustIsJump ? proxyJump!.port : port, presentedKey: mismatch.presented)
    isConnecting = true
    let epoch = connectEpoch
    Task.detached(priority: .userInitiated) { [trustService] in
      do {
        try trustService.rotateKnownHostKey(challenge, expectedHost: challenge.host, expectedPort: challenge.port)
        await MainActor.run {
          guard epoch == self.connectEpoch else { return }
          self.mismatchBlocked = nil
          self.continueAfterTrust(epoch: epoch)
        }
      } catch {
        await MainActor.run {
          guard epoch == self.connectEpoch else { return }
          self.isConnecting = false
          self.errorMessage = AppLocalization.format("Failed to rotate host key: %1$@", error.localizedDescription)
        }
      }
    }
  }

  public func cancelTrust() {
    connectEpoch += 1
    trustChallenge = nil
    isConnecting = false
  }

  private func proceedWithSFTPConnection() {
    do {
      let auth = try buildAuthentication()
      let config = NativeSSHConfiguration(
        host: host.address,
        port: port,
        username: username.trimmingCharacters(in: .whitespacesAndNewlines),
        knownHostsFileURL: trustService.knownHostsFileURL,
        authentication: auth,
        proxyJump: proxyJump
      )
      let client = try NativeSFTPClient(configuration: config)
      self.sftpClient = client
      self.isConnected = true
      self.isConnecting = false
      if requestedPinnedDirectory == nil {
        loadDirectory(path: currentPath)
      } else {
        restorePinnedDirectory()
      }
    } catch {
      self.isConnecting = false
      self.cleanupEphemeralCredential()
      self.errorMessage = error.localizedDescription
    }
  }

  func buildAuthentication() throws -> NativeSSHAuthentication {
    switch authMethod {
    case .password:
      guard !password.isEmpty else {
        throw NativeSSHError.connectionFailed(details: AppLocalization.string("Password cannot be empty."))
      }
      let secret = ProtectedSecret(data: Data(password.utf8))
      let defaultLabel = "\(host.displayName) (\(username.trimmingCharacters(in: .whitespacesAndNewlines)))"
      let trimmedLabel = passwordCredentialLabel.trimmingCharacters(in: .whitespacesAndNewlines)
      let prepared = try passwordAuthService.preparePasswordAuthentication(
        secret: secret,
        saveToKeychain: savePasswordToKeychain,
        label: trimmedLabel.isEmpty ? nil : trimmedLabel,
        defaultLabel: defaultLabel
      )
      if let ephemeral = prepared.ephemeralReference {
        self.ephemeralHolder.set(ephemeral)
      }
      if savePasswordToKeychain, let saved = prepared.savedRecord {
        self.loadCredentials()
        self.selectedCredentialID = saved.id
        guard !inheritsSSHSettings else { return prepared.authentication }
        let trimmedUser = username.trimmingCharacters(in: .whitespacesAndNewlines)
        let targetPort = port
        try? withRepository { repo in
          if var existing = try repo.sshConnectionSettings(hostID: host.id) {
            guard existing.auth == .password else { return }
            existing.username = trimmedUser
            existing.port = targetPort
            existing.credentialID = saved.id
            existing.auth = .keychainCredential
            try repo.upsertSSHConnectionSettings(hostID: host.id, settings: existing)
          } else {
            let preset = SSHConnectionPreset(
              username: trimmedUser,
              port: targetPort,
              auth: .keychainCredential,
              credentialID: saved.id
            )
            try repo.upsertSSHConnectionSettings(hostID: host.id, settings: preset)
          }
        }
      }
      return prepared.authentication

    case .keychain:
      guard let id = selectedCredentialID,
            let cred = availableCredentials.first(where: { $0.id == id }),
            let reference = KeychainCredentialReference.decode(cred.keychainItemID) else {
        throw NativeSSHError.invalidAskpassReference
      }
      let identityFileURL = resolvedKeyFileURL

      try saveExplicitAuthenticationPreset(auth: .keychainCredential)
      return .keychainAskpass(
        service: reference.service,
        account: reference.account,
        identityFile: identityFileURL
      )

    case .agent:
      guard let sock = ProcessInfo.processInfo.environment["SSH_AUTH_SOCK"], !sock.isEmpty,
            FileManager.default.fileExists(atPath: sock) else {
        throw NativeSSHError.missingAgentSocket(AppLocalization.string("No active SSH agent found (SSH_AUTH_SOCK missing or invalid)."))
      }
      try saveExplicitAuthenticationPreset(auth: .sshAgent)
      return .agent(socketURL: URL(fileURLWithPath: sock))
    }
  }

  private func saveExplicitAuthenticationPreset(auth: SSHConnectionSettings.Auth) throws {
    guard !inheritsSSHSettings else { return }
    try withRepository { repo in
      var preset = try repo.sshConnectionSettings(hostID: host.id) ?? SSHConnectionPreset()
      preset.username = username.trimmingCharacters(in: .whitespacesAndNewlines)
      preset.port = port
      preset.auth = auth
      preset.credentialID = selectedCredentialID
      preset.keyFilePath = keyFilePath.trimmingCharacters(in: .whitespacesAndNewlines)
      try repo.upsertSSHConnectionSettings(hostID: host.id, settings: preset)
    }
  }

  func draggableFile(_ entry: SFTPFileEntry) -> SFTPDraggableRemoteFile? {
    guard !entry.isDirectory, !entry.isSymlink, let client = sftpClient else { return nil }
    return SFTPDraggableRemoteFile(entry: entry, client: client)
  }

  nonisolated static func canInspectConfig(_ entry: SFTPFileEntry) -> Bool {
    !entry.isDirectory && !entry.isSymlink && entry.permissions.first == "-"
      && entry.size >= 0 && entry.size <= Int64(AISFTPConfigDiffService.maxFileBytes)
  }

  func cancelConfigPreview() {
    aiPreview?.task.cancel()
    aiPreview?.temp.cleanup()
    aiPreview = nil
  }

  func readConfigForAI(_ entry: SFTPFileEntry) async throws -> Data {
    guard let client = sftpClient else { throw CocoaError(.fileReadUnsupportedScheme) }
    return try await readConfigForAI(entry, list: client.listDirectory) { directory, progress, isCancelled in
      try client.downloadFile(from: entry.path, to: directory, filename: entry.name, overwrite: false,
                              onProgress: progress, isCancelled: isCancelled)
    }
  }

  func readConfigForAI(
    _ entry: SFTPFileEntry,
    list: @escaping @Sendable (String, @escaping @Sendable () -> Bool) throws -> [SFTPFileEntry],
    download: @escaping @Sendable (URL, @escaping @Sendable (Int64, Int64) -> Void, @escaping @Sendable () -> Bool) throws -> URL
  ) async throws -> Data {
    try Task.checkCancellation()
    cancelConfigPreview()
    let temp = try SFTPRemoteEditSession()
    let task = Task.detached {
      let limit = AISFTPConfigDiffService.maxFileBytes
      let tooLarge = AISFTPConfigDiffError.fileTooLarge(maxBytes: limit)
      let exceededLimit = OSAllocatedUnfairLock(initialState: false)
      let isCancelled: @Sendable () -> Bool = { Task.isCancelled || exceededLimit.withLock { $0 } }
      let parent = (entry.path as NSString).deletingLastPathComponent
      do {
        try Task.checkCancellation()
        let entries = try list(parent.isEmpty ? "/" : parent, isCancelled)
        try Task.checkCancellation()
        guard let fresh = entries.first(where: { $0.path == entry.path }) else {
          throw SFTPError.fileNotFound(entry.path)
        }
        guard fresh.size <= Int64(limit) else { throw tooLarge }
        guard Self.canInspectConfig(fresh) else { throw CocoaError(.fileReadUnsupportedScheme) }
        let url = try download(temp.directoryURL, { transferred, total in
          if max(transferred, total) > Int64(limit) {
            exceededLimit.withLock { $0 = true }
          }
        }, isCancelled)
        try Task.checkCancellation()
        guard !exceededLimit.withLock({ $0 }) else { throw tooLarge }
        return try Self.readDownloadedConfig(url)
      } catch {
        try Task.checkCancellation()
        if exceededLimit.withLock({ $0 }) { throw tooLarge }
        throw error
      }
    }
    aiPreview = (task, temp)
    defer {
      temp.cleanup()
      if aiPreview?.temp === temp { aiPreview = nil }
    }
    return try await withTaskCancellationHandler {
      let data = try await task.value
      try Task.checkCancellation()
      guard aiPreview?.temp === temp else { throw CancellationError() }
      return data
    } onCancel: {
      task.cancel()
      temp.cleanup()
    }
  }

  nonisolated static func downloadConfigForAI(_ entry: SFTPFileEntry, download: (URL) throws -> URL) throws -> Data {
    guard canInspectConfig(entry) else { throw CocoaError(.fileReadUnsupportedScheme) }
    let temp = try SFTPRemoteEditSession()
    defer { temp.cleanup() }
    return try readDownloadedConfig(download(temp.directoryURL))
  }

  private nonisolated static func readDownloadedConfig(_ url: URL) throws -> Data {
    let values = try url.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey, .fileSizeKey])
    guard values.isRegularFile == true, values.isSymbolicLink == false,
          let size = values.fileSize else {
      throw CocoaError(.fileReadUnsupportedScheme)
    }
    guard size <= AISFTPConfigDiffService.maxFileBytes else {
      throw AISFTPConfigDiffError.fileTooLarge(maxBytes: AISFTPConfigDiffService.maxFileBytes)
    }
    let handle = try FileHandle(forReadingFrom: url)
    defer { try? handle.close() }
    let data = try handle.read(upToCount: AISFTPConfigDiffService.maxFileBytes + 1) ?? Data()
    _ = try AISFTPConfigDiffService.validateTextData(data)
    return data
  }

  public func openAndEdit(_ entry: SFTPFileEntry) {
    guard !entry.isDirectory, !entry.isSymlink, entry.size >= 0, entry.size <= Int64(SFTPRemoteEditSession.maxSize), let client = sftpClient else {
      errorMessage = AppLocalization.string("Only regular files up to 10 MiB can be edited.")
      return
    }
    let epoch = connectEpoch
    Task { [weak self] in
      guard let self else { return }
      do {
        let session = try SFTPRemoteEditSession()
        let url = try await Task.detached { try client.downloadFile(from: entry.path, to: session.directoryURL, filename: entry.name, overwrite: false) }.value
        guard epoch == connectEpoch, isConnected else { session.cleanup(); return }
        try remoteEdits.addSession(session, remotePath: entry.path, localURL: url)
        if !NSWorkspace.shared.open(url) { errorMessage = AppLocalization.string("Could not open the downloaded file.") }
      } catch { errorMessage = error.localizedDescription }
    }
  }

  public func confirmUploadEditedFile(_ edit: SFTPPendingRemoteEdit) {
    guard canBrowseDirectory else { return }
    guard let client = sftpClient else { return }
    remoteEdits.prepare(edit, client: client)
  }

  public func overwriteEditedFile(_ edit: SFTPPendingRemoteEdit) {
    guard canBrowseDirectory else { return }
    guard let client = sftpClient, pendingUploadDecision?.edit.id == edit.id else { return }
    remoteEdits.commit(edit, path: edit.remotePath, overwrite: true, client: client)
  }

  public func saveEditedFileAs(_ edit: SFTPPendingRemoteEdit, name: String) {
    guard canBrowseDirectory else { return }
    guard let client = sftpClient, pendingUploadDecision?.edit.id == edit.id,
      !name.isEmpty, name != ".", name != "..", name.rangeOfCharacter(from: CharacterSet(charactersIn: "/\0\r\n")) == nil else {
      errorMessage = AppLocalization.string("Enter a valid filename.")
      return
    }
    let parent = (edit.remotePath as NSString).deletingLastPathComponent
    remoteEdits.commit(edit, path: (parent as NSString).appendingPathComponent(name), overwrite: false, client: client)
  }

  public func cancelEditedFileUpload() { remoteEdits.pendingUploadDecision = nil }
  public func closeEditedFile(_ edit: SFTPPendingRemoteEdit) { _ = remoteEdits.closeIfUnmodified(edit) }
  public func discardEditedFile(_ edit: SFTPPendingRemoteEdit) { remoteEdits.discard(edit) }

  // MARK: - Directory Navigation

  private var activeDirectoryLister: (@Sendable (String) throws -> [SFTPFileEntry])? {
    if let override = directoryListerOverride {
      return override
    }
    guard let client = sftpClient else { return nil }
    return { path in try client.listDirectory(at: path, isCancelled: { Task.isCancelled }) }
  }

  public func loadDirectory(path: String) {
    guard canBrowseDirectory else { return }
    loadDirectory(path: path, restoringPin: false)
  }

  func recoveryFolders(in path: String) async throws -> [SFTPFileEntry] {
    guard let lister = activeDirectoryLister else { return [] }
    let task = Task.detached(priority: .userInitiated) {
      try lister(path).filter(\.isDirectory)
    }
    return try await withTaskCancellationHandler {
      try await task.value
    } onCancel: {
      task.cancel()
    }
  }

  func openRecoveryDirectory(_ path: String) {
    do {
      let path = try NativeSFTPClient.sanitizeRemotePath(path)
      guard path.hasPrefix("/") else { throw SFTPError.invalidPath(path) }
      guard failedPinnedDirectory != nil else { return }
      loadDirectory(path: path, restoringPin: false)
    } catch {
      errorMessage = error.localizedDescription
    }
  }

  private func loadDirectory(path: String, restoringPin: Bool) {
    guard let lister = activeDirectoryLister else { return }
    let cleanPath: String
    do {
      cleanPath = try NativeSFTPClient.sanitizeRemotePath(path)
    } catch {
      if restoringPin { failedPinnedDirectory = path }
      errorMessage = error.localizedDescription
      return
    }
    isLoadingDirectory = true
    errorMessage = nil
    listGeneration += 1
    let generation = listGeneration

    directoryTask?.cancel()
    let task = Task.detached(priority: .userInitiated) { try lister(cleanPath) }
    directoryTask = task
    Task { [weak self] in
      do {
        let loaded = try await task.value
        guard !task.isCancelled, let self, generation == self.listGeneration, self.isConnected else { return }
        if restoringPin || self.failedPinnedDirectory != nil {
          self.requestedPinnedDirectory = nil
          self.history = [cleanPath]
          self.historyIndex = 0
        }
        self.failedPinnedDirectory = nil
        self.hasLoadedDirectory = true
        self.currentPath = cleanPath
        self.entries = loaded
        self.isLoadingDirectory = false
        self.selectedEntryIDs = []
      } catch {
        guard !task.isCancelled, let self, generation == self.listGeneration, self.isConnected else { return }
        self.isLoadingDirectory = false
        if restoringPin {
          switch error as? SFTPError {
          case .permissionDenied, .fileNotFound, .remoteError:
            self.failedPinnedDirectory = cleanPath
          default:
            self.disconnect()
            self.errorMessage = error.localizedDescription
          }
          return
        }
        self.errorMessage = error.localizedDescription
        if self.entries.isEmpty && cleanPath == "/" && self.failedPinnedDirectory == nil {
          self.disconnect()
          self.errorMessage = error.localizedDescription
        }
      }
    }
  }

  public func openDirectory(path: String) {
    guard canBrowseDirectory, let cleanPath = try? NativeSFTPClient.sanitizeRemotePath(path) else { return }
    if historyIndex < history.count - 1 {
      history.removeSubrange((historyIndex + 1)...)
    }
    history.append(cleanPath)
    historyIndex = history.count - 1
    loadDirectory(path: cleanPath)
  }

  public func navigateTo(entry: SFTPFileEntry) {
    if entry.isDirectory {
      openDirectory(path: entry.path)
    } else if entry.isSymlink {
      Task {
        await openEntry(entry)
      }
    }
  }

  /// Opens a remote entry:
  /// - Directories navigate directly via `openDirectory(path:)`.
  /// - Symlinks attempt to list the entry path as a directory; if that succeeds, the browser enters the directory;
  ///   if it fails, the symlink is treated as a file and passed to `onFileSelected`.
  /// - Regular files are passed directly to `onFileSelected`.
  public func openEntry(
    _ entry: SFTPFileEntry,
    onFileSelected: @escaping @MainActor (SFTPFileEntry) -> Void = { _ in }
  ) async {
    guard canBrowseDirectory else { return }
    let cleanPath: String
    do {
      cleanPath = try NativeSFTPClient.sanitizeRemotePath(entry.path)
    } catch {
      errorMessage = error.localizedDescription
      return
    }

    if entry.isDirectory {
      guard let lister = activeDirectoryLister else { return }
      isLoadingDirectory = true
      errorMessage = nil
      listGeneration += 1
      let generation = listGeneration
      directoryTask?.cancel()
      let task = Task.detached(priority: .userInitiated) { try lister(cleanPath) }
      directoryTask = task
      do {
        let loaded = try await task.value
        guard !task.isCancelled, generation == self.listGeneration, self.isConnected else { return }
        if historyIndex < history.count - 1 {
          history.removeSubrange((historyIndex + 1)...)
        }
        history.append(cleanPath)
        historyIndex = history.count - 1
        currentPath = cleanPath
        entries = loaded
        isLoadingDirectory = false
        selectedEntryIDs = []
      } catch {
        guard !task.isCancelled, generation == self.listGeneration, self.isConnected else { return }
        isLoadingDirectory = false
        errorMessage = error.localizedDescription
      }
      return
    }

    if entry.isSymlink {
      guard let lister = activeDirectoryLister else { return }
      isLoadingDirectory = true
      errorMessage = nil
      listGeneration += 1
      let generation = listGeneration
      directoryTask?.cancel()
      let task = Task.detached(priority: .userInitiated) { try lister(cleanPath) }
      directoryTask = task
      do {
        let loaded = try await task.value
        guard !task.isCancelled, generation == self.listGeneration, self.isConnected else { return }
        if historyIndex < history.count - 1 {
          history.removeSubrange((historyIndex + 1)...)
        }
        history.append(cleanPath)
        historyIndex = history.count - 1
        currentPath = cleanPath
        entries = loaded
        isLoadingDirectory = false
        selectedEntryIDs = []
      } catch {
        guard !task.isCancelled, generation == self.listGeneration, self.isConnected else { return }
        isLoadingDirectory = false
        if error is CancellationError || (error as? SFTPError) == .cancelled { return }
        if case .remoteError(let details) = error as? SFTPError,
           details.localizedCaseInsensitiveContains("not a directory") {
          onFileSelected(entry)
        } else {
          errorMessage = error.localizedDescription
        }
      }
      return
    }

    onFileSelected(entry)
  }

  public func navigateUp() {
    guard canBrowseDirectory, canNavigateUp else { return }
    let parent = (currentPath as NSString).deletingLastPathComponent
    let cleanParent = parent.isEmpty ? "/" : parent
    history.append(cleanParent)
    historyIndex = history.count - 1
    loadDirectory(path: cleanParent)
  }

  public func navigateBack() {
    guard canBrowseDirectory, canNavigateBack else { return }
    historyIndex -= 1
    loadDirectory(path: history[historyIndex])
  }

  public func navigateForward() {
    guard canBrowseDirectory, canNavigateForward else { return }
    historyIndex += 1
    loadDirectory(path: history[historyIndex])
  }

  // MARK: - File Operations (FR-011)

  public static func octalPermissions(from permissionsString: String?) -> String {
    guard let value = permissionsString, value.count == 10 else { return "644" }
    let chars = Array(value)
    guard "-dlcbps".contains(chars[0]) else { return "644" }
    var digits = ""
    for group in 0..<3 {
      var digit = 0
      for (offset, expected) in [Character("r"), Character("w"), Character("x")].enumerated() {
        let char = chars[1 + group * 3 + offset]
        guard char == expected || char == "-" else { return "644" }
        if char == expected { digit += 4 >> offset }
      }
      digits += String(digit)
    }
    return digits
  }

  public func changePermissions(for entry: SFTPFileEntry, mode: String) {
    guard canBrowseDirectory else { return }
    let validatedMode: String
    do {
      validatedMode = try NativeSFTPClient.validateOctalPermissions(mode)
    } catch {
      errorMessage = error.localizedDescription
      return
    }
    guard let client = sftpClient else { return }
    let taskID = UUID()
    mutationTasks[taskID] = Task.detached(priority: .userInitiated) { [weak self] in
      do {
        try client.changePermissions(at: entry.path, mode: validatedMode, isCancelled: { Task.isCancelled })
        await MainActor.run { [weak self] in
          guard let self else { return }
          self.mutationTasks[taskID] = nil
          self.permissionsTarget = nil
          self.loadDirectory(path: self.currentPath)
        }
      } catch {
        await MainActor.run { [weak self] in
          guard let self else { return }
          self.mutationTasks[taskID] = nil
          self.permissionsTarget = nil
          self.errorMessage = error.localizedDescription
        }
      }
    }
  }

  public func createFolder(name: String) {
    guard canBrowseDirectory else { return }
    let cleanName = name.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !cleanName.isEmpty, let client = sftpClient else { return }
    let target = currentPath == "/" ? "/\(cleanName)" : "\(currentPath)/\(cleanName)"

    let taskID = UUID()
    mutationTasks[taskID] = Task.detached(priority: .userInitiated) { [weak self] in
      do {
        try client.createDirectory(at: target)
        await MainActor.run { [weak self] in
          guard let self else { return }
          self.mutationTasks[taskID] = nil
          self.loadDirectory(path: self.currentPath)
        }
      } catch {
        await MainActor.run { [weak self] in
          guard let self else { return }
          self.mutationTasks[taskID] = nil
          self.errorMessage = error.localizedDescription
        }
      }
    }
  }

  public func deleteConfirmedEntries() {
    guard canBrowseDirectory else { return }
    // FR-011: only delete the exact entries shown in the confirmation.
    guard let client = sftpClient, !entriesPendingDeletion.isEmpty else { return }
    let targets = entriesPendingDeletion
    entriesPendingDeletion = []
    let taskID = UUID()
    mutationTasks[taskID] = Task.detached(priority: .userInitiated) { [weak self] in
      do {
        for entry in targets {
          try Task.checkCancellation()
          if entry.isDirectory {
            try client.deleteDirectory(at: entry.path)
          } else {
            try client.deleteFile(at: entry.path)
          }
        }
        await MainActor.run { [weak self] in
          guard let self else { return }
          self.mutationTasks[taskID] = nil
          self.loadDirectory(path: self.currentPath)
        }
      } catch {
        await MainActor.run { [weak self] in
          guard let self else { return }
          self.mutationTasks[taskID] = nil
          self.loadDirectory(path: self.currentPath)
          self.errorMessage = error.localizedDescription
        }
      }
    }
  }

  public func renameEntry(_ entry: SFTPFileEntry, to newName: String) {
    guard canBrowseDirectory else { return }
    guard let client = sftpClient else { return }
    let target: String
    do {
      target = try NativeSFTPClient.renameTarget(for: entry.path, newName: newName)
    } catch {
      entryPendingRename = nil
      errorMessage = error.localizedDescription
      return
    }

    let taskID = UUID()
    mutationTasks[taskID] = Task.detached(priority: .userInitiated) { [weak self] in
      do {
        try client.rename(from: entry.path, to: target)
        await MainActor.run { [weak self] in
          guard let self else { return }
          self.mutationTasks[taskID] = nil
          self.entryPendingRename = nil
          self.loadDirectory(path: self.currentPath)
        }
      } catch {
        await MainActor.run { [weak self] in
          guard let self else { return }
          self.mutationTasks[taskID] = nil
          self.entryPendingRename = nil
          self.errorMessage = error.localizedDescription
        }
      }
    }
  }

  #if DEBUG
  func setClientForTesting(_ client: NativeSFTPClient) { sftpClient = client }
  #endif

  // MARK: - Queue Transfers (FR-010)

  public func upload(localURL: URL, queue: SFTPTransferQueue) {
    guard canBrowseDirectory else { return }
    guard let client = sftpClient else { return }
    transferQueue = queue
    let remoteTarget = currentPath == "/" ? "/\(localURL.lastPathComponent)" : "\(currentPath)/\(localURL.lastPathComponent)"
    if (try? localURL.resourceValues(forKeys: [.isDirectoryKey, .isSymbolicLinkKey])).map({ $0.isDirectory == true && $0.isSymbolicLink != true }) == true {
      _ = queue.enqueueFolderUpload(client: client, localURL: localURL, remotePath: remoteTarget)
    } else {
      _ = queue.enqueueUpload(client: client, localURL: localURL, remotePath: remoteTarget, overwrite: false)
    }
  }

  public func download(entry: SFTPFileEntry, localDirectoryURL: URL, queue: SFTPTransferQueue) {
    guard let client = sftpClient else { return }
    transferQueue = queue
    _ = queue.enqueueDownload(
      client: client,
      remotePath: entry.path,
      localDirectoryURL: localDirectoryURL,
      filename: entry.name,
      overwrite: false,
      totalBytes: entry.size
    )
  }
}
