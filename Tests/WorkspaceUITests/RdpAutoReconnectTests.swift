@testable import AppCore
import XCTest
@testable import MacRemoteWorkspace

final class RdpAutoReconnectTests: XCTestCase {
  @MainActor
  private func fixture(now: @escaping () -> Date = Date.init) -> RdpSessionWindowRegistry {
    let registry = RdpSessionWindowRegistry(now: now, sleep: { _ in throw CancellationError() }, observeRecovery: false)
    registry.open(windowID: "test", host: PreviewFixtures.host) {
      NativeRdpSession(
        configuration: .init(host: "fixture.invalid", username: "fixture", credentialRefID: nil),
        certificateVerifier: NativeRdpCertificateTrustService(repository: InMemoryRdpHostTrustRepository()),
        credentialResolver: RdpCredentialResolver(credentialLookup: { _ in nil }))
    }
    return registry
  }

  @MainActor
  private func send(_ state: NativeRdpSessionState, to registry: RdpSessionWindowRegistry) {
    registry.stateChanged(windowID: "test", sessionID: registry.entry(for: "test")!.session.id, state: state)
  }

  @MainActor
  func testNetworkDropRetriesFreshSessionsAndStopsAtFive() {
    let registry = fixture()
    send(.connected, to: registry)
    var sessionID = registry.entry(for: "test")!.session.id
    for attempt in 1...5 {
      send(attempt == 1 ? .disconnected(reason: .networkDrop) : .failed(error: .tcpConnectionFailed("offline")), to: registry)
      XCTAssertEqual(registry.entry(for: "test")?.retry?.attempt, attempt)
      registry.recoverPending()
      XCTAssertNotEqual(registry.entry(for: "test")?.session.id, sessionID)
      sessionID = registry.entry(for: "test")!.session.id
    }
    send(.interrupted, to: registry)
    XCTAssertNil(registry.entry(for: "test")?.retry)
    send(.failed(error: .dnsResolutionFailed("offline")), to: registry)
    XCTAssertNil(registry.entry(for: "test")?.retry)
    registry.recoverPending()
    XCTAssertEqual(registry.entry(for: "test")?.session.id, sessionID)
    registry.cancelAll()
  }

