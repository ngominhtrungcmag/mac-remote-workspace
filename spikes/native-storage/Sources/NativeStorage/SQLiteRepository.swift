import Foundation
import SQLite3

public struct HostMetadata: Equatable {
  public let id: String
  public let workspaceID: String
  public let displayName: String
  public let address: String
  public let environment: String

  public init(
    id: String, workspaceID: String, displayName: String, address: String, environment: String
  ) {
    self.id = id
    self.workspaceID = workspaceID
    self.displayName = displayName
    self.address = address
    self.environment = environment
  }
}

public struct CredentialReferenceMetadata: Equatable {
  public let id: String
  public let label: String
  public let kind: String
  public let keychainItemID: String

  public init(id: String, label: String, kind: String, keychainItemID: String) {
    self.id = id
    self.label = label
    self.kind = kind
    self.keychainItemID = keychainItemID
  }
}

public enum SQLiteRepositoryError: Error {
  case sqlite(code: Int32, message: String)
  case unsupportedSchemaVersion(Int32)
  case missingMigration(String)
  case foreignKeyViolation
  case closed
}

private let sqliteTransient = unsafeBitCast(-1, to: sqlite3_destructor_type.self)

/// Spike repository using the existing versioned SQL migrations; no schema conversion is performed.
public final class SQLiteRepository {
  private var connection: OpaquePointer?
  private let databaseURL: URL

  public init(databaseURL: URL, migrationDirectory: URL) throws {
    self.databaseURL = databaseURL
    try FileManager.default.createDirectory(
      at: databaseURL.deletingLastPathComponent(),
      withIntermediateDirectories: true
    )

    var database: OpaquePointer?
    let openStatus = databaseURL.path.withCString {
      sqlite3_open_v2(
        $0, &database, SQLITE_OPEN_CREATE | SQLITE_OPEN_READWRITE | SQLITE_OPEN_FULLMUTEX, nil)
    }
    guard openStatus == SQLITE_OK, let database else {
      throw SQLiteRepositoryError.sqlite(
        code: openStatus, message: "Could not open local metadata database")
    }
    connection = database

    do {
      try executeBatch(
        "PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000; PRAGMA journal_mode = WAL;")
      try migrate(from: migrationDirectory)
    } catch {
      sqlite3_close_v2(database)
      connection = nil
      throw error
    }
  }

  deinit {
    if let connection { sqlite3_close_v2(connection) }
  }

  public var schemaVersion: Int32 {
    get throws {
      let statement = try prepare("PRAGMA user_version")
      defer { sqlite3_finalize(statement) }
      guard sqlite3_step(statement) == SQLITE_ROW else { throw lastError() }
      return sqlite3_column_int(statement, 0)
    }
  }

  public func saveWorkspace(id: String, name: String) throws {
    try execute("INSERT INTO workspaces (id, name) VALUES (?, ?)", [id, name])
  }

  public func saveHost(_ host: HostMetadata) throws {
    try execute(
      "INSERT INTO hosts (id, workspace_id, display_name, address, environment) VALUES (?, ?, ?, ?, ?)",
      [host.id, host.workspaceID, host.displayName, host.address, host.environment]
    )
  }

  public func host(id: String) throws -> HostMetadata? {
    let statement = try prepare(
      "SELECT id, workspace_id, display_name, address, environment FROM hosts WHERE id = ?")
    defer { sqlite3_finalize(statement) }
    try bind([id], to: statement)
    let status = sqlite3_step(statement)
    if status == SQLITE_DONE { return nil }
    guard status == SQLITE_ROW else { throw lastError() }
    return HostMetadata(
      id: columnText(statement, 0),
      workspaceID: columnText(statement, 1),
      displayName: columnText(statement, 2),
      address: columnText(statement, 3),
      environment: columnText(statement, 4)
    )
  }

  public func saveCredentialReference(_ reference: CredentialReferenceMetadata) throws {
    try execute(
      "INSERT INTO credential_refs (id, label, kind, keychain_item_id) VALUES (?, ?, ?, ?)",
      [reference.id, reference.label, reference.kind, reference.keychainItemID]
    )
  }

  public func credentialReference(id: String) throws -> CredentialReferenceMetadata? {
    let statement = try prepare(
      "SELECT id, label, kind, keychain_item_id FROM credential_refs WHERE id = ?")
    defer { sqlite3_finalize(statement) }
    try bind([id], to: statement)
    let status = sqlite3_step(statement)
    if status == SQLITE_DONE { return nil }
    guard status == SQLITE_ROW else { throw lastError() }
    return CredentialReferenceMetadata(
      id: columnText(statement, 0),
      label: columnText(statement, 1),
      kind: columnText(statement, 2),
      keychainItemID: columnText(statement, 3)
    )
  }

  public func close() throws {
    guard let connection else { return }
    try executeBatch("PRAGMA wal_checkpoint(TRUNCATE);")
    let status = sqlite3_close_v2(connection)
    guard status == SQLITE_OK else { throw lastError(code: status) }
    self.connection = nil
  }

