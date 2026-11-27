import AppCore
import XCTest
@testable import MacRemoteWorkspace

final class HostMetricsViewModelTests: XCTestCase {
  @MainActor
  func testInitialStateAndStop() {
    let host = HostRecord(id: UUID().uuidString, workspaceID: "test", displayName: "Host", address: "host.example", environment: .development, version: 1, protocols: ["ssh"])
    let model = HostMetricsViewModel(host: host)
    XCTAssertNil(model.metrics)
    XCTAssertNil(model.lastUpdated)
    XCTAssertNil(model.errorMessage)
    XCTAssertNil(model.trustChallenge)
    XCTAssertFalse(model.isLoading)
    XCTAssertEqual(model.pollInterval, .off)
    model.pollInterval = .seconds15
    model.stop()
    XCTAssertFalse(model.isLoading)
    XCTAssertNil(model.metrics)
  }
  @MainActor
  func testTrustedRefreshSucceeds() async throws {
    try await withAgentSocket {
      let model = HostMetricsViewModel(host: Self.host(), evaluateEndpoint: Self.trusted, fetchMetrics: Self.success)
      defer { model.stop() }
      model.refresh()
      try await waitUntil { !model.isLoading }
      XCTAssertFalse(model.isLoading)
      XCTAssertEqual(model.metrics?.operatingSystem, "Linux")
      XCTAssertEqual(model.metrics?.uptimeSeconds, 10)
      XCTAssertNotNil(model.lastUpdated)
      XCTAssertNil(model.errorMessage)
    }
  }

  @MainActor
  func testFetchErrorIsReported() async throws {
    try await withAgentSocket {
      let fake = MetricsFake(error: RemoteHostMetricsError.commandFailed("fixture failure"))
      let model = HostMetricsViewModel(host: Self.host(), evaluateEndpoint: Self.trusted, fetchMetrics: fake.fetch)
      defer { model.stop() }
      model.refresh()
      try await waitUntil { !model.isLoading }
      XCTAssertNotNil(model.errorMessage)
      XCTAssertNil(model.metrics)
      XCTAssertNil(model.lastUpdated)
    }
  }

  @MainActor
  func testHostVerificationFailureStopsPolling() async throws {
    try await withAgentSocket {
      let fake = MetricsFake(error: NativeSSHError.hostVerificationFailed(details: "fixture mismatch"))
      let sleeper = PollSleepFake()
      let model = HostMetricsViewModel(host: Self.host(), evaluateEndpoint: Self.trusted, fetchMetrics: fake.fetch, sleep: sleeper.sleep)
      defer { model.stop() }
      model.pollInterval = .seconds15
      try await waitUntil { sleeper.interval != nil }
      XCTAssertEqual(sleeper.interval, 15_000_000_000)
      model.refresh()
      try await waitUntil { !model.isLoading }
      XCTAssertNotNil(model.errorMessage)
      XCTAssertEqual(fake.calls, 1)
      try await waitUntil { sleeper.cancelled }
      XCTAssertEqual(fake.calls, 1)
      XCTAssertNil(model.metrics)
    }
  }

  @MainActor
  func testStopDiscardsInFlightResult() async throws {
    try await withAgentSocket {
      let fake = MetricsFake(blocks: true)
      let model = HostMetricsViewModel(host: Self.host(), evaluateEndpoint: Self.trusted, fetchMetrics: fake.fetch)
      defer { fake.release.signal(); model.stop() }
      model.refresh()
      try await waitUntil { fake.calls == 1 }
      model.stop()
      fake.release.signal()
      try await waitUntil { fake.finished }
      // Let the detached result return to the main actor after stop invalidated it.
      try await Task.sleep(nanoseconds: 50_000_000)
      XCTAssertFalse(model.isLoading)
      XCTAssertNil(model.metrics)
      XCTAssertNil(model.lastUpdated)
      XCTAssertNil(model.errorMessage)
    }
  }

  @MainActor
  func testUnknownTrustRequiresDecisionWithoutFetching() async throws {
    let fake = MetricsFake()
    let model = HostMetricsViewModel(host: Self.host(), evaluateEndpoint: Self.unknown, fetchMetrics: fake.fetch)
    defer { model.stop() }
    model.refresh()
    try await waitUntil { !model.isLoading }
    XCTAssertEqual(model.trustChallenge?.host, model.host.address)
    XCTAssertEqual(model.trustChallenge?.port, model.port)
    XCTAssertNil(model.errorMessage)
    XCTAssertEqual(fake.calls, 0)
  }

