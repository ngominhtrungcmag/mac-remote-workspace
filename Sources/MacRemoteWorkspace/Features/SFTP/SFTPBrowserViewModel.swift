import AppCore
import Observation
import Foundation
import SwiftUI

public enum SFTPAuthMethod: String, CaseIterable, Identifiable, Sendable {
  case password = "Password"
  case keychain = "Keychain Credential"
  case agent = "SSH Agent"

  public var id: Self { self }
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
  public var searchQuery: String = ""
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
  public var newFolderName: String = ""
  public var isShowingNewFolderSheet: Bool = false

  @ObservationIgnored private var sftpClient: NativeSFTPClient?
  /// Bumped on connect/cancel/disconnect so a trust check finishing late cannot (re)connect.
  @ObservationIgnored private var connectEpoch = 0
  /// Bumped per listing request and on disconnect so stale listings are dropped.
  @ObservationIgnored private var listGeneration = 0
  /// Queue that may still need the ephemeral Keychain secret after `disconnect()`.
  @ObservationIgnored private weak var transferQueue: SFTPTransferQueue?
  private let trustService: NativeSSHHostTrustService
  private let repositoryOpener: @Sendable () throws -> SQLiteHostRepository
  private let passwordAuthService: SSHPasswordAuthenticationServiceProtocol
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
    passwordAuthService: SSHPasswordAuthenticationServiceProtocol = SSHPasswordAuthenticationService(),
    directoryLister: (@Sendable (String) throws -> [SFTPFileEntry])? = nil
  ) {
    self.host = host
    self.trustService = trustService
    self.repositoryOpener = repositoryOpener
    self.passwordAuthService = passwordAuthService
    self.directoryListerOverride = directoryLister
    if directoryLister != nil {
      self.isConnected = true
    }

    let preset = Self.loadSavedPreset(hostID: host.id, repositoryOpener: repositoryOpener)
    if let preset {
      self.username = preset.username.isEmpty ? NSUserName() : preset.username
      self.portString = String(preset.port)
      self.keyFilePath = preset.keyFilePath
      self.selectedCredentialID = preset.credentialID
      self.authMethod = switch preset.auth {
      case .password: .password
      case .keychainCredential: .keychain
      case .sshAgent: .agent
      }
    } else {
      self.username = NSUserName()
      self.portString = "22"
      self.authMethod = .agent
    }

    self.loadCredentials()
    if let preset, let credID = preset.credentialID {
      if availableCredentials.contains(where: { $0.id == credID }) {
        self.selectedCredentialID = credID
      }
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
    cleanupEphemeralCredential()
  }

  nonisolated private func cleanupEphemeralCredential() {
    guard let ref = ephemeralHolder.take() else { return }
    passwordAuthService.cleanupEphemeralCredential(ref)
  }

  public func disconnect() {
    connectEpoch += 1
    listGeneration += 1
    isConnected = false
    isConnecting = false
    isLoadingDirectory = false
    sftpClient = nil
    entries = []
    currentPath = "/"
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
    let q = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !q.isEmpty else { return entries }
    return entries.filter { $0.name.localizedStandardContains(q) }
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

    let targetHost = host.address

    Task.detached(priority: .userInitiated) { [trustService] in
      do {
        let status = try trustService.evaluateEndpoint(host: targetHost, port: targetPort)
        await MainActor.run {
          guard epoch == self.connectEpoch else { return }
          switch status {
          case .trusted:
            self.proceedWithSFTPConnection()
          case .unknown(let challenge):
            self.isConnecting = false
            self.trustChallenge = challenge
          case .mismatch(let recorded, let presented):
            self.isConnecting = false
            self.mismatchBlocked = (recorded: recorded, presented: presented)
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
          self.proceedWithSFTPConnection()
        }
      } catch {
        await MainActor.run {
          self.isConnecting = false
          self.errorMessage = AppLocalization.format("Failed to trust host key: %1$@", error.localizedDescription)
        }
      }
    }
  }

  /// Explicit, user-confirmed replacement of the recorded key after a mismatch (audited as ssh.hostkey.rotated).
  public func rotateTrustAndConnect() {
    guard let mismatch = mismatchBlocked else { return }
    let challenge = SSHHostTrustChallenge(host: host.address, port: port, presentedKey: mismatch.presented)
    isConnecting = true
    let epoch = connectEpoch
    Task.detached(priority: .userInitiated) { [trustService] in
      do {
        try trustService.rotateKnownHostKey(challenge, expectedHost: challenge.host, expectedPort: challenge.port)
        await MainActor.run {
          guard epoch == self.connectEpoch else { return }
          self.mismatchBlocked = nil
          self.proceedWithSFTPConnection()
        }
      } catch {
        await MainActor.run {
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
        authentication: auth
      )
      let client = try NativeSFTPClient(configuration: config)
      self.sftpClient = client
      self.isConnected = true
      self.isConnecting = false
      loadDirectory(path: currentPath)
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

  // MARK: - Directory Navigation

  private var activeDirectoryLister: (@Sendable (String) throws -> [SFTPFileEntry])? {
    if let override = directoryListerOverride {
      return override
    }
    guard let client = sftpClient else { return nil }
    return { path in try client.listDirectory(at: path) }
  }

  public func loadDirectory(path: String) {
    guard let lister = activeDirectoryLister else { return }
    let cleanPath: String
    do {
      cleanPath = try NativeSFTPClient.sanitizeRemotePath(path)
    } catch {
      errorMessage = error.localizedDescription
      return
    }
    isLoadingDirectory = true
    errorMessage = nil
    listGeneration += 1
    let generation = listGeneration

    Task.detached(priority: .userInitiated) {
      do {
        let loaded = try lister(cleanPath)
        await MainActor.run {
          guard generation == self.listGeneration, self.isConnected else { return }
          self.currentPath = cleanPath
          self.entries = loaded
          self.isLoadingDirectory = false
          self.selectedEntryIDs = []
        }
      } catch {
        await MainActor.run {
          guard generation == self.listGeneration, self.isConnected else { return }
          self.isLoadingDirectory = false
          self.errorMessage = error.localizedDescription
          if self.entries.isEmpty && cleanPath == "/" {
            self.disconnect()
            self.errorMessage = error.localizedDescription
          }
        }
      }
    }
  }

  public func openDirectory(path: String) {
    guard let cleanPath = try? NativeSFTPClient.sanitizeRemotePath(path) else { return }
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
      do {
        let loaded = try await Task.detached(priority: .userInitiated) {
          try lister(cleanPath)
        }.value
        guard generation == self.listGeneration, self.isConnected else { return }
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
        guard generation == self.listGeneration, self.isConnected else { return }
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
      do {
        let loaded = try await Task.detached(priority: .userInitiated) {
          try lister(cleanPath)
        }.value
        guard generation == self.listGeneration, self.isConnected else { return }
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
        guard generation == self.listGeneration, self.isConnected else { return }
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
    guard canNavigateUp else { return }
    let parent = (currentPath as NSString).deletingLastPathComponent
    let cleanParent = parent.isEmpty ? "/" : parent
    history.append(cleanParent)
    historyIndex = history.count - 1
    loadDirectory(path: cleanParent)
  }

  public func navigateBack() {
    guard canNavigateBack else { return }
    historyIndex -= 1
    loadDirectory(path: history[historyIndex])
  }

  public func navigateForward() {
    guard canNavigateForward else { return }
    historyIndex += 1
    loadDirectory(path: history[historyIndex])
  }

  // MARK: - File Operations (FR-011)

  public func createFolder(name: String) {
    let cleanName = name.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !cleanName.isEmpty, let client = sftpClient else { return }
    let target = currentPath == "/" ? "/\(cleanName)" : "\(currentPath)/\(cleanName)"

    Task.detached(priority: .userInitiated) {
      do {
        try client.createDirectory(at: target)
        await MainActor.run {
          self.loadDirectory(path: self.currentPath)
        }
      } catch {
        await MainActor.run {
          self.errorMessage = error.localizedDescription
        }
      }
    }
  }

  public func deleteConfirmedEntries() {
    // FR-011: only delete the exact entries shown in the confirmation.
    guard let client = sftpClient, !entriesPendingDeletion.isEmpty else { return }
    let targets = entriesPendingDeletion
    entriesPendingDeletion = []
    Task.detached(priority: .userInitiated) {
      do {
        for entry in targets {
          if entry.isDirectory {
            try client.deleteDirectory(at: entry.path)
          } else {
            try client.deleteFile(at: entry.path)
          }
        }
        await MainActor.run { self.loadDirectory(path: self.currentPath) }
      } catch {
        await MainActor.run {
          self.loadDirectory(path: self.currentPath)
          self.errorMessage = error.localizedDescription
        }
      }
    }
  }

  public func renameEntry(_ entry: SFTPFileEntry, to newName: String) {
    guard let client = sftpClient else { return }
    let target: String
    do {
      target = try NativeSFTPClient.renameTarget(for: entry.path, newName: newName)
    } catch {
      entryPendingRename = nil
      errorMessage = error.localizedDescription
      return
    }

    Task.detached(priority: .userInitiated) {
      do {
        try client.rename(from: entry.path, to: target)
        await MainActor.run {
          self.entryPendingRename = nil
          self.loadDirectory(path: self.currentPath)
        }
      } catch {
        await MainActor.run {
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
