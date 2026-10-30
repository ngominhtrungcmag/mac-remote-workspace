import Foundation
import XCTest
@testable import AppCore

final class NativeSFTPTests: XCTestCase {
  private var tempDir: URL!

  override func setUpWithError() throws {
    try super.setUpWithError()
    tempDir = FileManager.default.temporaryDirectory
      .appendingPathComponent("mrw-sftp-test-\(UUID().uuidString)")
    try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
  }

  override func tearDownWithError() throws {
    if let dir = tempDir {
      try? FileManager.default.removeItem(at: dir)
    }
    try super.tearDownWithError()
  }

  // MARK: - Path Sanitization Tests (TC-008 / FR-009)

  func testSanitizeRemotePathNormalizesAndRejectsControlCharacters() throws {
    XCTAssertEqual(try NativeSFTPClient.sanitizeRemotePath("/"), "/")
    XCTAssertEqual(try NativeSFTPClient.sanitizeRemotePath("/var/log/"), "/var/log")
    XCTAssertEqual(try NativeSFTPClient.sanitizeRemotePath("/home/user/file.txt"), "/home/user/file.txt")
    XCTAssertEqual(try NativeSFTPClient.sanitizeRemotePath("  /etc/ssh  "), "/etc/ssh")

    // Empty or whitespace
    XCTAssertThrowsError(try NativeSFTPClient.sanitizeRemotePath("")) { err in
      guard case SFTPError.invalidPath = err else { return XCTFail("Expected invalidPath, got \(err)") }
    }
    XCTAssertThrowsError(try NativeSFTPClient.sanitizeRemotePath("   ")) { err in
      guard case SFTPError.invalidPath = err else { return XCTFail("Expected invalidPath, got \(err)") }
    }

    // NUL byte and newline injection
    XCTAssertThrowsError(try NativeSFTPClient.sanitizeRemotePath("/path/with\0null")) { err in
      guard case SFTPError.invalidPath = err else { return XCTFail("Expected invalidPath, got \(err)") }
    }
    XCTAssertThrowsError(try NativeSFTPClient.sanitizeRemotePath("/path/with\nnewline")) { err in
      guard case SFTPError.invalidPath = err else { return XCTFail("Expected invalidPath, got \(err)") }
    }
    XCTAssertThrowsError(try NativeSFTPClient.sanitizeRemotePath("/path/with\rcarriage")) { err in
      guard case SFTPError.invalidPath = err else { return XCTFail("Expected invalidPath, got \(err)") }
    }
  }

  // MARK: - Output Parser Tests (FR-009)

  func testParseListingOutputExtractsMetadataAndSortsDirectoriesFirst() {
    let rawOutput = """
    sftp> cd "/tmp"
    sftp> ls -la
    drwxrwxrwt   30 root     wheel         960 Oct 30 19:40 .
    drwxr-xr-x    6 root     wheel         192 Oct 28 14:40 ..
    -rw-r--r--    1 trungnm  staff        1024 Oct 30 19:45 test file.txt
    drwxr-xr-x    2 trungnm  staff          64 Oct 30 19:46 folder1
    lrwxr-xr-x    1 trungnm  staff          12 Oct 30 19:47 symlink_entry -> /var/folders
    -rwxr-xr-x@   1 trungnm  staff       12345 Oct 30  2024 script.sh
    """

    let entries = NativeSFTPClient.parseListingOutput(rawOutput, inDirectory: "/tmp")
    XCTAssertEqual(entries.count, 4)

    // First entry must be the directory: folder1
    XCTAssertEqual(entries[0].name, "folder1")
    XCTAssertTrue(entries[0].isDirectory)
    XCTAssertFalse(entries[0].isSymlink)
    XCTAssertEqual(entries[0].path, "/tmp/folder1")
    XCTAssertEqual(entries[0].size, 64)

    // Next entries are sorted alphabetically: script.sh, symlink_entry, test file.txt
    XCTAssertEqual(entries[1].name, "script.sh")
    XCTAssertFalse(entries[1].isDirectory)
    XCTAssertEqual(entries[1].size, 12345)

    XCTAssertEqual(entries[2].name, "symlink_entry")
    XCTAssertTrue(entries[2].isSymlink)
    XCTAssertEqual(entries[2].symlinkTarget, "/var/folders")

    XCTAssertEqual(entries[3].name, "test file.txt")
    XCTAssertFalse(entries[3].isDirectory)
    XCTAssertEqual(entries[3].size, 1024)
  }

  // MARK: - Safe Transfer Collision Tests (TC-010 / FR-010)

  func testSafeDownloadCollisionCheckPreventsSilentOverwrite() throws {
    let dummyFile = tempDir.appendingPathComponent("existing.txt")
    try "original content".write(to: dummyFile, atomically: true, encoding: .utf8)

    let dummyKnownHosts = tempDir.appendingPathComponent("known_hosts")
    try "".write(to: dummyKnownHosts, atomically: true, encoding: .utf8)

    let dummyAgentSock = tempDir.appendingPathComponent("agent.sock")
    FileManager.default.createFile(atPath: dummyAgentSock.path, contents: Data())

    let config = NativeSSHConfiguration(
      host: "127.0.0.1",
      port: 22,
      username: "user",
      knownHostsFileURL: dummyKnownHosts,
      authentication: .agent(socketURL: dummyAgentSock)
    )

    let client = try NativeSFTPClient(configuration: config)

    // downloadFile with overwrite = false must throw collision error before spawning any process
    XCTAssertThrowsError(
      try client.downloadFile(
        from: "/remote/path.txt",
        to: tempDir,
        filename: "existing.txt",
        overwrite: false
      )
    ) { err in
      guard case SFTPError.collision = err else {
        return XCTFail("Expected collision error, got \(err)")
      }
    }

    // Verify existing file content remains untouched
    let preserved = try String(contentsOf: dummyFile, encoding: .utf8)
    XCTAssertEqual(preserved, "original content")
  }