  @MainActor
  func testMissingAgentSocketRejectsFetch() async throws {
    let original = getenv("SSH_AUTH_SOCK").map { String(cString: $0) }
    unsetenv("SSH_AUTH_SOCK")
    defer {
      if let original { setenv("SSH_AUTH_SOCK", original, 1) } else { unsetenv("SSH_AUTH_SOCK") }
    }
    let fake = MetricsFake()
    let model = HostMetricsViewModel(host: Self.host(), evaluateEndpoint: Self.trusted, fetchMetrics: fake.fetch)
    defer { model.stop() }
    model.refresh()
    try await waitUntil { !model.isLoading }
    XCTAssertNotNil(model.errorMessage)
    XCTAssertNil(model.metrics)
    XCTAssertEqual(fake.calls, 0)
  }

  @MainActor
  private func waitUntil(_ condition: () -> Bool) async throws {
    for _ in 0..<200 {
      if condition() { return }
      try await Task.sleep(nanoseconds: 10_000_000)
    }
    XCTFail("Timed out waiting for metrics work")
  }

  @MainActor
  private func withAgentSocket(_ body: () async throws -> Void) async throws {
    let socket = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try Data().write(to: socket)
    let original = getenv("SSH_AUTH_SOCK").map { String(cString: $0) }
    setenv("SSH_AUTH_SOCK", socket.path, 1)
    defer {
      if let original { setenv("SSH_AUTH_SOCK", original, 1) } else { unsetenv("SSH_AUTH_SOCK") }
      try? FileManager.default.removeItem(at: socket)
    }
    try await body()
  }

  nonisolated private static func unknown(_ host: String, _ port: Int, _ cancelled: @escaping @Sendable () -> Bool) throws -> SSHHostTrustStatus {
    guard case .trusted(let key) = try trusted(host, port, cancelled) else { fatalError("Expected fixture key") }
    return .unknown(challenge: SSHHostTrustChallenge(host: host, port: port, presentedKey: key))
  }

  nonisolated private static func host() -> HostRecord {
    HostRecord(id: UUID().uuidString, workspaceID: "test", displayName: "Host", address: "host.example", environment: .development, version: 1, protocols: ["ssh"])
  }

  nonisolated private static func trusted(_ host: String, _ port: Int, _ cancelled: @escaping @Sendable () -> Bool) throws -> SSHHostTrustStatus {
    .trusted(matchedKey: SSHHostKeyRecord(rawLine: "host.example ssh-ed25519 AAAA", keyType: "ssh-ed25519", keyBase64: "AAAA", algorithm: "ED25519", fingerprintSHA256: "SHA256:test"))
  }

  nonisolated fileprivate static func success(_ config: NativeSSHConfiguration, _ cancelled: @escaping @Sendable () -> Bool) throws -> RemoteHostMetrics {
    try RemoteHostMetricsParser.parse("OS=Linux\nLOAD=1 2 3\nUPTIME=10\nMemTotal: 100 kB\nMemAvailable: 50 kB\nDF=/dev/root 100 40 60 40% /")
  }

}


private final class MetricsFake: @unchecked Sendable {
  private let lock = NSLock()
  private var count = 0
  private var didFinish = false
  private let error: (any Error)?
  private let blocks: Bool
  let release = DispatchSemaphore(value: 0)

  init(error: (any Error)? = nil, blocks: Bool = false) {
    self.error = error
    self.blocks = blocks
  }

  var calls: Int { lock.withLock { count } }
  var finished: Bool { lock.withLock { didFinish } }

  func fetch(_ config: NativeSSHConfiguration, _ cancelled: @escaping @Sendable () -> Bool) throws -> RemoteHostMetrics {
    lock.withLock { count += 1 }
    defer { lock.withLock { didFinish = true } }
    if blocks, release.wait(timeout: .now() + 3) == .timedOut {
      throw RemoteHostMetricsError.commandFailed("Fixture release timed out")
    }
    if let error { throw error }
    return try HostMetricsViewModelTests.success(config, cancelled)
  }
}

private final class PollSleepFake: @unchecked Sendable {
  private let lock = NSLock()
  private var recordedInterval: UInt64?
  private var wasCancelled = false

  var interval: UInt64? { lock.withLock { recordedInterval } }
  var cancelled: Bool { lock.withLock { wasCancelled } }

  func sleep(_ nanoseconds: UInt64) async throws {
    lock.withLock { recordedInterval = nanoseconds }
    do {
      try await Task.sleep(nanoseconds: nanoseconds)
    } catch {
      lock.withLock { wasCancelled = true }
      throw error
    }
  }
}