  @MainActor
  func testActualEndCodesReachRegistryWithoutRetryingUnknownOrServerEndings() async throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
    defer { try? FileManager.default.removeItem(at: directory) }
    for (errorInfo, lastError, retries): (UInt32, UInt32, Bool) in [
      (0xC, 0x2000D, false), (1, 0, false), (2, 0, false), (0xFFFF, 0x2000D, false),
      (0, 0, false), (UInt32.max, 0, false), (0, 0x20009, false),
      (0, 0x20006, true), (0, 0x2000D, true),
    ] {
      let code = rdpSessionEndCode(errorInfo: errorInfo, lastError: lastError)
      var wire = try RdpHelperMessage.connected.encoded()
      wire.append(try RdpHelperMessage.ended(code: code, message: "fixture", connected: true).encoded())
      try wire.write(to: directory.appendingPathComponent("messages"))
      let script = directory.appendingPathComponent("helper")
      try "#!/bin/sh\n/bin/cat '\(directory.path)/messages'\nexec /bin/cat > /dev/null\n"
        .write(to: script, atomically: true, encoding: .utf8)
      try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: script.path)
      let registry = RdpSessionWindowRegistry(sleep: { _ in throw CancellationError() }, observeRecovery: false)
      registry.open(windowID: "test", host: PreviewFixtures.host) {
        NativeRdpSession(
          configuration: .init(host: "fixture.invalid", username: "fixture", credentialRefID: nil),
          certificateVerifier: NativeRdpCertificateTrustService(repository: InMemoryRdpHostTrustRepository()),
          credentialResolver: RdpCredentialResolver(credentialLookup: { _ in nil }), helperURL: script)
      }
      let session = registry.entry(for: "test")!.session
      let ended = expectation(description: "helper ending reaches registry")
      session.onStateChange = { state in
        Task { @MainActor in
          registry.stateChanged(windowID: "test", sessionID: session.id, state: state)
          if case .disconnected = state { ended.fulfill() }
        }
      }
      try await session.connect()
      await fulfillment(of: [ended], timeout: 3)
      XCTAssertEqual(session.state, .disconnected(reason: retries ? .networkDrop : .serverEnded), "code: \(code)")
      XCTAssertEqual(registry.entry(for: "test")?.retry != nil, retries, "code: \(code)")
      registry.recoverPending()
      XCTAssertEqual(registry.entry(for: "test")?.session.id != session.id, retries)
      session.onStateChange = nil
      registry.cancelAll()
      await session.disconnect()
    }
  }

  @MainActor
  func testUnsafeReasonsNeverRetry() {
    let states: [NativeRdpSessionState] = [
      .disconnected(reason: .authenticationFailed), .disconnected(reason: .certificateRejected),
      .disconnected(reason: .userInitiated), .disconnected(reason: .helperCrashed), .disconnected(reason: .serverEnded),
      .failed(error: .certificateMismatch(details: "changed")), .failed(error: .credentialUnavailable("locked"))]
    for state in states {
      let registry = fixture()
      send(.connected, to: registry)
      send(state, to: registry)
      XCTAssertNil(registry.entry(for: "test")?.retry)
      registry.cancelAll()
    }
  }

  @MainActor
  func testCloseCancelAndQuitPreventPendingAttempt() {
    for action in 0...2 {
      let registry = fixture()
      send(.connected, to: registry)
      send(.disconnected(reason: .networkDrop), to: registry)
      let sessionID = registry.entry(for: "test")!.session.id
      if action == 0 { registry.close(windowID: "test", sessionID: sessionID) }
      if action == 1 { registry.cancelRetry(windowID: "test") }
      if action == 2 { registry.cancelAll() }
      registry.recoverPending()
      if action == 0 { XCTAssertNil(registry.entry(for: "test")) }
      else { XCTAssertEqual(registry.entry(for: "test")?.session.id, sessionID) }
      registry.cancelAll()
    }
  }

  @MainActor
  func testManualReconnectAndStableConnectionResetCounter() {
    var clock = Date(timeIntervalSince1970: 100)
    let registry = fixture(now: { clock })
    send(.connected, to: registry)
    send(.interrupted, to: registry)
    registry.recoverPending()
    XCTAssertEqual(registry.entry(for: "test")?.attempts, 1)
    send(.connected, to: registry)
    clock = clock.addingTimeInterval(30)
    send(.disconnected(reason: .networkDrop), to: registry)
    XCTAssertEqual(registry.entry(for: "test")?.retry?.attempt, 1)
    registry.recoverPending()
    registry.reconnect(windowID: "test")
    XCTAssertEqual(registry.entry(for: "test")?.attempts, 0)
    XCTAssertNil(registry.entry(for: "test")?.retry)
    registry.cancelAll()
  }

  @MainActor
  func testInitialFailureAndStaleSessionCannotRetry() {
    let registry = fixture()
    send(.failed(error: .tcpConnectionFailed("offline")), to: registry)
    XCTAssertNil(registry.entry(for: "test")?.retry)
    let old = registry.entry(for: "test")!.session.id
    registry.reconnect(windowID: "test")
    registry.stateChanged(windowID: "test", sessionID: old, state: .connected)
    send(.disconnected(reason: .networkDrop), to: registry)
    XCTAssertNil(registry.entry(for: "test")?.retry)
    registry.cancelAll()
  }
  @MainActor
  func testCertificatePromptStopsAutomaticRecoveryWithoutDisconnectingPrompt() async {
    let registry = fixture()
    send(.connected, to: registry)
    send(.disconnected(reason: .networkDrop), to: registry)
    registry.recoverPending()
    let session = registry.entry(for: "test")!.session
    let certificate = RdpCertificateRecord(host: "fixture.invalid", port: 3389,
      sha256Fingerprint: String(repeating: "A", count: 64), subjectCN: "fixture", issuerCN: "fixture")
    send(.verifyingCertificate(challenge: .init(host: certificate.host, port: certificate.port,
      presentedCertificate: certificate)), to: registry)
    XCTAssertNil(registry.entry(for: "test")?.retry)
    registry.recoverPending()
    await Task.yield()
    XCTAssertEqual(registry.entry(for: "test")?.session.id, session.id)
    XCTAssertEqual(session.state, .idle, "The registry must leave the transport waiting for explicit trust")
    registry.cancelAll()
  }

  @MainActor
  func testInjectedSchedulerRunsWithoutWaitingForRealTime() async {
    let clock = ReconnectTestClock()
    let registry = RdpSessionWindowRegistry(now: { clock.date }, sleep: { seconds in
      await clock.advance(seconds)
    }, observeRecovery: false)
    let attempted = expectation(description: "scheduled reconnect")
    var creations = 0
    registry.open(windowID: "test", host: PreviewFixtures.host) {
      creations += 1
      if creations == 2 { attempted.fulfill() }
      return NativeRdpSession(
        configuration: .init(host: "fixture.invalid", username: "fixture", credentialRefID: nil),
        certificateVerifier: NativeRdpCertificateTrustService(repository: InMemoryRdpHostTrustRepository()),
        credentialResolver: RdpCredentialResolver(credentialLookup: { _ in nil }))
    }
    send(.connected, to: registry)
    send(.disconnected(reason: .networkDrop), to: registry)
    await fulfillment(of: [attempted], timeout: 2)
    XCTAssertEqual(creations, 2)
    XCTAssertEqual(registry.entry(for: "test")?.attempts, 1)
    registry.recoverPending()
    XCTAssertEqual(creations, 2)
    registry.cancelAll()
  }

}


@MainActor
private final class ReconnectTestClock {
  var date = Date(timeIntervalSince1970: 100)
  func advance(_ seconds: TimeInterval) { date = date.addingTimeInterval(seconds) }
}
