import AppCore
import Foundation
import XCTest
@testable import MacRemoteWorkspace

final class KnownHostsViewModelTests: XCTestCase {
  @MainActor
  func testLoadFilterAndRemove() throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
    defer { try? FileManager.default.removeItem(at: directory) }
    let file = directory.appendingPathComponent("known_hosts")
    let key = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAILM+rvN+ot98qgEN796jTiQfZfG1KaT0PtFDJ/XFSqti"
    try "alpha.example \(key) first\nbeta.example \(key) second\n".write(to: file, atomically: true, encoding: .utf8)
    try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: file.path)
    let model = KnownHostsViewModel(trustService: NativeSSHHostTrustService(knownHostsFileURL: file))
    let loaded = expectation(description: "entries loaded")
    model.loadEntries()
    awaitState(timeout: 5, expectation: loaded) { !model.isLoading && model.entries.count == 2 }
    XCTAssertEqual(model.entries.count, 2)
    model.searchQuery = " BETA "
    XCTAssertEqual(model.filteredEntries.map(\.hostPattern), ["beta.example"])
    model.searchQuery = "  "
    XCTAssertEqual(model.filteredEntries.count, 2)
    let entry = try XCTUnwrap(model.entries.first)
    model.selectedEntry = entry
    model.confirmRemoval(for: entry)
    let removed = expectation(description: "entry removed")
    model.removeEntry(entry)
    awaitState(timeout: 5, expectation: removed) { model.entries.count == 1 }
    XCTAssertEqual(model.entries.map(\.hostPattern), ["beta.example"])
    XCTAssertNil(model.selectedEntry)
    XCTAssertNil(model.entryPendingDeletion)
  }

  @MainActor
  func testMissingFileAndFileError() throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: directory) }
    let file = directory.appendingPathComponent("known_hosts")
    let model = KnownHostsViewModel(trustService: NativeSSHHostTrustService(knownHostsFileURL: file))
    let loaded = expectation(description: "missing file loaded")
    model.loadEntries()
    awaitState(timeout: 5, expectation: loaded) { !model.isLoading }
    XCTAssertTrue(model.entries.isEmpty)
    XCTAssertNil(model.errorMessage)
    try FileManager.default.createDirectory(at: file, withIntermediateDirectories: false)
    let failed = expectation(description: "file error")
    model.loadEntries()
    awaitState(timeout: 5, expectation: failed) { model.errorMessage != nil }
    XCTAssertNotNil(model.errorMessage)
  }

  @MainActor
  private func awaitState(timeout: TimeInterval, expectation: XCTestExpectation, condition: () -> Bool) {
    let deadline = Date().addingTimeInterval(timeout)
    while !condition() && Date() < deadline {
      RunLoop.current.run(until: Date().addingTimeInterval(0.01))
    }
    if condition() { expectation.fulfill() }
    wait(for: [expectation], timeout: 0)
  }
}
