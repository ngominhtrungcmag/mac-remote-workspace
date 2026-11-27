import CryptoKit
import XCTest
@testable import AppCore

final class SparkleSecurityPolicyTests: XCTestCase {
  func testHTTPSFeedRequired() {
    XCTAssertTrue(SparkleSecurityPolicy.isValidFeedURL("https://updates.example.com/appcast.xml"))
    for url in ["http://updates.example.com/appcast.xml", "file:///appcast.xml", "https://", "https://user:password@example.com/feed", "https://example.com/\n"] {
      XCTAssertFalse(SparkleSecurityPolicy.isValidFeedURL(url), url)
    }
  }

  func testUnsignedTamperedAndHTTPUpdatesRejected() throws {
    let key = Curve25519.Signing.PrivateKey()
    let payload = Data("release archive".utf8)
    let signature = try key.signature(for: payload).base64EncodedString()
    let publicKey = key.publicKey.rawRepresentation.base64EncodedString()
    let feed = "https://updates.example.com/appcast.xml"
    XCTAssertTrue(SparkleSecurityPolicy.verify(payload: payload, signature: signature, publicKey: publicKey, feedURL: feed))
    XCTAssertFalse(SparkleSecurityPolicy.verify(payload: payload, signature: nil, publicKey: publicKey, feedURL: feed))
    XCTAssertFalse(SparkleSecurityPolicy.verify(payload: payload, signature: signature, publicKey: nil, feedURL: feed))
    XCTAssertFalse(SparkleSecurityPolicy.verify(payload: Data("tampered".utf8), signature: signature, publicKey: publicKey, feedURL: feed))
    XCTAssertFalse(SparkleSecurityPolicy.verify(payload: payload, signature: signature, publicKey: publicKey, feedURL: "http://updates.example.com/feed"))
    XCTAssertFalse(SparkleSecurityPolicy.verify(payload: payload, signature: "invalid", publicKey: publicKey, feedURL: feed))
    XCTAssertFalse(SparkleSecurityPolicy.verify(payload: payload, signature: signature, publicKey: "invalid", feedURL: feed))
    XCTAssertFalse(SparkleSecurityPolicy.verify(payload: payload, signature: signature, publicKey: Curve25519.Signing.PrivateKey().publicKey.rawRepresentation.base64EncodedString(), feedURL: feed))
  }

  func testReleaseGatesAndExplicitOptInRequired() {
    XCTAssertFalse(SparkleSecurityPolicy.automaticUpdatesEnabledByDefault)
    XCTAssertFalse(SparkleSecurityPolicy.canEnableAutomaticUpdates(userOptedIn: true, developerIDSigned: false, hardenedRuntime: true, signedAppcastVerified: true))
    XCTAssertFalse(SparkleSecurityPolicy.canEnableAutomaticUpdates(userOptedIn: true, developerIDSigned: true, hardenedRuntime: false, signedAppcastVerified: true))
    XCTAssertFalse(SparkleSecurityPolicy.canEnableAutomaticUpdates(userOptedIn: true, developerIDSigned: true, hardenedRuntime: true, signedAppcastVerified: false))
    XCTAssertFalse(SparkleSecurityPolicy.canEnableAutomaticUpdates(userOptedIn: false, developerIDSigned: true, hardenedRuntime: true, signedAppcastVerified: true))
    XCTAssertTrue(SparkleSecurityPolicy.canEnableAutomaticUpdates(userOptedIn: true, developerIDSigned: true, hardenedRuntime: true, signedAppcastVerified: true))
  }
}
