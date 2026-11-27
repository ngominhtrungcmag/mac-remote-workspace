import XCTest
@testable import AppCore

@MainActor
final class WorkspaceStoreRecoveryTests: XCTestCase {
  private final class Repository: HostRepository {
    enum Failure: Error { case injected }
    enum Point { case workspaces, groups, hosts }
    var failure: Point?
    var workspaces = [WorkspaceRecord(id: "w", name: "Workspace")]
    var groups = [HostGroupRecord(id: "g", workspaceID: "w", name: "Group")]
    var hosts = [HostRecord(id: "h", workspaceID: "w", groupID: "g", displayName: "Host", address: "host.example", environment: .development, version: 1)]

    func listWorkspaces() throws -> [WorkspaceRecord] { if failure == .workspaces { throw Failure.injected }; return workspaces }
    func listGroups(workspaceID: String) throws -> [HostGroupRecord] { if failure == .groups { throw Failure.injected }; return groups }
    func listHosts() throws -> [HostRecord] { if failure == .hosts { throw Failure.injected }; return hosts }
    func createWorkspace(name: String) throws -> WorkspaceRecord { throw Failure.injected }
    func updateWorkspace(id: String, expectedVersion: Int64, name: String) throws -> WorkspaceRecord { throw Failure.injected }
    func deleteWorkspace(id: String, expectedVersion: Int64) throws { throw Failure.injected }
    func createGroup(workspaceID: String, name: String) throws -> HostGroupRecord { throw Failure.injected }
    func updateGroup(id: String, expectedVersion: Int64, name: String) throws -> HostGroupRecord { throw Failure.injected }
    func deleteGroup(id: String, expectedVersion: Int64) throws { throw Failure.injected }
    func createHost(_ draft: HostDraft) throws -> HostRecord { throw Failure.injected }
    func updateHost(id: String, expectedVersion: Int64, draft: HostDraft) throws -> HostRecord { throw Failure.injected }
    func setHostFavorite(id: String, isFavorite: Bool) throws -> HostRecord { throw Failure.injected }
    func moveHost(id: String, expectedVersion: Int64, toWorkspaceID: String, groupID: String?) throws -> HostRecord { throw Failure.injected }
    func deleteHost(id: String) throws { throw Failure.injected }
    func importInventory(workspaces: [ImportedWorkspaceDraft], groups: [ImportedGroupDraft], hosts: [ImportedHostDraft], conflictPolicy: ImportConflictPolicy) throws -> ImportExecutionResult { throw Failure.injected }
  }

  func testInitializationFailureAndRetryRecovery() {
    for point in [Repository.Point.workspaces, .groups, .hosts] {
      let repository = Repository()
      repository.failure = point
      let store = WorkspaceStore(repository: repository)
      XCTAssertNotNil(store.storageError)
      XCTAssertTrue(store.workspaces.isEmpty)
      XCTAssertTrue(store.groups.isEmpty)
      XCTAssertTrue(store.hosts.isEmpty)
      repository.failure = nil
      store.retry()
      XCTAssertNil(store.storageError)
      XCTAssertEqual(store.workspaces, repository.workspaces)
      XCTAssertEqual(store.groups, repository.groups)
      XCTAssertEqual(store.hosts, repository.hosts)
    }
  }

  func testFailedReloadPreservesPreviousSnapshot() {
    let repository = Repository()
    let store = WorkspaceStore(repository: repository)
    let workspaces = store.workspaces, groups = store.groups, hosts = store.hosts
    repository.workspaces = [WorkspaceRecord(id: "new", name: "New")]
    repository.groups = []
    repository.failure = .hosts
    XCTAssertThrowsError(try store.reload())
    XCTAssertEqual(store.workspaces, workspaces)
    XCTAssertEqual(store.groups, groups)
    XCTAssertEqual(store.hosts, hosts)
  }

  func testFailedMutationPreservesSnapshot() {
    let repository = Repository()
    let store = WorkspaceStore(repository: repository)
    XCTAssertThrowsError(try store.createWorkspace(name: "New"))
    XCTAssertEqual(store.workspaces, repository.workspaces)
    XCTAssertEqual(store.groups, repository.groups)
    XCTAssertEqual(store.hosts, repository.hosts)
  }
}
