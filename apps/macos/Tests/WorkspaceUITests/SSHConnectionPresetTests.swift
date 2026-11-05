import XCTest
@testable import MacRemoteWorkspace

final class SSHConnectionPresetTests: XCTestCase {
  func testDirectConnectionRequiresAnAgentOrExplicitSavedCredential() {
    var preset = SSHConnectionPreset()
    preset.auth = .password
    XCTAssertFalse(preset.canConnectWithoutPrompt)
    preset.credentialID = "saved-password"
    XCTAssertFalse(preset.canConnectWithoutPrompt)
    preset.auth = .keychainCredential
    XCTAssertTrue(preset.canConnectWithoutPrompt)
    preset.credentialID = nil
    XCTAssertFalse(preset.canConnectWithoutPrompt)
    preset.auth = .sshAgent
    XCTAssertTrue(preset.canConnectWithoutPrompt)
  }
}