  func testSafeUploadNonexistentLocalFileThrowsFileNotFound() throws {
    let dummyKnownHosts = tempDir.appendingPathComponent("known_hosts")
    try "".write(to: dummyKnownHosts, atomically: true, encoding: .utf8)

    let dummyAgentSock = tempDir.appendingPathComponent("agent.sock")
    FileManager.default.createFile(atPath: dummyAgentSock.path, contents: Data())

    let config = NativeSSHConfiguration(
      host: "127.0.0.1",
      port: 22,
      username: "user",
      knownHostsFileURL: dummyKnownHosts,
      authentication: .agent(socketURL: dummyAgentSock)
    )

    let client = try NativeSFTPClient(configuration: config)
    let missingURL = tempDir.appendingPathComponent("missing.txt")

    XCTAssertThrowsError(
      try client.uploadFile(from: missingURL, to: "/remote/file.txt", overwrite: false)
    ) { err in
      guard case SFTPError.fileNotFound = err else {
        return XCTFail("Expected fileNotFound, got \(err)")
      }
    }
  }

  // MARK: - Transfer Queue Lifecycle & Cancellation (FR-010)

  @MainActor
  func testTransferQueueCancellationAndClearFinished() {
    let queue = SFTPTransferQueue()

    let item1 = SFTPTransferItem(
      id: UUID(),
      kind: .upload,
      sourceDescription: "file1.txt",
      destinationDescription: "/remote/file1.txt",
      totalBytes: 1000,
      transferredBytes: 500,
      status: .running(progress: 0.5)
    )

    let item2 = SFTPTransferItem(
      id: UUID(),
      kind: .download,
      sourceDescription: "/remote/file2.txt",
      destinationDescription: "/local/file2.txt",
      totalBytes: 2000,
      transferredBytes: 2000,
      status: .completed
    )

    queue.insertItemForTesting(item1)
    queue.insertItemForTesting(item2)

    XCTAssertTrue(queue.hasActiveTransfers)

    queue.cancelTransfer(id: item1.id)
    XCTAssertFalse(queue.hasActiveTransfers)
    XCTAssertEqual(queue.items.first(where: { $0.id == item2.id })?.status, .completed)
    XCTAssertEqual(queue.items.first(where: { $0.id == item1.id })?.status, .cancelled)

    queue.clearFinished()
    XCTAssertTrue(queue.items.isEmpty)
  }

  // MARK: - Live Fixture Integration Tests (FR-009, FR-010, TC-008, TC-010)

  func testSFTPClientRoundTripWithDisposableFixtureIfAvailable() throws {
    let env = ProcessInfo.processInfo.environment
    guard let host = env["MRW_NATIVE_SSH_HOST"],
          let sshPort = env["MRW_NATIVE_SSH_PORT"].flatMap(Int.init),
          let username = env["MRW_NATIVE_SSH_USER"],
          let root = env["MRW_NATIVE_FIXTURE_ROOT"],
          let agentSock = env["MRW_NATIVE_AGENT_SOCK"] else {
      throw XCTSkip("MRW_NATIVE_SSH fixture environment not configured; skipping SFTP fixture test.")
    }

    let rootURL = URL(fileURLWithPath: root, isDirectory: true)
    let config = NativeSSHConfiguration(
      host: host,
      port: sshPort,
      username: username,
      knownHostsFileURL: rootURL.appendingPathComponent("known_hosts"),
      authentication: .agent(socketURL: URL(fileURLWithPath: agentSock))
    )

    let client = try NativeSFTPClient(configuration: config)

    let testDirName = "sftp-test-\(UUID().uuidString.prefix(8))"
    let remoteTestDir = "\(root)/\(testDirName)"

    // 1. Create remote directory
    try client.createDirectory(at: remoteTestDir)

    // 2. List parent directory and verify new folder exists
    let parentEntries = try client.listDirectory(at: root)
    XCTAssertTrue(parentEntries.contains { $0.name == testDirName && $0.isDirectory })

    // 3. Upload a file
    let localFile = tempDir.appendingPathComponent("test-upload.txt")
    let payload = "SFTP safe upload payload - \(UUID().uuidString)"
    try payload.write(to: localFile, atomically: true, encoding: .utf8)

    let remoteFilePath = "\(remoteTestDir)/uploaded.txt"
    try client.uploadFile(from: localFile, to: remoteFilePath, overwrite: false)

    // 4. List remote test directory
    let dirEntries = try client.listDirectory(at: remoteTestDir)
    XCTAssertEqual(dirEntries.count, 1)
    XCTAssertEqual(dirEntries.first?.name, "uploaded.txt")
    XCTAssertEqual(dirEntries.first?.size, Int64(payload.utf8.count))

    // 5. Download the file back
    let downloadDest = tempDir.appendingPathComponent("downloads", isDirectory: true)
    try FileManager.default.createDirectory(at: downloadDest, withIntermediateDirectories: true)
    let downloadedURL = try client.downloadFile(
      from: remoteFilePath,
      to: downloadDest,
      filename: "downloaded.txt",
      overwrite: false
    )

    let downloadedContent = try String(contentsOf: downloadedURL, encoding: .utf8)
    XCTAssertEqual(downloadedContent, payload)

    // 6. Delete file and directory
    try client.deleteFile(at: remoteFilePath)
    try client.deleteDirectory(at: remoteTestDir)

    let entriesAfterClean = try client.listDirectory(at: root)
    XCTAssertFalse(entriesAfterClean.contains { $0.name == testDirName })
  }
}
