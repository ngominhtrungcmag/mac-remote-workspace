import Foundation
import XCTest
import AppCore
@testable import MacRemoteWorkspace

final class SSHConnectionPresetFixTests: XCTestCase {
  func testUnsetAndBlankDefaultsUseLocalUsernameWithoutChangingSavedSettings() throws {
    let defaults = UserDefaults.standard
    let oldUsername = defaults.object(forKey: "defaultSSHUsername")
    defer { defaults.set(oldUsername, forKey: "defaultSSHUsername") }
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: directory) }
    let repository = try SQLiteHostRepository(databaseURL: directory.appendingPathComponent("metadata.sqlite"))
    defer { try? repository.close() }
    let workspace = try repository.createWorkspace(name: "Default")
    let host = try repository.createHost(HostDraft(
      displayName: "Fixture", address: "127.0.0.1", environment: .staging, workspaceID: workspace.id))
    let saved = SSHConnectionSettings(username: "", port: 2222)
    try repository.upsertSSHConnectionSettings(hostID: host.id, settings: saved)

    for username: String? in [nil, "", "   \t\n"] {
      defaults.set(username, forKey: "defaultSSHUsername")
      XCTAssertEqual(SSHConnectionPreset().username, NSUserName())
      XCTAssertEqual(try SSHConnectionPreset.load(hostID: "unsaved", repository: repository).username, NSUserName())
      XCTAssertEqual(try SSHConnectionPreset.load(hostID: host.id, repository: repository), saved)
    }
  }
}
