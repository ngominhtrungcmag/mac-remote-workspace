import Foundation
import XCTest
import SQLite3
@testable import AppCore

final class SSHSessionLifecycleTests: XCTestCase {
  func testSQLiteTabMetadataRoundTripsAndRejectsInvalidReplacement() throws {
    let directory = tempURL().deletingLastPathComponent()
    defer { try? FileManager.default.removeItem(at: directory) }
    let url = directory.appendingPathComponent("metadata.sqlite")
    let repository = try SQLiteHostRepository(databaseURL: url)
    let host = try repository.createHost(HostDraft(displayName: "Host", address: "host.test", environment: .staging))
    try repository.saveRestoredSessionTabs(hostID: host.id, tabIDs: ["second", "first"])
    let tabs = try repository.loadRestoredSessionTabs()
    XCTAssertEqual(tabs.map(\.id), ["second", "first"])
    XCTAssertEqual(tabs.map(\.tabOrder), [0, 1])
    XCTAssertTrue(tabs.allSatisfy { $0.hostID == host.id && $0.workspaceID == host.workspaceID })
    XCTAssertThrowsError(try repository.saveRestoredSessionTabs(hostID: host.id, tabIDs: ["duplicate", "duplicate"]))
    XCTAssertThrowsError(try repository.saveRestoredSessionTabs(hostID: "missing", tabIDs: ["tab"]))
    XCTAssertThrowsError(try repository.saveRestoredSessionTabs(hostID: host.id, tabIDs: Array(repeating: "tab", count: 9)))
    XCTAssertThrowsError(try repository.saveRestoredSessionTabs(hostID: host.id, tabIDs: ["bad\0id"]))
    let other = try repository.createHost(HostDraft(displayName: "Other", address: "other.test", environment: .staging))
    XCTAssertThrowsError(try repository.saveRestoredSessionTabs(hostID: other.id, tabIDs: ["second"]))
    XCTAssertEqual(try repository.loadRestoredSessionTabs(), tabs)
    try repository.close()
    let reopened = try SQLiteHostRepository(databaseURL: url)
    defer { try? reopened.close() }
    XCTAssertEqual(try reopened.loadRestoredSessionTabs(), tabs)
    try reopened.clearRestoredSessionTabs(hostID: host.id)
    XCTAssertTrue(try reopened.loadRestoredSessionTabs().isEmpty)
  }

  func testSQLiteFallbackPreservesJSONPaneLayoutAndSelection() throws {
    let directory = tempURL().deletingLastPathComponent()
    defer { try? FileManager.default.removeItem(at: directory) }
    let url = directory.appendingPathComponent("metadata.sqlite")
    let repository = try SQLiteHostRepository(databaseURL: url)
    defer { try? repository.close() }
    let host = try repository.createHost(HostDraft(displayName: "Host", address: "host.test", environment: .staging))
    let jsonURL = directory.appendingPathComponent("layout.json")
    let layouts = SSHSessionRestoreStore(url: jsonURL)
    let restoration = SSHSessionTabRestoration(repository: repository, layouts: layouts)
    XCTAssertNil(try restoration.load(hostID: host.id))
    var panes = SSHPaneLayout()
    _ = panes.split(panes.paneIDs[0], orientation: .vertical)
    let layout = SSHSessionPlaceholder(hostID: host.id, tabCount: 3, selectedTabIndex: 2, paneLayouts: [panes])
    try restoration.save(layout)
    XCTAssertEqual(try restoration.load(hostID: host.id), layout)
    try FileManager.default.removeItem(at: jsonURL)
    let fallback = try XCTUnwrap(restoration.load(hostID: host.id))
    XCTAssertEqual(fallback.tabCount, 3)
    XCTAssertEqual(fallback.paneLayouts.map(\.paneCount), [1, 1, 1])
    try FileManager.default.createDirectory(at: jsonURL, withIntermediateDirectories: false)
    XCTAssertThrowsError(try restoration.save(layout))
    XCTAssertEqual(try restoration.load(hostID: host.id)?.tabCount, 3)
    try repository.close()
    XCTAssertThrowsError(try restoration.load(hostID: host.id))
  }

