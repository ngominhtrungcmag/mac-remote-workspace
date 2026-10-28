import Foundation
import SQLite3

public enum HostEnvironment: String, CaseIterable, Identifiable, Sendable {
  case development
  case staging
  case production

  public var id: Self { self }

  public var title: String {
    switch self {
    case .development: "Development"
    case .staging: "Staging"
    case .production: "Production"
    }
  }
}

public struct WorkspaceRecord: Equatable, Identifiable, Sendable {
  public let id: String
  public let name: String
}

public struct HostDraft: Equatable, Sendable {
  public let displayName: String
  public let address: String
  public let environment: HostEnvironment
  public let workspaceID: String?

  public init(
    displayName: String,
    address: String,
    environment: HostEnvironment,
    workspaceID: String? = nil
  ) {
    self.displayName = displayName
    self.address = address
    self.environment = environment
    self.workspaceID = workspaceID
  }
}

public struct HostRecord: Equatable, Identifiable, Sendable {
  public let id: String
  public let workspaceID: String
  public let displayName: String
  public let address: String
  public let environment: HostEnvironment
  public let version: Int64
}

public enum HostValidationError: Error, Equatable, LocalizedError {
  case emptyDisplayName
  case displayNameTooLong
  case invalidDisplayName
  case invalidAddress

  public var errorDescription: String? {
    switch self {
    case .emptyDisplayName: "Enter a host name."
    case .displayNameTooLong: "Host names must be 120 characters or fewer."
    case .invalidDisplayName: "Host names cannot contain control characters."
    case .invalidAddress: "Enter a host name or IP address using supported characters."
    }
  }
}

public enum SQLiteRepositoryError: Error, Equatable, LocalizedError {
  case sqlite(code: Int32, message: String)
  case unsupportedSchemaVersion(Int32)
  case missingMigration(String)
  case foreignKeyViolation
  case localPermissionDenied
  case invalidStoredEnvironment
  case workspaceNotFound
  case workspaceRequired
  case hostNotFound
  case hostChanged
  case hostInUse
  case closed

  public var errorDescription: String? {
    switch self {
    case .sqlite:
      "The local host database could not complete the operation."
    case .unsupportedSchemaVersion:
      "The local host database was created by a newer app version."
    case .missingMigration:
      "A required local database migration is missing."
    case .foreignKeyViolation:
      "The database migration would break existing references."
    case .localPermissionDenied:
      "The app could not secure the local host database file."
    case .invalidStoredEnvironment:
      "The database contains an unsupported host environment."
    case .workspaceNotFound:
      "The selected workspace no longer exists."
    case .workspaceRequired:
      "Select a workspace before adding a host."
    case .hostNotFound:
      "The host no longer exists."
    case .hostChanged:
      "This host changed in another window. Reopen it before saving."
    case .hostInUse:
      "Close the host's active session or transfer before deleting it."
    case .closed:
      "The local host database is closed."
    }
  }
}

private let sqliteTransient = unsafeBitCast(-1, to: sqlite3_destructor_type.self)

/// Uses the app's existing SQLite schema and migration history without replacing the database.
public final class SQLiteHostRepository {
  private var connection: OpaquePointer?
  private let databaseURL: URL
  private let databaseExistedWithData: Bool

  static var migrationDirectory: URL {
    get throws {
      guard let directory = Bundle.module.url(forResource: "Migrations", withExtension: nil) else {
        throw SQLiteRepositoryError.missingMigration("Migrations")
      }
      return directory
    }
  }

  public static func applicationDatabaseURL(applicationSupportDirectory: URL) -> URL {
    applicationSupportDirectory
      .appendingPathComponent("org.macremoteworkspace.desktop", isDirectory: true)
      .appendingPathComponent("metadata.sqlite")
  }

  public init(databaseURL: URL) throws {
    self.databaseURL = databaseURL
    let existingAttributes = try? FileManager.default.attributesOfItem(atPath: databaseURL.path)
    databaseExistedWithData = ((existingAttributes?[.size] as? NSNumber)?.intValue ?? 0) > 0
    try FileManager.default.createDirectory(
      at: databaseURL.deletingLastPathComponent(), withIntermediateDirectories: true)

    var database: OpaquePointer?
    let openStatus = databaseURL.path.withCString {
      sqlite3_open_v2(
        $0, &database, SQLITE_OPEN_CREATE | SQLITE_OPEN_READWRITE | SQLITE_OPEN_FULLMUTEX, nil)
    }
    guard openStatus == SQLITE_OK, let database else {
      if let database { sqlite3_close_v2(database) }
      throw SQLiteRepositoryError.sqlite(
        code: openStatus, message: "Could not open local metadata database")
    }
    connection = database

    do {
      try executeBatch("PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000; PRAGMA journal_mode = WAL;")
      try migrate(from: Self.migrationDirectory, backUpExistingDatabase: databaseExistedWithData)
      do {
        try FileManager.default.setAttributes(
          [.posixPermissions: 0o600], ofItemAtPath: databaseURL.path)
      } catch {
        throw SQLiteRepositoryError.localPermissionDenied
      }
    } catch {
      sqlite3_close_v2(database)
      connection = nil
      throw error
    }
  }

