import Darwin
import Foundation
import SQLite3

extension SQLiteHostRepository {
  static var migrationDirectory: URL {
    get throws {
      guard let directory = Bundle.module.url(forResource: "Migrations", withExtension: nil) else {
        throw SQLiteRepositoryError.missingMigration("Migrations")
      }
      return directory
    }
  }

  func migrate(databaseURL: URL, backUpExistingDatabase: Bool) throws {
    let directory = try Self.migrationDirectory
    let migrations: [(Int32, String)] = [
      (1, "0001_initial.sql"), (2, "0002_rdp_profiles.sql"), (3, "0003_command_snippets.sql"),
      (4, "0004_rdp_embedded_and_host_trust.sql"),
      (5, "0005_rdp_credential_kind.sql"), (6, "0006_host_connection_settings.sql"), (7, "0007_ssh_proxy_jump.sql"), (8, "0008_host_protocols.sql"),
      (9, "0009_host_favorites.sql"), (10, "0010_session_tab_restore.sql"), (11, "0011_ai_provider_profiles.sql"),
      (12, "0012_rdp_ssh_tunnel_bastion.sql"),
      (13, "0013_ai_provider_cli_path.sql"),
      (14, "0014_workspace_task_pins.sql"),
    ]
    let latestVersion: Int32 = 14
    let startingVersion = try schemaVersion
    guard (0...latestVersion).contains(startingVersion) else {
      throw SQLiteRepositoryError.unsupportedSchemaVersion(startingVersion)
    }

    var needsBackup = backUpExistingDatabase
    for (version, filename) in migrations where version > startingVersion {
      let rebuildsReferencedTable = version == 2 || version == 4 || version == 5
      if rebuildsReferencedTable { try executeBatch("PRAGMA foreign_keys = OFF;") }
      do {
        try inImmediateTransaction {
          let currentVersion = try schemaVersion
          guard (0...latestVersion).contains(currentVersion) else {
            throw SQLiteRepositoryError.unsupportedSchemaVersion(currentVersion)
          }
          if currentVersion < version {
            let migrationURL = directory.appendingPathComponent(filename)
            guard FileManager.default.fileExists(atPath: migrationURL.path) else {
              throw SQLiteRepositoryError.missingMigration(filename)
            }
            let sql = try String(contentsOf: migrationURL, encoding: .utf8)
            if needsBackup {
              try Self.makePreMigrationBackup(databaseURL: databaseURL, version: currentVersion)
              needsBackup = false
            }
            try executeBatch(sql)
            if try hasForeignKeyViolation() { throw SQLiteRepositoryError.foreignKeyViolation }
            try executeBatch("PRAGMA user_version = \(version);")
          }
        }
      } catch {
        if rebuildsReferencedTable { try executeBatch("PRAGMA foreign_keys = ON;") }
        throw error
      }
      if rebuildsReferencedTable { try executeBatch("PRAGMA foreign_keys = ON;") }
    }
  }

  private static func makePreMigrationBackup(databaseURL: URL, version: Int32) throws {
    let directory = databaseURL.deletingLastPathComponent()
    let prefix = "\(databaseURL.deletingPathExtension().lastPathComponent).sqlite.bak-v"
    let id = UUID().uuidString
    let backupURL = directory.appendingPathComponent("\(prefix)\(version)-\(id)")
    let temporaryURL = directory.appendingPathComponent(".migration-backup-\(id)")
    let fd = open(temporaryURL.path, O_CREAT | O_EXCL | O_WRONLY, 0o600)
    guard fd >= 0 else { throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO) }
    Darwin.close(fd)
    defer { try? FileManager.default.removeItem(at: temporaryURL) }

    // A separate reader can copy the committed snapshot while the writer blocks other changes.
    try copyDatabase(from: databaseURL, to: temporaryURL)
    try FileManager.default.moveItem(at: temporaryURL, to: backupURL)

    let backups = try FileManager.default.contentsOfDirectory(at: directory, includingPropertiesForKeys: [.contentModificationDateKey])
      .filter { $0.lastPathComponent.hasPrefix(prefix) && $0.lastPathComponent != backupURL.lastPathComponent }
      .sorted { ((try? $0.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate) ?? .distantPast) > ((try? $1.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate) ?? .distantPast) }
    for old in backups.dropFirst(2) { try FileManager.default.removeItem(at: old) }
  }

  private static func copyDatabase(from sourceURL: URL, to destinationURL: URL) throws {
    var source: OpaquePointer?
    var destination: OpaquePointer?
    defer {
      if let source { sqlite3_close_v2(source) }
      if let destination { sqlite3_close_v2(destination) }
    }

    let sourceStatus = sqlite3_open_v2(sourceURL.path, &source, SQLITE_OPEN_READONLY, nil)
    guard sourceStatus == SQLITE_OK else {
      throw SQLiteRepositoryError.sqlite(code: sourceStatus, message: "Could not open migration backup source")
    }
    let destinationStatus = sqlite3_open_v2(destinationURL.path, &destination, SQLITE_OPEN_READWRITE, nil)
    guard destinationStatus == SQLITE_OK else {
      throw SQLiteRepositoryError.sqlite(code: destinationStatus, message: "Could not open migration backup destination")
    }
    guard let backup = sqlite3_backup_init(destination, "main", source, "main") else {
      throw SQLiteRepositoryError.sqlite(code: sqlite3_errcode(destination), message: "Could not initialize migration backup")
    }
    let stepStatus = sqlite3_backup_step(backup, -1)
    let finishStatus = sqlite3_backup_finish(backup)
    guard stepStatus == SQLITE_DONE, finishStatus == SQLITE_OK else {
      throw SQLiteRepositoryError.sqlite(
        code: stepStatus == SQLITE_DONE ? finishStatus : stepStatus,
        message: "Could not complete migration backup")
    }

    // The exported database must open read-only without creating WAL sidecars.
    let journalStatus = sqlite3_exec(destination, "PRAGMA journal_mode = DELETE;", nil, nil, nil)
    guard journalStatus == SQLITE_OK else {
      throw SQLiteRepositoryError.sqlite(code: journalStatus, message: "Could not finalize migration backup")
    }
  }

  private func hasForeignKeyViolation() throws -> Bool {
    let statement = try prepare("PRAGMA foreign_key_check")
    defer { sqlite3_finalize(statement) }
    let status = sqlite3_step(statement)
    if status == SQLITE_ROW { return true }
    guard status == SQLITE_DONE else { throw lastError() }
    return false
  }
}
