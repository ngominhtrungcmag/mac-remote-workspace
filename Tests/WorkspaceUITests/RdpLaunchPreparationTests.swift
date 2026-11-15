import AppCore
import XCTest
@testable import MacRemoteWorkspace

final class RdpLaunchPreparationTests: XCTestCase {
  @MainActor
  func testSlowPreparationDoesNotBlockMainActor() async throws {
    let started = expectation(description: "background preparation started")
    let release = DispatchSemaphore(value: 0)
    let task = Task {
      try await RdpLaunchPreparation.load(hostID: "fixture", launcher: RdpLauncher(), openRepository: {
        XCTAssertFalse(Thread.isMainThread)
        started.fulfill()
        _ = release.wait(timeout: .now() + 2)
        throw CancellationError()
      })
    }
    await fulfillment(of: [started], timeout: 1)
    release.signal()
    do { _ = try await task.value; XCTFail("Expected preparation error") }
    catch is CancellationError { }
  }

  func testPreparationPreservesConfiguredProfileAndMissingClient() async throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: directory) }
    let url = directory.appendingPathComponent("metadata.sqlite")
    let repository = try SQLiteHostRepository(databaseURL: url)
    let workspace = try repository.createWorkspace(name: "Fixture")
    let host = try repository.createHost(HostDraft(
      displayName: "Windows", address: "127.0.0.1", environment: .development,
      workspaceID: workspace.id, protocols: ["rdp"]))
    let ref = try repository.createCredentialRef(label: "Fixture", kind: .rdpPassword, keychainItemID: "fixture/unused")
    try repository.upsertRdpProfile(hostID: host.id, port: 3390, username: "fixture-user", credentialRefID: ref.id)
    try repository.close()
    let result = try await RdpLaunchPreparation.load(
      hostID: host.id, launcher: RdpLauncher(searchRoots: []),
      openRepository: { try SQLiteHostRepository(databaseURL: url) })
    XCTAssertEqual(result.defaults?.port, 3390)
    XCTAssertEqual(result.defaults?.username, "fixture-user")
    XCTAssertEqual(result.defaults?.credentialRefID, ref.id)
    XCTAssertEqual(result.credentialRefs.map(\.id), [ref.id])
    XCTAssertFalse(result.clientAvailable)
  }

  @MainActor
  func testCancelledPreparationDoesNotReturnLaunchData() async throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: directory) }
    let url = directory.appendingPathComponent("metadata.sqlite")
    let started = expectation(description: "preparation started")
    let release = DispatchSemaphore(value: 0)
    let task = Task {
      try await RdpLaunchPreparation.load(hostID: "fixture", launcher: RdpLauncher(searchRoots: []), openRepository: {
        started.fulfill()
        _ = release.wait(timeout: .now() + 2)
        return try SQLiteHostRepository(databaseURL: url)
      })
    }
    await fulfillment(of: [started], timeout: 1)
    task.cancel()
    release.signal()
    do { _ = try await task.value; XCTFail("Cancelled sheet must not autoconnect") }
    catch is CancellationError { }
  }

  func testInventoryRdpEligibility() {
    func host(_ protocols: [String]) -> HostRecord {
      HostRecord(id: "fixture", workspaceID: "workspace", displayName: "Fixture",
                 address: "127.0.0.1", environment: .development, version: 1, protocols: protocols)
    }
    XCTAssertNil(InventorySheet.rdpLaunch(for: host(["ssh"])))
    XCTAssertNotNil(InventorySheet.rdpLaunch(for: host(["rdp"])))
    XCTAssertNotNil(InventorySheet.rdpLaunch(for: host(["ssh", "rdp"])))
  }
}