  deinit {
    if let connection { sqlite3_close_v2(connection) }
  }

  public func listWorkspaces() throws -> [WorkspaceRecord] {
    let statement = try prepare(
      "SELECT id, name FROM workspaces ORDER BY name COLLATE NOCASE ASC, created_at ASC")
    defer { sqlite3_finalize(statement) }

    var workspaces: [WorkspaceRecord] = []
    while true {
      let status = sqlite3_step(statement)
      if status == SQLITE_DONE { return workspaces }
      guard status == SQLITE_ROW else { throw lastError() }
      workspaces.append(WorkspaceRecord(id: columnText(statement, 0), name: columnText(statement, 1)))
    }
  }

  public func listHosts() throws -> [HostRecord] {
    let statement = try prepare(
      "SELECT id, workspace_id, display_name, address, environment, version FROM hosts "
        + "ORDER BY display_name COLLATE NOCASE ASC, created_at ASC")
    defer { sqlite3_finalize(statement) }

    var hosts: [HostRecord] = []
    while true {
      let status = sqlite3_step(statement)
      if status == SQLITE_DONE { return hosts }
      guard status == SQLITE_ROW else { throw lastError() }
      hosts.append(try host(from: statement))
    }
  }

  @discardableResult
  public func createHost(_ draft: HostDraft) throws -> HostRecord {
    let normalized = try validated(draft)
    let workspaceID = try resolveWorkspaceID(draft.workspaceID)
    let id = UUID().uuidString.lowercased()
    try execute(
      "INSERT INTO hosts (id, workspace_id, display_name, address, environment) "
        + "VALUES (?, ?, ?, ?, ?)",
      [id, workspaceID, normalized.displayName, normalized.address, normalized.environment.rawValue]
    )
    guard let host = try host(id: id) else { throw SQLiteRepositoryError.hostNotFound }
    return host
  }

  @discardableResult
  public func updateHost(id: String, expectedVersion: Int64, draft: HostDraft) throws -> HostRecord {
    let normalized = try validated(draft)
    let changes = try execute(
      "UPDATE hosts SET display_name = ?, address = ?, environment = ?, "
        + "updated_at = CURRENT_TIMESTAMP, version = version + 1 WHERE id = ? AND version = ?",
      [normalized.displayName, normalized.address, normalized.environment.rawValue, id, String(expectedVersion)]
    )
    guard changes > 0 else {
      guard try host(id: id) != nil else { throw SQLiteRepositoryError.hostNotFound }
      throw SQLiteRepositoryError.hostChanged
    }
    guard let host = try host(id: id) else { throw SQLiteRepositoryError.hostNotFound }
    return host
  }

  public func deleteHost(id: String) throws {
    if try hostHasActiveActivity(id: id) { throw SQLiteRepositoryError.hostInUse }
    do {
      guard try execute("DELETE FROM hosts WHERE id = ?", [id]) > 0 else {
        throw SQLiteRepositoryError.hostNotFound
      }
    } catch let error as SQLiteRepositoryError {
      if case .sqlite(let code, _) = error, code & 0xff == SQLITE_CONSTRAINT {
        throw SQLiteRepositoryError.hostInUse
      }
      throw error
    }
  }

  public func close() throws {
    guard let connection else { return }
    try executeBatch("PRAGMA wal_checkpoint(TRUNCATE);")
    let status = sqlite3_close_v2(connection)
    guard status == SQLITE_OK else { throw lastError(code: status) }
    self.connection = nil
  }

  var schemaVersion: Int32 {
    get throws {
      let statement = try prepare("PRAGMA user_version")
      defer { sqlite3_finalize(statement) }
      guard sqlite3_step(statement) == SQLITE_ROW else { throw lastError() }
      return sqlite3_column_int(statement, 0)
    }
  }

