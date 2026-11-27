import XCTest
import AppCore
import os
@testable import MacRemoteWorkspace

final class ShellDestinationTests: XCTestCase {
  func testServicesReuseInjectedRepository() throws {
    let url = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: url) }
    let repository = try SQLiteHostRepository(databaseURL: url)
    let openCount = OSAllocatedUnfairLock(initialState: 0)
    let services = AppServices(repositoryProvider: {
      openCount.withLock { $0 += 1 }
      return repository
    })
    XCTAssertTrue(try services.openHostRepository() === repository)
    XCTAssertTrue(try services.openHostRepository() === services.openHostRepository())
    XCTAssertEqual(openCount.withLock { $0 }, 1)
  }

  @MainActor
  func testWorkspaceStoreUsesSharedServiceRepository() throws {
    let url = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: url) }
    let repository = try SQLiteHostRepository(databaseURL: url)
    let openCount = OSAllocatedUnfairLock(initialState: 0)
    let services = AppServices(repositoryProvider: {
      openCount.withLock { $0 += 1 }
      return repository
    })
    let store = WorkspaceStore(repositoryProvider: { try services.openHostRepository() })
    try store.createWorkspace(name: "Shared")
    XCTAssertEqual(try services.openHostRepository().listWorkspaces().map(\.name), ["Shared"])
    XCTAssertTrue(try services.openHostRepository() === repository)
    XCTAssertEqual(openCount.withLock { $0 }, 1)
  }

  @MainActor
  func testWorkspaceStoreRetriesFailedRepositoryProvider() throws {
    let url = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: url) }
    let repository = try SQLiteHostRepository(databaseURL: url)
    var shouldFail = true
    let store = WorkspaceStore(repositoryProvider: {
      if shouldFail { throw CocoaError(.fileReadUnknown) }
      return repository
    })
    XCTAssertNotNil(store.storageError)
    shouldFail = false
    store.retry()
    XCTAssertNil(store.storageError)
    try store.createWorkspace(name: "Recovered")
    XCTAssertEqual(store.workspaces.map(\.name), ["Recovered"])
  }

  func testStoredSelectionRoundTripsAndRejectsInvalidValues() {
    let selections: [ShellDestination] = [.inventory(.all), .inventory(.favorites), .inventory(.workspace("abc-def")), .inventory(.group("xyz")), .security(.knownHosts), .security(.transfers)]
    for selection in selections {
      XCTAssertEqual(ShellDestination(storedID: selection.id), selection)
    }
    XCTAssertNil(ShellDestination(storedID: "security-hosts"))
    XCTAssertNil(ShellDestination(storedID: "unknown"))
  }
}
