import AppCore
import Foundation
import XCTest
@testable import MacRemoteWorkspace

private final class StubPasswordAuthService: SSHPasswordAuthenticationServiceProtocol, @unchecked Sendable {
  var savedRecordToReturn: CredentialRefRecord?
  var ephemeralToReturn: KeychainCredentialReference? = KeychainCredentialReference(
    service: SSHPasswordAuthenticationService.ephemeralService,
    account: "ephemeral-test"
  )
  private(set) var cleanedUpReferences: [KeychainCredentialReference] = []

  func preparePasswordAuthentication(
    secret: ProtectedSecret,
    saveToKeychain: Bool,
    label: String?,
    defaultLabel: String
  ) throws -> PreparedPasswordAuthentication {
    if saveToKeychain, let saved = savedRecordToReturn {
      let ref = KeychainCredentialReference.decode(saved.keychainItemID)!
      return PreparedPasswordAuthentication(
        authentication: .keychainAskpass(service: ref.service, account: ref.account, identityFile: nil),
        ephemeralReference: nil,
        savedRecord: saved
      )
    }
    let ref = ephemeralToReturn ?? KeychainCredentialReference(
      service: SSHPasswordAuthenticationService.ephemeralService,
      account: UUID().uuidString.lowercased()
    )
    return PreparedPasswordAuthentication(
      authentication: .keychainAskpass(service: ref.service, account: ref.account, identityFile: nil),
      ephemeralReference: ref,
      savedRecord: nil
    )
  }

  func cleanupEphemeralCredential(_ reference: KeychainCredentialReference) {
    cleanedUpReferences.append(reference)
  }
}

/// Regression tests for SFTP browser view model defects SSH-05, SSH-10, and SSH-14.
final class SFTPBrowserFixTests: XCTestCase {
  private var tempDir: URL!
  private var dbURL: URL!

  override func setUpWithError() throws {
    try super.setUpWithError()
    tempDir = FileManager.default.temporaryDirectory
      .appendingPathComponent("mrw-sftp-vm-test-\(UUID().uuidString)")
    try FileManager.default.createDirectory(
      at: tempDir,
      withIntermediateDirectories: true,
      attributes: [.posixPermissions: 0o700]
    )
    dbURL = tempDir.appendingPathComponent("metadata.sqlite")
  }

  override func tearDownWithError() throws {
    if let dir = tempDir {
      try? FileManager.default.removeItem(at: dir)
    }
    try super.tearDownWithError()
  }

  private func makeHost(in repository: SQLiteHostRepository) throws -> HostRecord {
    try repository.createHost(
      HostDraft(
        displayName: "Prod Box",
        address: "10.0.0.10",
        environment: .staging,
        tags: [],
        protocols: ["ssh"]
      )
    )
  }

  @MainActor
  func testSearchMatchesDiacriticsAndCase() async throws {
    let repo = try SQLiteHostRepository(databaseURL: dbURL)
    let host = try makeHost(in: repo)
    try repo.close()
    let dbPath = dbURL!
    let report = SFTPFileEntry(name: "Báo cáo.pdf", path: "/Báo cáo.pdf", isDirectory: false, isSymlink: false, size: 0, permissions: "")
    let other = SFTPFileEntry(name: "other.txt", path: "/other.txt", isDirectory: false, isSymlink: false, size: 0, permissions: "")
    let vm = SFTPBrowserViewModel(host: host, repositoryOpener: { try SQLiteHostRepository(databaseURL: dbPath) }, directoryLister: { _ in [report, other] })
    await vm.openEntry(SFTPFileEntry(name: "folder", path: "/folder", isDirectory: true, isSymlink: false, size: 0, permissions: ""))

    vm.searchQuery = "bao cao"
    XCTAssertEqual(vm.filteredEntries, [report])
    vm.searchQuery = "BÁO"
    XCTAssertEqual(vm.filteredEntries, [report])
  }

