import Foundation
import XCTest
@testable import AppCore

/// SSH-04 / FR-004 / TC-003: protect credential references used by SSH settings.
final class CredentialUsageFixTests: XCTestCase {
  func testSSHSettingsCountAsUsageAndBlockDeletionUntilUnlinked() throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: directory) }
    let repository = try SQLiteHostRepository(databaseURL: directory.appendingPathComponent("metadata.sqlite"))
    defer { try? repository.close() }
    let credential = try repository.createCredentialRef(
      label: "SSH fixture", kind: .password,
      keychainItemID: KeychainCredentialStore.freshReference().encoded)
    let workspace = try repository.createWorkspace(name: "Default")
    let host = try repository.createHost(HostDraft(
      displayName: "Fixture", address: "127.0.0.1", environment: .staging, workspaceID: workspace.id))
    var settings = SSHConnectionSettings(
      username: "fixture", port: 22, auth: .keychainCredential, credentialID: credential.id)
    try repository.upsertSSHConnectionSettings(hostID: host.id, settings: settings)

    XCTAssertEqual(try repository.credentialRefUsageCount(id: credential.id), 1)
    XCTAssertThrowsError(try repository.deleteCredentialRef(id: credential.id)) { error in
      XCTAssertEqual(error as? SQLiteRepositoryError, .credentialRefInUse)
    }
    XCTAssertEqual(try repository.listCredentialRefs(), [credential])
    XCTAssertEqual(try repository.sshConnectionSettings(hostID: host.id), settings)

    settings.credentialID = nil
    try repository.upsertSSHConnectionSettings(hostID: host.id, settings: settings)
    XCTAssertEqual(try repository.credentialRefUsageCount(id: credential.id), 0)
    try repository.deleteCredentialRef(id: credential.id)
    XCTAssertTrue(try repository.listCredentialRefs().isEmpty)
  }
}
