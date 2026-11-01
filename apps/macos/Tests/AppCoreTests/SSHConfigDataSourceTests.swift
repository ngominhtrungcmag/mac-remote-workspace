import Foundation
import XCTest
@testable import AppCore

final class SSHConfigDataSourceTests: XCTestCase {
  private var tempDir: URL!
  private var repository: SQLiteHostRepository!

  override func setUpWithError() throws {
    tempDir = FileManager.default.temporaryDirectory.appendingPathComponent("mrw-sshcfg-\(UUID().uuidString)")
    try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
    repository = try SQLiteHostRepository(databaseURL: tempDir.appendingPathComponent("m.sqlite"))
  }

  override func tearDownWithError() throws {
    try? repository.close()
    try? FileManager.default.removeItem(at: tempDir)
  }

  func testParsesHostsSkipsWildcardsAndDetectsConflicts() throws {
    let ws = try repository.createWorkspace(name: "Local")
    _ = try repository.createHost(HostDraft(
      displayName: "old", address: "web.example.com", environment: .development,
      workspaceID: ws.id, groupID: nil))
    let p = try InventoryImportExportService.previewSSHConfig(text: """
      Host *
        User root
      Host web db
        HostName web.example.com
      Host bare
      Host staging
        HostName = 10.0.0.5
      """, repository: repository)
    XCTAssertEqual(p.hosts.map(\.displayName), ["web", "db", "bare", "staging"])
    XCTAssertEqual(p.hosts.last?.address, "10.0.0.5")
    XCTAssertEqual(p.hosts[2].address, "bare")
    XCTAssertTrue(p.conflicts.contains { $0.address == "web.example.com" })
    XCTAssertTrue(p.canImport)
  }

  func testSecretsAndCommandsNeverImported() throws {
    let canary = "CANARY-SECRET-9f3a"
    let p = try InventoryImportExportService.previewSSHConfig(text: """
      Host prod
        HostName prod.example.com
        IdentityFile ~/.ssh/\(canary)
        Password \(canary)
        ProxyCommand sh -c 'echo \(canary)'
      Include /etc/\(canary)
      """, repository: repository)
    XCTAssertEqual(p.hosts.count, 1)
    XCTAssertEqual(p.hosts[0].address, "prod.example.com")
    XCTAssertFalse("\(p)".contains(canary))
  }

  func testMalformedInput() throws {
    XCTAssertThrowsError(try InventoryImportExportService.previewSSHConfig(text: "", repository: repository))
    XCTAssertThrowsError(try InventoryImportExportService.previewSSHConfig(text: "garbage\n#x", repository: repository))
    XCTAssertThrowsError(try InventoryImportExportService.previewSSHConfig(text: "Host a\0b", repository: repository))
    XCTAssertThrowsError(try InventoryImportExportService.previewSSHConfig(
      text: String(repeating: "#", count: 2_000_000), repository: repository))
    let p = try InventoryImportExportService.previewSSHConfig(
      text: "Host evil\n HostName -oProxyCommand=x\nHost ok", repository: repository)
    XCTAssertFalse(p.canImport)
    XCTAssertEqual(p.hosts.map(\.displayName), ["ok"])
  }
}