  private func resolveWorkspaceID(_ requestedID: String?) throws -> String {
    if let requestedID = requestedID?.trimmingCharacters(in: .whitespacesAndNewlines),
      !requestedID.isEmpty
    {
      let statement = try prepare("SELECT 1 FROM workspaces WHERE id = ?")
      defer { sqlite3_finalize(statement) }
      try bind([requestedID], to: statement)
      guard sqlite3_step(statement) == SQLITE_ROW else { throw SQLiteRepositoryError.workspaceNotFound }
      return requestedID
    }

    let defaultID = UUID().uuidString.lowercased()
    try execute(
      "INSERT INTO workspaces (id, name) "
        + "SELECT ?, 'Local' WHERE NOT EXISTS (SELECT 1 FROM workspaces)",
      [defaultID]
    )
    let statement = try prepare("SELECT id FROM workspaces ORDER BY created_at ASC, id ASC LIMIT 2")
    defer { sqlite3_finalize(statement) }
    let firstStatus = sqlite3_step(statement)
    guard firstStatus == SQLITE_ROW else { throw lastError() }
    let firstID = columnText(statement, 0)
    let secondStatus = sqlite3_step(statement)
    if secondStatus == SQLITE_ROW { throw SQLiteRepositoryError.workspaceRequired }
    guard secondStatus == SQLITE_DONE else { throw lastError() }
    return firstID
  }

  private func host(id: String) throws -> HostRecord? {
    let statement = try prepare(
      "SELECT id, workspace_id, display_name, address, environment, version FROM hosts WHERE id = ?")
    defer { sqlite3_finalize(statement) }
    try bind([id], to: statement)
    let status = sqlite3_step(statement)
    if status == SQLITE_DONE { return nil }
    guard status == SQLITE_ROW else { throw lastError() }
    return try host(from: statement)
  }

  private func host(from statement: OpaquePointer) throws -> HostRecord {
    guard let environment = HostEnvironment(rawValue: columnText(statement, 4)) else {
      throw SQLiteRepositoryError.invalidStoredEnvironment
    }
    return HostRecord(
      id: columnText(statement, 0),
      workspaceID: columnText(statement, 1),
      displayName: columnText(statement, 2),
      address: columnText(statement, 3),
      environment: environment,
      version: sqlite3_column_int64(statement, 5)
    )
  }

  private func hostHasActiveActivity(id: String) throws -> Bool {
    let statement = try prepare(
      "SELECT EXISTS (SELECT 1 FROM connection_profiles p "
        + "WHERE p.host_id = ? AND ("
        + "EXISTS (SELECT 1 FROM recent_sessions s WHERE s.connection_profile_id = p.id "
        + "AND s.status IN ('resolving','connecting','verifying_host','authenticating','connected','interrupted','closing')) "
        + "OR EXISTS (SELECT 1 FROM transfer_jobs t WHERE t.connection_profile_id = p.id "
        + "AND t.status IN ('created','validating','running','verifying'))))")
    defer { sqlite3_finalize(statement) }
    try bind([id], to: statement)
    guard sqlite3_step(statement) == SQLITE_ROW else { throw lastError() }
    return sqlite3_column_int(statement, 0) != 0
  }

  private func validated(_ draft: HostDraft) throws -> HostDraft {
    let displayName = draft.displayName.trimmingCharacters(in: .whitespacesAndNewlines)
    let address = draft.address.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !displayName.isEmpty else { throw HostValidationError.emptyDisplayName }
    guard displayName.unicodeScalars.count <= 120 else {
      throw HostValidationError.displayNameTooLong
    }
    guard !displayName.unicodeScalars.contains(where: CharacterSet.controlCharacters.contains) else {
      throw HostValidationError.invalidDisplayName
    }
    // shortcut: retain the existing host-alias allowlist; validate DNS/IP syntax before transport connects.
    let allowedAddressCharacters = CharacterSet(
      charactersIn: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789.-:_")
    guard !address.isEmpty, address.utf8.count <= 253,
      !address.hasPrefix("-") && !address.hasPrefix(".") && !address.hasSuffix(".") &&
        address.unicodeScalars.allSatisfy(allowedAddressCharacters.contains)
    else {
      throw HostValidationError.invalidAddress
    }
    return HostDraft(
      displayName: displayName,
      address: address,
      environment: draft.environment,
      workspaceID: draft.workspaceID
    )
  }

  private func migrate(from directory: URL, backUpExistingDatabase: Bool) throws {
    let currentVersion = try schemaVersion
    let migrations: [(Int32, String)] = [(1, "0001_initial.sql"), (2, "0002_rdp_profiles.sql")]
    guard (0...2).contains(currentVersion) else {
      throw SQLiteRepositoryError.unsupportedSchemaVersion(currentVersion)
    }
    guard currentVersion < 2 else { return }

    if backUpExistingDatabase { try makePreMigrationBackup(version: currentVersion) }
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
      ((attributes[.size] as? NSNumber)?.intValue ?? 0) > 0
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

  @discardableResult
  private func execute(_ sql: String, _ values: [String]) throws -> Int32 {
    let statement = try prepare(sql)
    defer { sqlite3_finalize(statement) }
    try bind(values, to: statement)
    guard sqlite3_step(statement) == SQLITE_DONE else { throw lastError() }
    guard let connection else { throw SQLiteRepositoryError.closed }
    return sqlite3_changes(connection)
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
