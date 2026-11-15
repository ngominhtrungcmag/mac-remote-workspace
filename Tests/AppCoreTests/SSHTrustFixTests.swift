import XCTest
@testable import AppCore

final class SSHTrustFixTests: XCTestCase {
  private func key(_ type: String, _ value: String) -> SSHHostKeyRecord {
    SSHHostKeyRecord(rawLine: "h \(type) \(value)", keyType: type, keyBase64: value,
      comment: nil, algorithm: type, bitLength: nil, fingerprintSHA256: "x", visualArt: nil)
  }

  func testConflictWinsOverMatchingAlgorithm() {
    let ed = key("ssh-ed25519", "old"), rsa = key("ssh-rsa", "same")
    let changed = key("ssh-ed25519", "new")
    for presented in [[rsa, changed], [changed, rsa]] {
      guard case .mismatch(_, let shown) = NativeSSHHostTrustService.classify(
        recordedKeys: [rsa, ed], presentedKeys: presented, host: "h", port: 22)
      else { return XCTFail("A matching RSA key must not mask a changed Ed25519 key") }
      XCTAssertEqual(shown.keyBase64, "new")
    }
  }

  func testUnknownTrustedAndAlgorithmReplacement() {
    let ed = key("ssh-ed25519", "new"), rsa = key("ssh-rsa", "old")
    guard case .unknown = NativeSSHHostTrustService.classify(
      recordedKeys: [], presentedKeys: [ed], host: "h", port: 22)
    else { return XCTFail("First use requires approval") }
    guard case .trusted = NativeSSHHostTrustService.classify(
      recordedKeys: [ed], presentedKeys: [ed], host: "h", port: 22)
    else { return XCTFail("Unchanged key is trusted") }
    guard case .mismatch = NativeSSHHostTrustService.classify(
      recordedKeys: [rsa], presentedKeys: [ed], host: "h", port: 22)
    else { return XCTFail("Algorithm replacement requires rotation") }
  }
}
