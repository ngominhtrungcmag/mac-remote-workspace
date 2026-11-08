import XCTest
@testable import AppCore

final class InventoryExportAllowlistTests: XCTestCase {
  func testExportRejectsUnknownAndSecretFields() throws {
    let base: [String: Any] = ["schema_version": 1, "generated_at": "now", "workspaces": [], "groups": [], "hosts": [], "secrets_included": false]
    try InventoryImportExportService.validateExportFields(JSONSerialization.data(withJSONObject: base))
    for key in ["password", "unknown"] {
      var modified = base
      modified["hosts"] = [["id": "1", key: "value"]]
      XCTAssertThrowsError(try InventoryImportExportService.validateExportFields(JSONSerialization.data(withJSONObject: modified)))
    }
  }
}