  func testRestorationTableContainsMetadataOnlyAndCascadesDeletedHosts() throws {
    let directory = tempURL().deletingLastPathComponent()
    defer { try? FileManager.default.removeItem(at: directory) }
    let url = directory.appendingPathComponent("metadata.sqlite")
    let repository = try SQLiteHostRepository(databaseURL: url)
    defer { try? repository.close() }
    let host = try repository.createHost(HostDraft(displayName: "Host", address: "host.test", environment: .staging))
    try repository.saveRestoredSessionTabs(hostID: host.id, tabIDs: ["tab"])
    var database: OpaquePointer?
    XCTAssertEqual(sqlite3_open_v2(url.path, &database, SQLITE_OPEN_READONLY, nil), SQLITE_OK)
    defer { sqlite3_close(database) }
    var statement: OpaquePointer?
    XCTAssertEqual(sqlite3_prepare_v2(database, "PRAGMA table_info(restored_session_tabs)", -1, &statement, nil), SQLITE_OK)
    defer { sqlite3_finalize(statement) }
    var columns: [String] = []
    while sqlite3_step(statement) == SQLITE_ROW {
      columns.append(String(cString: sqlite3_column_text(statement, 1)))
    }
    XCTAssertEqual(columns, ["id", "workspace_id", "host_id", "tab_order", "updated_at"])
    try repository.deleteHost(id: host.id)
    XCTAssertTrue(try repository.loadRestoredSessionTabs().isEmpty)
  }

  func testVersionNineMigrationPreservesInventory() throws {
    let directory = tempURL().deletingLastPathComponent()
    defer { try? FileManager.default.removeItem(at: directory) }
    let url = directory.appendingPathComponent("metadata.sqlite")
    let repository = try SQLiteHostRepository(databaseURL: url)
    let host = try repository.createHost(HostDraft(displayName: "Host", address: "host.test", environment: .staging))
    try repository.close()
    var database: OpaquePointer?
    XCTAssertEqual(sqlite3_open(url.path, &database), SQLITE_OK)
    XCTAssertEqual(sqlite3_exec(database, "DROP TABLE IF EXISTS ai_provider_profiles; DROP TABLE IF EXISTS restored_session_tabs; ALTER TABLE connection_profiles DROP COLUMN ssh_tunnel_host_id; DROP TABLE IF EXISTS workspace_task_pins; PRAGMA user_version = 9;", nil, nil, nil), SQLITE_OK)
    sqlite3_close(database)
    let upgraded = try SQLiteHostRepository(databaseURL: url)
    defer { try? upgraded.close() }
    XCTAssertEqual(try upgraded.schemaVersion, 14)
    XCTAssertEqual(try upgraded.listHosts(), [host])
    XCTAssertTrue(try upgraded.loadRestoredSessionTabs().isEmpty)
  }

  func testBackoffGrowsExponentiallyAndCaps() {
    var b = SSHReconnectBackoff(base: 1, cap: 8)
    let t0 = Date(timeIntervalSince1970: 1000)
    var waits: [TimeInterval] = []
    for _ in 0..<6 {
      b.recordFailure(now: t0)
      waits.append(b.remaining(now: t0))
    }
    XCTAssertEqual(waits, [1, 2, 4, 8, 8, 8])
  }

  func testBackoffBlocksThenAllowsAndResetCancels() {
    var b = SSHReconnectBackoff(base: 2, cap: 30)
    let t0 = Date(timeIntervalSince1970: 0)
    XCTAssertEqual(b.remaining(now: t0), 0)
    b.recordFailure(now: t0)
    XCTAssertGreaterThan(b.remaining(now: t0.addingTimeInterval(1)), 0)
    XCTAssertEqual(b.remaining(now: t0.addingTimeInterval(2)), 0)
    b.recordFailure(now: t0)
    b.reset()
    XCTAssertEqual(b.consecutiveFailures, 0)
    XCTAssertEqual(b.remaining(now: t0), 0)
  }

