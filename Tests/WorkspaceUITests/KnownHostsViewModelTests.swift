import AppCore
import Combine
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
    var cancellables = Set<AnyCancellable>()
    model.$isLoading.dropFirst().filter { !$0 }.prefix(1).sink { _ in loaded.fulfill() }.store(in: &cancellables)
    model.loadEntries()
    wait(for: [loaded], timeout: 5)
    XCTAssertEqual(model.entries.count, 2)
    model.searchQuery = " BETA "
    XCTAssertEqual(model.filteredEntries.map(\.hostPattern), ["beta.example"])
    model.searchQuery = "  "
    XCTAssertEqual(model.filteredEntries.count, 2)
    let entry = try XCTUnwrap(model.entries.first)
    model.selectedEntry = entry
    model.confirmRemoval(for: entry)
    let removed = expectation(description: "entry removed")
    model.$entries.dropFirst().filter { $0.count == 1 }.sink { _ in removed.fulfill() }.store(in: &cancellables)
    model.removeEntry(entry)
    wait(for: [removed], timeout: 5)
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
    var cancellables = Set<AnyCancellable>()
    let loaded = expectation(description: "missing file loaded")
    model.$isLoading.dropFirst().filter { !$0 }.prefix(1).sink { _ in loaded.fulfill() }.store(in: &cancellables)
    model.loadEntries()
    wait(for: [loaded], timeout: 5)
    XCTAssertTrue(model.entries.isEmpty)
    XCTAssertNil(model.errorMessage)
    try FileManager.default.createDirectory(at: file, withIntermediateDirectories: false)
    let failed = expectation(description: "file error")
    model.$errorMessage.compactMap { $0 }.prefix(1).sink { _ in failed.fulfill() }.store(in: &cancellables)
    model.loadEntries()
    wait(for: [failed], timeout: 5)
    XCTAssertNotNil(model.errorMessage)
  }
}
