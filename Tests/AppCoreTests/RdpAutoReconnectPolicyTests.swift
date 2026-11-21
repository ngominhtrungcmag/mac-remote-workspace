import XCTest
@testable import AppCore

final class RdpAutoReconnectPolicyTests: XCTestCase {
  func testServerErrorInfoTakesPrecedenceOverTransportFailure() {
    XCTAssertEqual(rdpSessionEndCode(errorInfo: 0xC, lastError: 0x2000D), 0x1000C)
    XCTAssertEqual(rdpSessionEndCode(errorInfo: 0xFFFF, lastError: 0x2000D), 0x1FFFF)
    XCTAssertEqual(rdpSessionEndCode(errorInfo: 0, lastError: 0x2000D), 0x2000D)
    XCTAssertEqual(rdpSessionEndCode(errorInfo: 0, lastError: 0), 0)
    XCTAssertEqual(rdpSessionEndCode(errorInfo: UInt32.max, lastError: 0), 0)
    XCTAssertEqual(rdpSessionEndCode(errorInfo: 0, lastError: 0x20009), 0x20009)
  }

  func testDisconnectMatrixAndAttemptBound() {
    let policy = RdpAutoReconnectPolicy()
    let reasons: [RdpDisconnectReason] = [.networkDrop, .serverEnded, .userInitiated, .helperCrashed, .authenticationFailed, .certificateRejected]
    for reason in reasons {
      for attempt in 0...6 {
        XCTAssertEqual(policy.delay(for: .disconnected(reason: reason), attempt: attempt, hadConnected: true, sample: 0) != nil,
                       reason == .networkDrop && (1...5).contains(attempt))
      }
      XCTAssertNil(policy.delay(for: .disconnected(reason: reason), attempt: 1, hadConnected: false))
    }
  }

  func testFailuresFailClosedAndOnlyRetryNetworkFailuresAfterAnAttempt() {
    let policy = RdpAutoReconnectPolicy()
    let errors: [RdpSessionError] = [.unavailable, .invalidEndpoint(""), .dnsResolutionFailed(""), .tcpConnectionFailed(""), .tlsHandshakeFailed(""), .certificateMismatch(details: ""), .credentialUnavailable(""), .protocolViolation(""), .helperProcessFailed("")]
    for error in errors {
      XCTAssertNil(policy.delay(for: .failed(error: error), attempt: 1, hadConnected: true))
      let network = error == .dnsResolutionFailed("") || error == .tcpConnectionFailed("")
      XCTAssertEqual(policy.delay(for: .failed(error: error), attempt: 2, hadConnected: true) != nil, network)
    }
    XCTAssertNotNil(policy.delay(for: .interrupted, attempt: 1, hadConnected: true))
  }

  func testDelayBoundsAndStableReset() {
    let policy = RdpAutoReconnectPolicy()
    for (index, delay) in [2.0, 4, 8, 16, 30].enumerated() {
      XCTAssertEqual(policy.delay(for: .interrupted, attempt: index + 1, hadConnected: true, sample: 0), delay)
      let jittered = policy.delay(for: .interrupted, attempt: index + 1, hadConnected: true, sample: 1)!
      XCTAssertEqual(jittered, delay * 0.8, accuracy: 0.001)
    }
    XCTAssertFalse(policy.shouldReset(connectedFor: 29.9))
    XCTAssertTrue(policy.shouldReset(connectedFor: 30))
  }
}
