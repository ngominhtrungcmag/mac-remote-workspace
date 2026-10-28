import Foundation
import SQLite3
import XCTest

@testable import NativeStorage

final class SQLiteRepositoryTests: XCTestCase {
  func testMetadataAndCredentialReferenceSurviveRepositoryReopen() throws {
    let directory = try temporaryDirectory()
    defer { try? FileManager.default.removeItem(at: directory) }
    let databaseURL = directory.appendingPathComponent("metadata.sqlite")
    let migrations = legacyMigrationDirectory

    var repository: SQLiteRepository? = try SQLiteRepository(
      databaseURL: databaseURL,
      migrationDirectory: migrations
    )
    try repository?.saveWorkspace(id: "workspace", name: "Local")
    try repository?.saveHost(
      HostMetadata(
        id: "host",
        workspaceID: "workspace",
        displayName: "Fixture host",
        address: "127.0.0.1",
        environment: "development"
      ))
    try repository?.saveCredentialReference(
      CredentialReferenceMetadata(
        id: "credential-ref",
        label: "Fixture credential",
        kind: "password",
        keychainItemID: "mrw.cred.fixture"
      ))
    XCTAssertEqual(try repository?.schemaVersion, 2)
    try repository?.close()
    repository = nil

    let reopened = try SQLiteRepository(databaseURL: databaseURL, migrationDirectory: migrations)
    defer { try? reopened.close() }
    XCTAssertEqual(
      try reopened.host(id: "host"),
      HostMetadata(
        id: "host",
        workspaceID: "workspace",
        displayName: "Fixture host",
        address: "127.0.0.1",
        environment: "development"
      ))
    XCTAssertEqual(
      try reopened.credentialReference(id: "credential-ref")?.keychainItemID, "mrw.cred.fixture")
  }

  func testVersionOneUpgradePreservesProfileAndDependentMetadata() throws {
    let directory = try temporaryDirectory()
    defer { try? FileManager.default.removeItem(at: directory) }
    let databaseURL = directory.appendingPathComponent("metadata.sqlite")
    let migrations = legacyMigrationDirectory
    try createVersionOneFixture(at: databaseURL, migrations: migrations)

    let repository = try SQLiteRepository(databaseURL: databaseURL, migrationDirectory: migrations)
    XCTAssertEqual(try repository.schemaVersion, 2)
    XCTAssertEqual(try repository.host(id: "host")?.displayName, "Fixture host")
    try repository.close()

    XCTAssertEqual(try scalar("SELECT COUNT(*) FROM connection_profiles", at: databaseURL), 1)
    XCTAssertEqual(try scalar("SELECT COUNT(*) FROM credential_refs", at: databaseURL), 1)
    XCTAssertEqual(try scalar("SELECT COUNT(*) FROM recent_sessions", at: databaseURL), 1)
    XCTAssertEqual(try scalar("SELECT COUNT(*) FROM transfer_jobs", at: databaseURL), 1)
    XCTAssertEqual(try scalar("SELECT COUNT(*) FROM pragma_foreign_key_check", at: databaseURL), 0)
    XCTAssertTrue(
      try FileManager.default.contentsOfDirectory(atPath: directory.path).contains {
        $0.hasPrefix("metadata.sqlite.bak-v1-")
      }
    )
  }

  private var legacyMigrationDirectory: URL {
    var root = URL(fileURLWithPath: #filePath)
    for _ in 0..<5 { root.deleteLastPathComponent() }
    return root.appendingPathComponent("apps/desktop/src-tauri/migrations")
  }

  private func temporaryDirectory() throws -> URL {
    let url = FileManager.default.temporaryDirectory.appendingPathComponent(
      "mrw-native-storage-\(UUID().uuidString)")
    try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
    return url
  }

  private func createVersionOneFixture(at url: URL, migrations: URL) throws {
    let schema = try String(
      contentsOf: migrations.appendingPathComponent("0001_initial.sql"), encoding: .utf8)
    let seed = """
      INSERT INTO workspaces (id, name) VALUES ('workspace', 'Fixture');
      INSERT INTO hosts (id, workspace_id, display_name, address, environment)
        VALUES ('host', 'workspace', 'Fixture host', '127.0.0.1', 'development');
      INSERT INTO credential_refs (id, label, kind, keychain_item_id)
        VALUES ('credential-ref', 'Fixture', 'password', 'mrw.cred.fixture');
      INSERT INTO connection_profiles (id, host_id, protocol, port, username, auth_method,
        private_key_path, credential_ref_id, options_json)
        VALUES ('profile', 'host', 'ssh', 22, 'fixture', 'password', NULL, 'credential-ref', '{}');
      INSERT INTO recent_sessions (id, connection_profile_id, status)
        VALUES ('session', 'profile', 'closed');
      INSERT INTO transfer_jobs (id, connection_profile_id, direction, local_path, remote_path,
        conflict_policy, status)
        VALUES ('transfer', 'profile', 'upload', '/tmp/local-fixture', '/tmp/remote-fixture', 'rename', 'completed');
      PRAGMA user_version = 1;
      """
    var database: OpaquePointer?
    guard sqlite3_open(url.path, &database) == SQLITE_OK, let database else {
      throw NSError(domain: "NativeStorageTests", code: 1)
    }
    defer { sqlite3_close_v2(database) }
    var error: UnsafeMutablePointer<CChar>?
    let status = sqlite3_exec(database, "\(schema)\n\(seed)", nil, nil, &error)
    guard status == SQLITE_OK else {
      let message = error.map { String(cString: $0) } ?? "SQLite fixture setup failed"
      sqlite3_free(error)
      throw NSError(
        domain: "NativeStorageTests", code: Int(status),
        userInfo: [NSLocalizedDescriptionKey: message])
    }
  }

  private func scalar(_ sql: String, at url: URL) throws -> Int {
    var database: OpaquePointer?
    guard sqlite3_open_v2(url.path, &database, SQLITE_OPEN_READONLY, nil) == SQLITE_OK, let database
    else {
      throw NSError(domain: "NativeStorageTests", code: 2)
    }
    defer { sqlite3_close_v2(database) }
    var statement: OpaquePointer?
    guard sqlite3_prepare_v2(database, sql, -1, &statement, nil) == SQLITE_OK, let statement else {
      throw NSError(domain: "NativeStorageTests", code: 3)
    }
    defer { sqlite3_finalize(statement) }
    guard sqlite3_step(statement) == SQLITE_ROW else {
      throw NSError(domain: "NativeStorageTests", code: 4)
    }
    return Int(sqlite3_column_int(statement, 0))
  }
}
