import Foundation
import XCTest
@testable import AppCore

final class SSHSessionLifecycleTests: XCTestCase {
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