  private func migrate(from directory: URL) throws {
    let currentVersion = try schemaVersion
    let migrations: [(Int32, String)] = [(1, "0001_initial.sql"), (2, "0002_rdp_profiles.sql")]
    guard currentVersion <= (migrations.last?.0 ?? 0) else {
      throw SQLiteRepositoryError.unsupportedSchemaVersion(currentVersion)
    }
    guard currentVersion >= 0 else {
      throw SQLiteRepositoryError.unsupportedSchemaVersion(currentVersion)
    }
    guard let latestVersion = migrations.last?.0, currentVersion < latestVersion else { return }

    try makePreMigrationBackup(version: currentVersion)
    for (version, filename) in migrations where version > currentVersion {
      let migrationURL = directory.appendingPathComponent(filename)
      guard FileManager.default.fileExists(atPath: migrationURL.path) else {
        throw SQLiteRepositoryError.missingMigration(filename)
      }
      let sql = try String(contentsOf: migrationURL, encoding: .utf8)
      let rebuildsProfileTable = version == 2
      if rebuildsProfileTable { try executeBatch("PRAGMA foreign_keys = OFF;") }
      do {
        try executeBatch("BEGIN IMMEDIATE;")
        try executeBatch(sql)
        if try hasForeignKeyViolation() { throw SQLiteRepositoryError.foreignKeyViolation }
        try executeBatch("PRAGMA user_version = \(version);")
        try executeBatch("COMMIT;")
      } catch {
        try? executeBatch("ROLLBACK;")
        if rebuildsProfileTable { try? executeBatch("PRAGMA foreign_keys = ON;") }
        throw error
      }
      if rebuildsProfileTable { try executeBatch("PRAGMA foreign_keys = ON;") }
    }
  }

  private func makePreMigrationBackup(version: Int32) throws {
    guard
      FileManager.default.fileExists(atPath: databaseURL.path),
      let attributes = try? FileManager.default.attributesOfItem(atPath: databaseURL.path),
      (attributes[.size] as? NSNumber)?.intValue ?? 0 > 0
    else { return }

    try executeBatch("PRAGMA wal_checkpoint(TRUNCATE);")
    let backupName =
      "\(databaseURL.deletingPathExtension().lastPathComponent).sqlite.bak-v\(version)-\(UUID().uuidString)"
    let backupURL = databaseURL.deletingLastPathComponent().appendingPathComponent(backupName)
    try FileManager.default.copyItem(at: databaseURL, to: backupURL)
    try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: backupURL.path)
  }

  private func hasForeignKeyViolation() throws -> Bool {
    let statement = try prepare("PRAGMA foreign_key_check")
    defer { sqlite3_finalize(statement) }
    let status = sqlite3_step(statement)
    if status == SQLITE_ROW { return true }
    guard status == SQLITE_DONE else { throw lastError() }
    return false
  }

  private func execute(_ sql: String, _ values: [String]) throws {
    let statement = try prepare(sql)
    defer { sqlite3_finalize(statement) }
    try bind(values, to: statement)
    guard sqlite3_step(statement) == SQLITE_DONE else { throw lastError() }
  }

  private func bind(_ values: [String], to statement: OpaquePointer) throws {
    for (offset, value) in values.enumerated() {
      let status = value.withCString {
        sqlite3_bind_text(statement, Int32(offset + 1), $0, -1, sqliteTransient)
      }
      guard status == SQLITE_OK else { throw lastError(code: status) }
    }
  }

  private func prepare(_ sql: String) throws -> OpaquePointer {
    guard let connection else { throw SQLiteRepositoryError.closed }
    var statement: OpaquePointer?
    let status = sql.withCString { sqlite3_prepare_v2(connection, $0, -1, &statement, nil) }
    guard status == SQLITE_OK, let statement else { throw lastError(code: status) }
    return statement
  }

  private func executeBatch(_ sql: String) throws {
    guard let connection else { throw SQLiteRepositoryError.closed }
    var errorMessage: UnsafeMutablePointer<CChar>?
    let status = sql.withCString { sqlite3_exec(connection, $0, nil, nil, &errorMessage) }
    guard status == SQLITE_OK else {
      let message = errorMessage.map { String(cString: $0) } ?? "SQLite operation failed"
      sqlite3_free(errorMessage)
      throw SQLiteRepositoryError.sqlite(code: status, message: message)
    }
  }

  private func columnText(_ statement: OpaquePointer, _ index: Int32) -> String {
    guard let value = sqlite3_column_text(statement, index) else { return "" }
    return String(cString: value)
  }

  private func lastError(code: Int32? = nil) -> SQLiteRepositoryError {
    let status = code ?? connection.map(sqlite3_errcode) ?? SQLITE_MISUSE
    let message =
      connection.map { String(cString: sqlite3_errmsg($0)) } ?? "SQLite connection is closed"
    return .sqlite(code: status, message: message)
  }
}