  func testBackoffHugeFailureCountDoesNotOverflow() {
    var b = SSHReconnectBackoff(base: 1, cap: 30)
    for _ in 0..<5000 { b.recordFailure(now: Date(timeIntervalSince1970: 0)) }
    XCTAssertEqual(b.remaining(now: Date(timeIntervalSince1970: 0)), 30)
  }

  private func tempURL() -> URL {
    FileManager.default.temporaryDirectory
      .appendingPathComponent("mrw-restore-\(UUID().uuidString)/layout.json")
  }

  func testRestoreStoreRoundTripsSelection() throws {
    let url = tempURL()
    defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
    let store = SSHSessionRestoreStore(url: url)
    XCTAssertEqual(store.tabCount(forHost: "h1"), 1)
    store.save(hostID: "h1", tabCount: 3, selectedTabIndex: 2)
    let saved = try XCTUnwrap(store.load().first)
    XCTAssertEqual(saved.tabCount, 3)
    XCTAssertEqual(saved.selectedTabIndex, 2)
    XCTAssertEqual(SSHSessionRestoreStore(url: url).load(), [saved])
    let raw = String(decoding: try Data(contentsOf: url), as: UTF8.self)
    XCTAssertFalse(raw.lowercased().contains("password"))
    let obj = try JSONSerialization.jsonObject(with: Data(raw.utf8)) as? [[String: Any]]
    XCTAssertEqual(Set(obj?.first?.keys.map { $0 } ?? []), ["hostID", "tabCount", "selectedTabIndex", "schemaVersion", "paneLayouts"])
    store.save(hostID: "h1", tabCount: 1)
    XCTAssertEqual(store.load().first?.tabCount, 1)
  }

  func testRestoreStoreCorruptFileAndOutOfRangeAreSafe() throws {
    let url = tempURL()
    defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
    try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
    try Data("not json".utf8).write(to: url)
    let store = SSHSessionRestoreStore(url: url)
    XCTAssertEqual(store.tabCount(forHost: "h"), 1)
    try Data(#"[{"hostID":"h","tabCount":999},{"hostID":"","tabCount":2}]"#.utf8).write(to: url)
    XCTAssertEqual(store.load().first?.tabCount, SSHSessionRestoreStore.maxTabs)
    try Data(#"[{"hostID":"h","tabCount":3,"selectedTabIndex":99,"schemaVersion":1},{"hostID":"j","tabCount":2,"selectedTabIndex":-1,"schemaVersion":1}]"#.utf8).write(to: url)
    XCTAssertEqual(store.load().map(\.selectedTabIndex), [2, 0])
  }
  func testLegacyMigrationAndPaneLayoutRoundTrip() throws {
    let url = tempURL()
    defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
    try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
    try Data(#"[{"hostID":"h","tabCount":2,"schemaVersion":1,"selectedTabIndex":1}]"#.utf8).write(to: url)
    let store = SSHSessionRestoreStore(url: url)
    let migrated = try XCTUnwrap(store.load().first)
    XCTAssertEqual(migrated.schemaVersion, 2)
    XCTAssertEqual(migrated.paneLayouts.map(\.paneCount), [1, 1])
    var split = SSHPaneLayout()
    _ = split.split(split.paneIDs[0], orientation: .vertical)
    store.save(hostID: "h", tabCount: 2, selectedTabIndex: 1, paneLayouts: [split, migrated.paneLayouts[1]])
    XCTAssertEqual(store.load().first?.paneLayouts, [split, migrated.paneLayouts[1]])
    XCTAssertEqual(store.load().first?.selectedTabIndex, 1)
  }
  func testRepeatedTabLayoutsHaveIndependentPaneIDs() {
    var layout = SSHPaneLayout()
    _ = layout.split(layout.paneIDs[0], orientation: .horizontal)
    let restored = SSHSessionPlaceholder(hostID: "h", tabCount: 2, paneLayouts: [layout, layout])
    XCTAssertEqual(restored.paneLayouts.map(\.paneCount), [2, 2])
    XCTAssertTrue(Set(restored.paneLayouts[0].paneIDs).isDisjoint(with: restored.paneLayouts[1].paneIDs))
  }
}

