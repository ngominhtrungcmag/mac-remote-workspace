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

  @MainActor
  func testRefreshCannotReplaceInFlightPinnedDirectoryRestore() async throws {
    let url = try XCTUnwrap(dbURL)
    let repository = try SQLiteHostRepository(databaseURL: url)
    let host = try repository.createHost(HostDraft(displayName: "SSH", address: "host.test", environment: .staging))
    let vm = SFTPBrowserViewModel(host: host, repositoryOpener: { try SQLiteHostRepository(databaseURL: url) },
      directoryLister: { _ in [] })

    vm.connectToPinnedDirectory("/backups")
    XCTAssertTrue(vm.isLoadingDirectory)
    XCTAssertFalse(vm.canBrowseDirectory)
    vm.loadDirectory(path: vm.currentPath)
    vm.loadDirectory(path: "/")
    vm.openDirectory(path: "/")
    for _ in 0..<100 where vm.isLoadingDirectory { try await Task.sleep(for: .milliseconds(10)) }
    XCTAssertEqual(vm.currentPath, "/backups")
    XCTAssertTrue(vm.hasLoadedDirectory)
  }

  @MainActor
  func testPinnedDirectoryFailureKeepsFilesAvailableForRecovery() async throws {
    let url = try XCTUnwrap(dbURL)
    let repository = try SQLiteHostRepository(databaseURL: url)
    let host = try repository.createHost(HostDraft(displayName: "SSH", address: "host.test", environment: .staging))
    let vm = SFTPBrowserViewModel(host: host, repositoryOpener: { try SQLiteHostRepository(databaseURL: url) },
      directoryLister: { path in
        if path != "/backups" { throw SFTPError.fileNotFound(path) }
        return [
          SFTPFileEntry(name: "daily", path: "/backups/daily", isDirectory: true, isSymlink: false, size: 0, permissions: "drwx------"),
          SFTPFileEntry(name: "notes", path: "/backups/notes", isDirectory: false, isSymlink: false, size: 0, permissions: "-rw-------"),
        ]
      })

    vm.connectToPinnedDirectory("/")
    for _ in 0..<100 where vm.isLoadingDirectory { try await Task.sleep(for: .milliseconds(10)) }
    XCTAssertTrue(vm.isConnected)
    XCTAssertEqual(vm.failedPinnedDirectory, "/")
    XCTAssertFalse(vm.hasLoadedDirectory)
    XCTAssertFalse(vm.canBrowseDirectory)
    vm.loadDirectory(path: "/backups")
    XCTAssertFalse(vm.isLoadingDirectory)

    let choices = try await vm.recoveryFolders(in: "/backups")
    XCTAssertEqual(choices.map(\.name), ["daily"])
    XCTAssertFalse(vm.hasLoadedDirectory)
    vm.openRecoveryDirectory("/backups")
    for _ in 0..<100 where vm.isLoadingDirectory { try await Task.sleep(for: .milliseconds(10)) }
    XCTAssertTrue(vm.isConnected)
    XCTAssertNil(vm.failedPinnedDirectory)
    XCTAssertTrue(vm.hasLoadedDirectory)
    XCTAssertEqual(vm.currentPath, "/backups")

    vm.connectToPinnedDirectory("/backups")
    for _ in 0..<100 where vm.isLoadingDirectory { try await Task.sleep(for: .milliseconds(10)) }
    XCTAssertEqual(vm.history, ["/backups"])
    XCTAssertFalse(vm.canNavigateBack)
  }

  @MainActor
  func testNativeSFTPTestsPinnedRestoreWithFixture() async throws {
    let environment = ProcessInfo.processInfo.environment
    guard let address = environment["MRW_NATIVE_SSH_HOST"], address == "127.0.0.1",
          let port = environment["MRW_NATIVE_SSH_PORT"].flatMap(Int.init),
          let username = environment["MRW_NATIVE_SSH_USER"],
          let root = environment["MRW_NATIVE_FIXTURE_ROOT"],
          let agentSocket = environment["MRW_NATIVE_AGENT_SOCK"] else {
      throw XCTSkip("Disposable loopback fixture is not configured.")
    }
    let previousSocket = environment["SSH_AUTH_SOCK"]
    setenv("SSH_AUTH_SOCK", agentSocket, 1)
    defer {
      if let previousSocket { setenv("SSH_AUTH_SOCK", previousSocket, 1) }
      else { unsetenv("SSH_AUTH_SOCK") }
    }
    let url = try XCTUnwrap(dbURL)
    let repository = try SQLiteHostRepository(databaseURL: url)
    let host = try repository.createHost(HostDraft(displayName: "Fixture", address: address, environment: .development, protocols: ["ssh"]))
    try repository.upsertSSHConnectionSettings(hostID: host.id, settings: .init(username: username, port: port, auth: .sshAgent))

    let fixture = URL(fileURLWithPath: root, isDirectory: true)
    let blog = fixture.appendingPathComponent("pin-blog-\(UUID())", isDirectory: true)
    let backups = fixture.appendingPathComponent("pin-backups-\(UUID())", isDirectory: true)
    for directory in [blog, backups] {
      try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
      try Data().write(to: directory.appendingPathComponent("marker"))
    }
    try repository.createTaskPin(name: "Maintain blog", hostID: host.id, remoteDirectory: blog.path)
    try repository.createTaskPin(name: "Check backups", hostID: host.id, remoteDirectory: backups.path)

    let endpoint = try XCTUnwrap(TaskPinEndpoint.load(hostID: host.id, repository: repository))
    let otherPort = port == 65535 ? 65534 : port + 1
    try repository.upsertSSHConnectionSettings(hostID: host.id, settings:
      .init(username: "different", port: otherPort, auth: .password))

    let trust = NativeSSHHostTrustService(knownHostsFileURL: fixture.appendingPathComponent("known_hosts"))
    let makeModel = {
      SFTPBrowserViewModel(host: host, trustService: trust, repositoryOpener: { try SQLiteHostRepository(databaseURL: url) })
    }
    for pin in try repository.listTaskPins() {
      let directory = try XCTUnwrap(pin.remoteDirectory)
      let model = makeModel()
      defer { model.disconnect() }
      XCTAssertFalse(model.isConnected)
      model.connectToPinnedDirectory(directory, settings: endpoint.settings)
      for _ in 0..<500 where model.isConnecting || model.isLoadingDirectory {
        try await Task.sleep(for: .milliseconds(20))
      }
      XCTAssertEqual(model.currentPath, directory)
      XCTAssertEqual(model.entries.map(\.name), ["marker"])
      XCTAssertNil(model.failedPinnedDirectory)
    }

    let missing = makeModel()
    defer { missing.disconnect() }
    let missingDirectory = fixture.appendingPathComponent("missing-\(UUID())").path
    missing.connectToPinnedDirectory(missingDirectory, settings: endpoint.settings)
    for _ in 0..<500 where missing.isConnecting || missing.isLoadingDirectory {
      try await Task.sleep(for: .milliseconds(20))
    }
    XCTAssertTrue(missing.isConnected)
    XCTAssertEqual(missing.failedPinnedDirectory, missingDirectory)
    missing.openRecoveryDirectory(backups.path)
    for _ in 0..<500 where missing.isLoadingDirectory { try await Task.sleep(for: .milliseconds(20)) }
    XCTAssertEqual(missing.currentPath, backups.path)
    XCTAssertNil(missing.failedPinnedDirectory)
  }

  @MainActor
  func testPinnedWindowRequestsAreScopedAndConsumedOnce() {
    let requests = SFTPPinOpenRequests()
    let host = HostRecord(id: "host", workspaceID: "workspace", displayName: "Host",
      address: "host.test", environment: .development, version: 1, protocols: ["ssh"])
    let settings = SSHConnectionSettings(username: "deploy", port: 2222, auth: .sshAgent)
    let endpoint = TaskPinEndpoint(host: host, settings: settings)
    let first = requests.request(endpoint: endpoint, directory: "/blog")
    let second = requests.request(endpoint: endpoint, directory: "/backups")
    XCTAssertEqual(SFTPPinOpenRequests.hostID(for: first), "host")
    XCTAssertEqual(SFTPPinOpenRequests.hostID(for: "host"), "host")
    XCTAssertNil(requests.consume(windowID: "host"))
    let request = requests.consume(windowID: second)
    XCTAssertEqual(request?.directory, "/backups")
    XCTAssertEqual(request?.endpoint, endpoint)
    XCTAssertEqual(requests.consume(windowID: first)?.directory, "/blog")
    XCTAssertNil(requests.consume(windowID: first))
  }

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
  func testOctalPermissionsParsing() {
    XCTAssertEqual(SFTPBrowserViewModel.octalPermissions(from: "-rwxr-xr-x"), "755")
    XCTAssertEqual(SFTPBrowserViewModel.octalPermissions(from: "drwxr-x---"), "750")
    XCTAssertEqual(SFTPBrowserViewModel.octalPermissions(from: "-rw-r--r--"), "644")
    XCTAssertEqual(SFTPBrowserViewModel.octalPermissions(from: nil), "644")
    XCTAssertEqual(SFTPBrowserViewModel.octalPermissions(from: "malformed"), "644")
  }

  @MainActor
  func testChangePermissionsRejectsInvalidMode() throws {
    let repo = try SQLiteHostRepository(databaseURL: dbURL)
    let host = try makeHost(in: repo)
    try repo.close()
    let vm = SFTPBrowserViewModel(host: host)
    let entry = SFTPFileEntry(name: "file", path: "/file", isDirectory: false, isSymlink: false, size: 0, permissions: "-rw-r--r--")
    vm.permissionsTarget = entry
    vm.changePermissions(for: entry, mode: "888")
    XCTAssertNotNil(vm.errorMessage)
    XCTAssertEqual(vm.permissionsTarget, entry)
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
  func testNewDirectoryLoadWinsOverSlowPreviousLoad() async throws {
    let repo = try SQLiteHostRepository(databaseURL: dbURL)
    let host = try makeHost(in: repo)
    try repo.close()
    let dbPath = dbURL!
    let started = expectation(description: "first listing started")
    let release = DispatchSemaphore(value: 0)
    let vm = SFTPBrowserViewModel(host: host, repositoryOpener: { try SQLiteHostRepository(databaseURL: dbPath) }, directoryLister: { path in
      if path == "/slow" { started.fulfill(); release.wait() }
      return [SFTPFileEntry(name: path, path: path, isDirectory: false, isSymlink: false, size: 0, permissions: "")]
    })
    vm.loadDirectory(path: "/slow")
    await fulfillment(of: [started], timeout: 5)
    vm.loadDirectory(path: "/fast")
    release.signal()
    for _ in 0..<100 where vm.isLoadingDirectory { try await Task.sleep(for: .milliseconds(10)) }
    XCTAssertEqual(vm.currentPath, "/fast")
    XCTAssertEqual(vm.entries.map(\.name), ["/fast"])
  }

  func testPaletteSearchMatchesDiacritics() {
    let workspace = WorkspaceRecord(id: "w", name: "Báo cáo")
    let results = PaletteResult.buildResults(hosts: [], workspaces: [workspace], groups: [], query: "bao cao")
    XCTAssertEqual(results.map(\.id), ["workspace:w"])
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

extension SFTPBrowserFixTests {
  @MainActor
  func testProxyJumpRejectsPasswordAuthentication() throws {
    let repo = try SQLiteHostRepository(databaseURL: dbURL)
    let host = try makeHost(in: repo)
    try repo.upsertSSHConnectionSettings(hostID: host.id, settings: SSHConnectionSettings(username: "user", port: 22, auth: .password, proxyJump: "jump.example"))
    try repo.close()
    let dbPath = dbURL!
    let vm = SFTPBrowserViewModel(host: host, repositoryOpener: { try SQLiteHostRepository(databaseURL: dbPath) })
    vm.password = "test"
    vm.connect()
    XCTAssertEqual(vm.validationError, AppLocalization.string("ProxyJump requires SSH agent authentication."))
    XCTAssertFalse(vm.isConnecting)
  }

  func testRemoteEditDigestAndCleanup() throws {
    let session = try SFTPRemoteEditSession()
    let directory = session.directoryURL
    let attributes = try FileManager.default.attributesOfItem(atPath: directory.path)
    XCTAssertEqual((attributes[.posixPermissions] as? NSNumber)?.intValue, 0o700)
    let file = directory.appendingPathComponent("file")
    try Data("before".utf8).write(to: file)
    let baseline = try SFTPRemoteEditSession.digest(file)
    try Data("after".utf8).write(to: file, options: .atomic)
    XCTAssertNotEqual(try SFTPRemoteEditSession.digest(file), baseline)
    session.cleanup()
    XCTAssertFalse(FileManager.default.fileExists(atPath: directory.path))
  }

  func testRemoteEditRejectsDirectoriesSymlinksAndLargeFiles() throws {
    let session = try SFTPRemoteEditSession()
    defer { session.cleanup() }
    XCTAssertThrowsError(try SFTPRemoteEditSession.digest(session.directoryURL))
    let file = session.directoryURL.appendingPathComponent("large")
    try Data(count: SFTPRemoteEditSession.maxSize + 1).write(to: file)
    XCTAssertThrowsError(try SFTPRemoteEditSession.digest(file))
    let link = session.directoryURL.appendingPathComponent("link")
    try FileManager.default.createSymbolicLink(at: link, withDestinationURL: file)
    XCTAssertThrowsError(try SFTPRemoteEditSession.digest(link))
  }
}


extension SFTPBrowserFixTests {
  func testRemoteEditWatchesInPlaceAndReplacementWrites() throws {
    let session = try SFTPRemoteEditSession()
    defer { session.cleanup() }
    let file = session.directoryURL.appendingPathComponent("file")
    try Data("before".utf8).write(to: file)
    let first = expectation(description: "in-place edit")
    let replaced = expectation(description: "atomic replacement")
    let last = expectation(description: "in-place edit on replacement")
    for expectation in [first, replaced, last] { expectation.assertForOverFulfill = false }
    try session.watch(file) {
      guard let text = try? String(contentsOf: file, encoding: .utf8) else { return }
      switch text {
      case "edit-1": first.fulfill()
      case "atomic": replaced.fulfill()
      case "edit-2": last.fulfill()
      default: break
      }
    }
    func writeInPlace(_ text: String) throws {
      let handle = try FileHandle(forWritingTo: file)
      defer { try? handle.close() }
      try handle.write(contentsOf: Data(text.utf8))
    }
    try writeInPlace("edit-1")
    wait(for: [first], timeout: 3)
    try Data("atomic".utf8).write(to: file, options: .atomic)
    wait(for: [replaced], timeout: 3)
    try writeInPlace("edit-2")
    wait(for: [last], timeout: 3)
  }
}

extension SFTPBrowserFixTests {
  @MainActor
  func testRemoteEditDisconnectRequiresDiscard() throws {
    let repo = try SQLiteHostRepository(databaseURL: dbURL)
    let host = try makeHost(in: repo)
    try repo.close()
    let vm = SFTPBrowserViewModel(host: host)
    let session = try SFTPRemoteEditSession()
    let file = session.directoryURL.appendingPathComponent("edit")
    try Data("before".utf8).write(to: file)
    try vm.remoteEdits.addSession(session, remotePath: "/edit", localURL: file)
    try Data("after".utf8).write(to: file)
    XCTAssertFalse(try XCTUnwrap(vm.pendingRemoteEdits.first).isModified)
    vm.requestDisconnect()
    XCTAssertTrue(vm.showingUnsavedEditsDisconnectAlert)
    XCTAssertTrue(FileManager.default.fileExists(atPath: file.path))
    XCTAssertEqual(try Data(contentsOf: file), Data("after".utf8))
    vm.forceDisconnectDiscardingEdits()
    XCTAssertFalse(FileManager.default.fileExists(atPath: file.path))
  }
  @MainActor
  func testUnmodifiedRemoteEditCanBeClosed() throws {
    let repo = try SQLiteHostRepository(databaseURL: dbURL)
    let host = try makeHost(in: repo)
    try repo.close()
    let vm = SFTPBrowserViewModel(host: host)
    let session = try SFTPRemoteEditSession()
    let file = session.directoryURL.appendingPathComponent("edit")
    try Data("before".utf8).write(to: file)
    try vm.remoteEdits.addSession(session, remotePath: "/edit", localURL: file)
    let edit = try XCTUnwrap(vm.pendingRemoteEdits.first)
    XCTAssertFalse(edit.isModified)
    vm.closeEditedFile(edit)
    XCTAssertTrue(vm.pendingRemoteEdits.isEmpty)
    XCTAssertFalse(FileManager.default.fileExists(atPath: file.path))
  }

  @MainActor
  func testCloseRefreshesModifiedRemoteEditBeforeDiscard() throws {
    let repo = try SQLiteHostRepository(databaseURL: dbURL)
    let host = try makeHost(in: repo)
    try repo.close()
    let vm = SFTPBrowserViewModel(host: host)
    let session = try SFTPRemoteEditSession()
    let file = session.directoryURL.appendingPathComponent("edit")
    try Data("before".utf8).write(to: file)
    try vm.remoteEdits.addSession(session, remotePath: "/edit", localURL: file)
    let edit = try XCTUnwrap(vm.pendingRemoteEdits.first)
    try Data("after".utf8).write(to: file)
    XCTAssertFalse(try XCTUnwrap(vm.pendingRemoteEdits.first).isModified)
    vm.closeEditedFile(edit)
    XCTAssertEqual(try Data(contentsOf: file), Data("after".utf8))
    let modified = try XCTUnwrap(vm.pendingRemoteEdits.first)
    XCTAssertTrue(modified.isModified)
    vm.discardEditedFile(modified)
    XCTAssertTrue(vm.pendingRemoteEdits.isEmpty)
    XCTAssertFalse(FileManager.default.fileExists(atPath: file.path))
  }

}

extension SFTPBrowserFixTests {
  @MainActor
  private func editFixture() throws -> (SFTPRemoteEditCoordinator, SFTPPendingRemoteEdit, URL) {
    let remote = tempDir.appendingPathComponent("remote")
    try Data("original".utf8).write(to: remote)
    let session = try SFTPRemoteEditSession()
    let local = session.directoryURL.appendingPathComponent("edit")
    try Data(contentsOf: remote).write(to: local)
    let coordinator = SFTPRemoteEditCoordinator()
    try coordinator.addSession(session, remotePath: "/remote", localURL: local)
    try Data("local edit".utf8).write(to: local)
    coordinator.refreshModified()
    return (coordinator, try XCTUnwrap(coordinator.edits.first), remote)
  }

  @MainActor
  private func waitForEdit(_ coordinator: SFTPRemoteEditCoordinator) async throws {
    for _ in 0..<500 {
      if coordinator.uploadingEditIDs.isEmpty { return }
      try await Task.sleep(for: .milliseconds(10))
    }
    XCTFail("Remote edit operation did not finish")
  }

  @MainActor
  func testMatchingRemoteRequiresConsentAndCancelPreservesBothFiles() async throws {
    let (coordinator, edit, remote) = try editFixture()
    defer { coordinator.discardAll() }
    let upload: @Sendable (URL, String, Bool) throws -> Void = { local, _, _ in
      try Data(contentsOf: local).write(to: remote)
    }
    coordinator.commit(edit, path: edit.remotePath, overwrite: true, upload: upload)
    XCTAssertTrue(coordinator.uploadingEditIDs.isEmpty)
    coordinator.prepare(edit) { _, directory in
      let destination = directory.appendingPathComponent("remote")
      try FileManager.default.copyItem(at: remote, to: destination)
      return destination
    }
    try await waitForEdit(coordinator)
    guard case .confirmOverwrite = coordinator.pendingUploadDecision else { return XCTFail("Expected overwrite confirmation") }
    XCTAssertTrue(AppLocalization.string("SFTP cannot prevent another writer from changing the remote file during upload. Overwriting may lose those changes.").contains("SFTP"))
    coordinator.pendingUploadDecision = nil
    coordinator.commit(edit, path: edit.remotePath, overwrite: true, upload: upload)
    XCTAssertEqual(try String(contentsOf: remote, encoding: .utf8), "original")
    XCTAssertEqual(try String(contentsOf: edit.localURL, encoding: .utf8), "local edit")
  }

  @MainActor
  func testConcurrentRemoteChangeRequiresConflictDecisionAndPreservesFiles() async throws {
    let (coordinator, edit, remote) = try editFixture()
    defer { coordinator.discardAll() }
    try Data("concurrent revision".utf8).write(to: remote)
    coordinator.prepare(edit) { _, directory in
      let destination = directory.appendingPathComponent("remote")
      try FileManager.default.copyItem(at: remote, to: destination)
      return destination
    }
    try await waitForEdit(coordinator)
    guard case .remoteChangedConflict = coordinator.pendingUploadDecision else { return XCTFail("Expected conflict") }
    coordinator.pendingUploadDecision = nil
    coordinator.commit(edit, path: edit.remotePath, overwrite: true) { local, _, _ in
      try Data(contentsOf: local).write(to: remote)
    }
    XCTAssertEqual(try String(contentsOf: remote, encoding: .utf8), "concurrent revision")
    XCTAssertEqual(try String(contentsOf: edit.localURL, encoding: .utf8), "local edit")
  }

  @MainActor
  func testDeletedRemoteOffersSaveAsAndPreservesLocalEdit() async throws {
    let (coordinator, edit, _) = try editFixture()
    defer { coordinator.discardAll() }
    coordinator.prepare(edit) { path, _ in throw SFTPError.fileNotFound(path) }
    try await waitForEdit(coordinator)
    guard case .remoteDeletedConflict = coordinator.pendingUploadDecision else { return XCTFail("Expected deleted-file recovery") }
    XCTAssertNil(coordinator.errorMessage)
    XCTAssertEqual(try String(contentsOf: edit.localURL, encoding: .utf8), "local edit")
    let target = tempDir.appendingPathComponent("new")
    coordinator.commit(edit, path: "/new", overwrite: false) { local, path, overwrite in
      guard path == "/new", !overwrite else { throw SFTPError.remoteError("unsafe upload") }
      try FileManager.default.copyItem(at: local, to: target)
    }
    try await waitForEdit(coordinator)
    XCTAssertNil(coordinator.errorMessage)
    XCTAssertEqual(try String(contentsOf: target, encoding: .utf8), "local edit")
    XCTAssertEqual(try String(contentsOf: edit.localURL, encoding: .utf8), "local edit")
  }

  @MainActor
  func testDeletedOriginalUploadCollisionRefreshesConflict() async throws {
    let (coordinator, edit, remote) = try editFixture()
    defer { coordinator.discardAll() }
    try FileManager.default.removeItem(at: remote)
    let download: @Sendable (String, URL) throws -> URL = { path, directory in
      guard FileManager.default.fileExists(atPath: remote.path) else { throw SFTPError.fileNotFound(path) }
      let destination = directory.appendingPathComponent("remote")
      try FileManager.default.copyItem(at: remote, to: destination)
      return destination
    }
    coordinator.prepare(edit, download: download)
    try await waitForEdit(coordinator)
    guard case .remoteDeletedConflict = coordinator.pendingUploadDecision else { return XCTFail("Expected deleted conflict") }
    coordinator.commit(edit, path: edit.remotePath, overwrite: true, download: download) { _, path, overwrite in
      try Data("concurrent revision".utf8).write(to: remote)
      guard !overwrite else { throw SFTPError.remoteError("Upload attempted overwrite") }
      throw SFTPError.collision(path)
    }
    try await waitForEdit(coordinator)
    guard case .remoteChangedConflict = coordinator.pendingUploadDecision else { return XCTFail("Expected refreshed conflict") }
    XCTAssertNil(coordinator.errorMessage)
    XCTAssertEqual(try String(contentsOf: remote, encoding: .utf8), "concurrent revision")
    XCTAssertEqual(try String(contentsOf: edit.localURL, encoding: .utf8), "local edit")
  }

  @MainActor
  func testSaveAsUsesNoOverwriteAndPreservesOriginal() async throws {
    let (coordinator, edit, remote) = try editFixture()
    defer { coordinator.discardAll() }
    let target = tempDir.appendingPathComponent("new")
    coordinator.commit(edit, path: "/new", overwrite: false) { local, path, overwrite in
      guard path == "/new", !overwrite else { throw SFTPError.remoteError("unsafe upload") }
      try FileManager.default.copyItem(at: local, to: target)
    }
    try await waitForEdit(coordinator)
    XCTAssertNil(coordinator.errorMessage)
    XCTAssertEqual(try String(contentsOf: target, encoding: .utf8), "local edit")
    XCTAssertEqual(try String(contentsOf: remote, encoding: .utf8), "original")
  }

  @MainActor
  func testOverwriteRechecksRevisionReviewedInDialog() async throws {
    let (coordinator, edit, remote) = try editFixture()
    defer { coordinator.discardAll() }
    let download: @Sendable (String, URL) throws -> URL = { _, directory in
      let destination = directory.appendingPathComponent("remote")
      try FileManager.default.copyItem(at: remote, to: destination)
      return destination
    }
    let upload: @Sendable (URL, String, Bool) throws -> Void = { local, _, _ in
      try Data(contentsOf: local).write(to: remote)
    }
    coordinator.prepare(edit, download: download)
    try await waitForEdit(coordinator)
    guard case .confirmOverwrite = coordinator.pendingUploadDecision else { return XCTFail("Expected confirmation") }
    try Data("newer revision".utf8).write(to: remote)
    coordinator.commit(edit, path: edit.remotePath, overwrite: true, download: download, upload: upload)
    try await waitForEdit(coordinator)
    XCTAssertEqual(try String(contentsOf: remote, encoding: .utf8), "newer revision")
    XCTAssertEqual(try String(contentsOf: edit.localURL, encoding: .utf8), "local edit")
    guard case .remoteChangedConflict = coordinator.pendingUploadDecision else { return XCTFail("Expected refreshed conflict") }
    coordinator.commit(edit, path: edit.remotePath, overwrite: true, download: download, upload: upload)
    try await waitForEdit(coordinator)
    XCTAssertEqual(try String(contentsOf: remote, encoding: .utf8), "local edit")
  }

  @MainActor
  func testOverwriteRefreshesDecisionWhenRemoteIsDeleted() async throws {
    let (coordinator, edit, remote) = try editFixture()
    defer { coordinator.discardAll() }
    let download: @Sendable (String, URL) throws -> URL = { path, directory in
      guard FileManager.default.fileExists(atPath: remote.path) else { throw SFTPError.fileNotFound(path) }
      let destination = directory.appendingPathComponent("remote")
      try FileManager.default.copyItem(at: remote, to: destination)
      return destination
    }
    coordinator.prepare(edit, download: download)
    try await waitForEdit(coordinator)
    try FileManager.default.removeItem(at: remote)
    coordinator.commit(edit, path: edit.remotePath, overwrite: true, download: download) { local, _, _ in
      try Data(contentsOf: local).write(to: remote)
    }
    try await waitForEdit(coordinator)
    guard case .remoteDeletedConflict = coordinator.pendingUploadDecision else { return XCTFail("Expected deleted conflict") }
    XCTAssertFalse(FileManager.default.fileExists(atPath: remote.path))
    XCTAssertEqual(try String(contentsOf: edit.localURL, encoding: .utf8), "local edit")
  }

  @MainActor
  func testExplicitOverwriteUpdatesRemoteAndBaseline() async throws {
    let (coordinator, edit, remote) = try editFixture()
    defer { coordinator.discardAll() }
    coordinator.prepare(edit) { _, directory in
      let destination = directory.appendingPathComponent("remote")
      try FileManager.default.copyItem(at: remote, to: destination)
      return destination
    }
    try await waitForEdit(coordinator)
    guard case .confirmOverwrite = coordinator.pendingUploadDecision else { return XCTFail("Expected confirmation") }
    coordinator.commit(edit, path: edit.remotePath, overwrite: true, download: { _, directory in
      let destination = directory.appendingPathComponent("remote")
      try FileManager.default.copyItem(at: remote, to: destination)
      return destination
    }) { local, path, overwrite in
      guard path == "/remote", overwrite else { throw SFTPError.remoteError("wrong upload") }
      try Data(contentsOf: local).write(to: remote)
    }
    try await waitForEdit(coordinator)
    XCTAssertNil(coordinator.errorMessage)
    XCTAssertEqual(try String(contentsOf: remote, encoding: .utf8), "local edit")
    XCTAssertEqual(coordinator.edits.first?.baselineSHA256, try SFTPRemoteEditSession.digest(edit.localURL))
    XCTAssertFalse(try XCTUnwrap(coordinator.edits.first).isModified)
  }

  @MainActor
  func testUploadFailureAndCancellationRetainLocalEditAndClearUploading() async throws {
    for error in [SFTPError.remoteError("failure"), .cancelled] {
      let (coordinator, edit, remote) = try editFixture()
      coordinator.commit(edit, path: "/new", overwrite: false) { _, _, _ in throw error }
      try await waitForEdit(coordinator)
      XCTAssertTrue(coordinator.uploadingEditIDs.isEmpty)
      XCTAssertEqual(try String(contentsOf: edit.localURL, encoding: .utf8), "local edit")
      XCTAssertEqual(try String(contentsOf: remote, encoding: .utf8), "original")
      coordinator.discardAll()
      try FileManager.default.removeItem(at: remote)
    }
  }
}