  @MainActor
  func testUploadRoutesFolderAsSingleTransfer() throws {
    let repo = try SQLiteHostRepository(databaseURL: dbURL)
    let host = try makeHost(in: repo)
    try repo.close()
    let knownHosts = tempDir.appendingPathComponent("known_hosts")
    let socket = tempDir.appendingPathComponent("agent.sock")
    try Data().write(to: knownHosts)
    try Data().write(to: socket)
    let client = try NativeSFTPClient(configuration: NativeSSHConfiguration(host: "127.0.0.1", username: "user",
      knownHostsFileURL: knownHosts, authentication: .agent(socketURL: socket)))
    let dbPath = dbURL!
    let vm = SFTPBrowserViewModel(host: host, repositoryOpener: { try SQLiteHostRepository(databaseURL: dbPath) })
    vm.setClientForTesting(client)
    let folder = tempDir.appendingPathComponent("My Folder")
    try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: false)
    let queue = SFTPTransferQueue()
    vm.upload(localURL: folder, queue: queue)
    XCTAssertEqual(queue.items.count, 1)
    XCTAssertTrue(queue.items[0].isFolder)
    XCTAssertEqual(queue.items[0].destinationDescription, "/My Folder")
    queue.cancelTransfer(id: queue.items[0].id)
  }

  // MARK: - SSH-05: Password connect must not overwrite saved preset auth mode

  @MainActor
  func testOneTimePasswordConnectDoesNotOverwriteExistingAgentPreset() throws {
    let repo = try SQLiteHostRepository(databaseURL: dbURL)
    let host = try makeHost(in: repo)
    let initialPreset = SSHConnectionSettings(
      username: "alice",
      port: 2222,
      auth: .sshAgent,
      credentialID: nil,
      keyFilePath: "~/.ssh/id_ed25519",
      proxyJump: "bastion.example.com"
    )
    try repo.upsertSSHConnectionSettings(hostID: host.id, settings: initialPreset)
    try repo.close()

    let authService = StubPasswordAuthService()
    let dbPath = dbURL!
    let vm = SFTPBrowserViewModel(
      host: host,
      repositoryOpener: { try SQLiteHostRepository(databaseURL: dbPath) },
      passwordAuthService: authService
    )

    XCTAssertEqual(vm.username, "alice")
    XCTAssertEqual(vm.portString, "2222")
    XCTAssertEqual(vm.authMethod, .agent)

    // User switches to one-time password in SFTP without ticking Save to Keychain.
    vm.authMethod = .password
    vm.password = "s3cr3t"
    vm.savePasswordToKeychain = false
    vm.username = "bob"
    vm.portString = "2200"

    _ = try vm.buildAuthentication()

    let verifyRepo = try SQLiteHostRepository(databaseURL: dbURL)
    defer { try? verifyRepo.close() }
    let afterPreset = try XCTUnwrap(verifyRepo.sshConnectionSettings(hostID: host.id))
    // Auth mode, username, port, keyFilePath, and proxyJump on the saved preset must be untouched.
    XCTAssertEqual(afterPreset, initialPreset)
  }

  @MainActor
  func testSavingPasswordToKeychainPreservesExistingAgentPreset() throws {
    let repo = try SQLiteHostRepository(databaseURL: dbURL)
    let host = try makeHost(in: repo)
    let savedCred = try repo.createCredentialRef(
      label: "Prod Password",
      kind: .password,
      keychainItemID: KeychainCredentialReference(
        service: "com.macremoteworkspace.credentials",
        account: UUID().uuidString.lowercased()
      ).encoded
    )
    let initialPreset = SSHConnectionSettings(
      username: "alice",
      port: 22,
      auth: .sshAgent,
      credentialID: nil,
      keyFilePath: "~/.ssh/id_ed25519",
      proxyJump: nil
    )
    try repo.upsertSSHConnectionSettings(hostID: host.id, settings: initialPreset)
    try repo.close()

    let authService = StubPasswordAuthService()
    authService.savedRecordToReturn = savedCred
    let dbPath = dbURL!
    let vm = SFTPBrowserViewModel(
      host: host,
      repositoryOpener: { try SQLiteHostRepository(databaseURL: dbPath) },
      passwordAuthService: authService
    )

    vm.authMethod = .password
    vm.password = "s3cr3t"
    vm.savePasswordToKeychain = true

    _ = try vm.buildAuthentication()

    let verifyRepo = try SQLiteHostRepository(databaseURL: dbURL)
    defer { try? verifyRepo.close() }
    let afterPreset = try XCTUnwrap(verifyRepo.sshConnectionSettings(hostID: host.id))
    // Saving a typed password leaves the existing non-password preset untouched.
    XCTAssertEqual(afterPreset.auth, .sshAgent)
    XCTAssertEqual(afterPreset, initialPreset)
  }

  @MainActor
  func testSavingPasswordToKeychainWithoutPriorNonPasswordPresetSetsKeychainCredentialAuth() throws {
    let repo = try SQLiteHostRepository(databaseURL: dbURL)
    let host = try makeHost(in: repo)
    let savedCred = try repo.createCredentialRef(
      label: "Saved SFTP Password",
      kind: .password,
      keychainItemID: KeychainCredentialReference(
        service: "com.macremoteworkspace.credentials",
        account: UUID().uuidString.lowercased()
      ).encoded
    )
    try repo.close()

    let authService = StubPasswordAuthService()
    authService.savedRecordToReturn = savedCred
    let dbPath = dbURL!
    let vm = SFTPBrowserViewModel(
      host: host,
      repositoryOpener: { try SQLiteHostRepository(databaseURL: dbPath) },
      passwordAuthService: authService
    )

    vm.authMethod = .password
    vm.password = "s3cr3t"
    vm.savePasswordToKeychain = true
    vm.username = "deploy"
    vm.portString = "2222"

    _ = try vm.buildAuthentication()

    let verifyRepo = try SQLiteHostRepository(databaseURL: dbURL)
    defer { try? verifyRepo.close() }
    let afterPreset = try XCTUnwrap(verifyRepo.sshConnectionSettings(hostID: host.id))
    XCTAssertEqual(afterPreset.auth, .keychainCredential)
    XCTAssertEqual(afterPreset.credentialID, savedCred.id)
    XCTAssertTrue(afterPreset.canConnectWithoutPrompt)
  }

  @MainActor
  func testExplicitKeychainChoicePersistsSettingsAndReopens() throws {
    let repo = try SQLiteHostRepository(databaseURL: dbURL)
    let host = try makeHost(in: repo)
    let credential = try repo.createCredentialRef(label: "Key", kind: .password,
      keychainItemID: KeychainCredentialReference(service: "test", account: "key").encoded)
    try repo.close()
    let path = dbURL!
    let vm = SFTPBrowserViewModel(host: host, repositoryOpener: { try SQLiteHostRepository(databaseURL: path) })
    vm.authMethod = .keychain
    vm.selectedCredentialID = credential.id
    vm.username = "deploy"
    vm.portString = "2222"
    vm.keyFilePath = "~/.ssh/deploy"
    _ = try vm.buildAuthentication()
    let reopened = SFTPBrowserViewModel(host: host, repositoryOpener: { try SQLiteHostRepository(databaseURL: path) })
    XCTAssertEqual(reopened.username, "deploy")
    XCTAssertEqual(reopened.portString, "2222")
    XCTAssertEqual(reopened.keyFilePath, "~/.ssh/deploy")
    XCTAssertEqual(reopened.selectedCredentialID, credential.id)
    XCTAssertEqual(reopened.authMethod, .keychain)
  }

  @MainActor
  func testExplicitAgentChoicePersistsSettingsAndReopens() throws {
    let originalSocket = ProcessInfo.processInfo.environment["SSH_AUTH_SOCK"]
    // buildAuthentication validates existence; this test never launches SSH.
    setenv("SSH_AUTH_SOCK", tempDir.path, 1)
    defer {
      if let originalSocket { setenv("SSH_AUTH_SOCK", originalSocket, 1) }
      else { unsetenv("SSH_AUTH_SOCK") }
    }
    let repo = try SQLiteHostRepository(databaseURL: dbURL)
    let host = try makeHost(in: repo)
    try repo.close()
    let path = dbURL!
    let vm = SFTPBrowserViewModel(host: host, repositoryOpener: { try SQLiteHostRepository(databaseURL: path) })
    vm.authMethod = .agent
    vm.username = "agent-user"
    vm.portString = "2200"
    vm.keyFilePath = "~/.ssh/agent-key"
    _ = try vm.buildAuthentication()
    let reopened = SFTPBrowserViewModel(host: host, repositoryOpener: { try SQLiteHostRepository(databaseURL: path) })
    XCTAssertEqual(reopened.username, "agent-user")
    XCTAssertEqual(reopened.portString, "2200")
    XCTAssertEqual(reopened.keyFilePath, "~/.ssh/agent-key")
    XCTAssertEqual(reopened.authMethod, .agent)
  }

  @MainActor
  func testSavedPasswordUpdatesUsernameAndPortOfPasswordPreset() throws {
    let repo = try SQLiteHostRepository(databaseURL: dbURL)
    let host = try makeHost(in: repo)
    let credential = try repo.createCredentialRef(label: "Password", kind: .password,
      keychainItemID: KeychainCredentialReference(service: "test", account: "password").encoded)
    try repo.upsertSSHConnectionSettings(hostID: host.id, settings: SSHConnectionSettings(
      username: "alice", port: 22, auth: .password, keyFilePath: "key", proxyJump: "jump"))
    try repo.close()
    let path = dbURL!
    let service = StubPasswordAuthService()
    service.savedRecordToReturn = credential
    let vm = SFTPBrowserViewModel(host: host,
      repositoryOpener: { try SQLiteHostRepository(databaseURL: path) }, passwordAuthService: service)
    vm.username = "bob"
    vm.portString = "2222"
    vm.password = "test"
    vm.savePasswordToKeychain = true
    _ = try vm.buildAuthentication()
    let verify = try SQLiteHostRepository(databaseURL: path)
    defer { try? verify.close() }
    let preset = try XCTUnwrap(verify.sshConnectionSettings(hostID: host.id))
    XCTAssertEqual(preset.username, "bob")
    XCTAssertEqual(preset.port, 2222)
    XCTAssertEqual(preset.auth, .keychainCredential)
    XCTAssertEqual(preset.credentialID, credential.id)
    XCTAssertEqual(preset.keyFilePath, "key")
    XCTAssertEqual(preset.proxyJump, "jump")
  }

  @MainActor
  func testSymlinkErrorsArePresentedAndCancellationIsSuppressed() async throws {
    let repo = try SQLiteHostRepository(databaseURL: dbURL)
    let host = try makeHost(in: repo)
    try repo.close()
    let path = dbURL!
    let errors: [SFTPError] = [.permissionDenied("/link"), .remoteError("Authentication failed"),
      .remoteError("SFTP listing contains an invalid or unsupported filename."), .cancelled]
    for error in errors {
      let vm = SFTPBrowserViewModel(host: host,
        repositoryOpener: { try SQLiteHostRepository(databaseURL: path) },
        directoryLister: { _ in throw error })
      var selected = false
      await vm.openEntry(SFTPFileEntry(name: "link", path: "/link", isDirectory: false,
        isSymlink: true, size: 0, permissions: "lrwxr-xr-x")) { _ in selected = true }
      XCTAssertFalse(selected)
      XCTAssertFalse(vm.isLoadingDirectory)
      XCTAssertEqual(vm.errorMessage, error == .cancelled ? nil : error.localizedDescription)
    }
  }

  // MARK: - SSH-14: Repository is opened per operation and closed (checkpointing WAL)

  @MainActor
  func testViewModelClosesRepositoryAfterEachOperation() throws {
    let repo = try SQLiteHostRepository(databaseURL: dbURL)
    let host = try makeHost(in: repo)
    try repo.close()

    let dbPath = dbURL!
    let tracker = RepositoryTracker()
    let vm = SFTPBrowserViewModel(
      host: host,
      repositoryOpener: {
        let r = try SQLiteHostRepository(databaseURL: dbPath)
        tracker.record(r)
        return r
      },
      passwordAuthService: StubPasswordAuthService()
    )

    vm.loadCredentials()
    XCTAssertFalse(tracker.isEmpty)
    // Retain instances so deinitialization cannot satisfy the explicit-close assertion.
    for repository in tracker.repositories {
      XCTAssertThrowsError(try repository.listCredentialRefs()) { error in
        guard case SQLiteRepositoryError.closed = error else {
          return XCTFail("Expected explicitly closed repository, got \(error)")
        }
      }
    }
  }

  // MARK: - SSH-10: Opening a symlink attempts directory listing and falls back to file on failure

  @MainActor
  func testOpenSymlinkEntersDirectoryWhenListingSucceedsAndFallsBackToFileWhenListingFails() async throws {
    let repo = try SQLiteHostRepository(databaseURL: dbURL)
    let host = try makeHost(in: repo)
    try repo.close()

    let dbPath = dbURL!
    let childEntry = SFTPFileEntry(
      name: "index.html",
      path: "/var/www/current/index.html",
      isDirectory: false,
      isSymlink: false,
      size: 128,
      permissions: "-rw-r--r--"
    )
    let vm = SFTPBrowserViewModel(
      host: host,
      repositoryOpener: { try SQLiteHostRepository(databaseURL: dbPath) },
      passwordAuthService: StubPasswordAuthService(),
      directoryLister: { path in
        if path == "/var/www/current" {
          return [childEntry]
        }
        throw SFTPError.remoteError("not a directory")
      }
    )

    let dirSymlink = SFTPFileEntry(
      name: "current",
      path: "/var/www/current",
      isDirectory: false,
      isSymlink: true,
      size: 18,
      permissions: "lrwxr-xr-x",
      symlinkTarget: "/srv/releases/2026"
    )

    var fallbackFile: SFTPFileEntry?
    await vm.openEntry(dirSymlink, onFileSelected: { fallbackFile = $0 })
    XCTAssertNil(fallbackFile)
    XCTAssertEqual(vm.currentPath, "/var/www/current")
    XCTAssertEqual(vm.entries, [childEntry])
    XCTAssertEqual(vm.history.last, "/var/www/current")

    let fileSymlink = SFTPFileEntry(
      name: "README.link",
      path: "/var/www/current/README.link",
      isDirectory: false,
      isSymlink: true,
      size: 10,
      permissions: "lrwxr-xr-x",
      symlinkTarget: "/srv/README.md"
    )
    await vm.openEntry(fileSymlink, onFileSelected: { fallbackFile = $0 })
    XCTAssertEqual(fallbackFile, fileSymlink)
    // Current directory and entries remain unchanged when symlink is a file.
    XCTAssertEqual(vm.currentPath, "/var/www/current")
    XCTAssertEqual(vm.entries, [childEntry])
    XCTAssertNil(vm.errorMessage)
  }
}

private final class RepositoryTracker: @unchecked Sendable {
  var repositories: [SQLiteHostRepository] = []
  func record(_ repo: SQLiteHostRepository) { repositories.append(repo) }
  var isEmpty: Bool { repositories.isEmpty }
}
