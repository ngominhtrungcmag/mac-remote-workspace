import AppCore
import XCTest
@testable import MacRemoteWorkspace

final class SelectedHostActionsTests: XCTestCase {
  func testProtocolSupportIsCaseInsensitiveAndDoesNotInferUnsupportedProtocols() {
    let host = HostRecord(id: "1", workspaceID: "w", displayName: "Host", address: "example.com", environment: .development, version: 1, protocols: ["SSH"])
    let actions = SelectedHostActions(host: host, connect: {}, sftp: {}, rdp: {}, edit: {}, delete: {})
    XCTAssertTrue(actions.supports("ssh"))
    XCTAssertFalse(actions.supports("rdp"))
  }
}

extension SelectedHostActionsTests {
  func testDefaultProtocolUsesFirstSupportedProtocol() {
    let host = HostRecord(id: "2", workspaceID: "w", displayName: "Host", address: "example.com", environment: .development, version: 1, protocols: ["other", "RDP", "ssh"])
    XCTAssertEqual(host.defaultConnectionProtocol, "rdp")
    XCTAssertTrue(host.supportsProtocol("SSH"))
  }
}
