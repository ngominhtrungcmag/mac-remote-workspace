import AppCore
import Foundation
import XCTest
@testable import MacRemoteWorkspace

final class HostMetricsTrustFixTests: XCTestCase {
  private final class Events: @unchecked Sendable {
    private let lock = NSLock()
    private var actions: [String] = []
    func append(_ action: String) { lock.lock(); actions.append(action); lock.unlock() }
    var all: [String] { lock.lock(); defer { lock.unlock() }; return actions }
  }

  @MainActor
  func testMetricsApprovalRecordsAuditEvent() async throws {
    let environment = ProcessInfo.processInfo.environment
    guard let address = environment["MRW_NATIVE_SSH_HOST"],
      let port = environment["MRW_NATIVE_SSH_PORT"]
    else { throw XCTSkip("Requires disposable loopback SSH fixture") }
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
    defer { try? FileManager.default.removeItem(at: directory) }
    let events = Events()
    let service = NativeSSHHostTrustService(
      knownHostsFileURL: directory.appendingPathComponent("known_hosts"),
      audit: { action, _, _, _ in events.append(action) })
    let host = HostRecord(id: UUID().uuidString, workspaceID: "test", displayName: "Fixture",
      address: address, environment: .development, version: 1, protocols: ["ssh"])
    let model = HostMetricsViewModel(host: host, trustService: service)
    defer { model.stop() }
    model.portString = port
    model.refresh()
    for _ in 0..<200 where model.trustChallenge == nil && model.errorMessage == nil {
      try await Task.sleep(for: .milliseconds(25))
    }
    XCTAssertNotNil(model.trustChallenge, model.errorMessage ?? "No challenge")
    model.approveTrustChallengeAndRefresh()
    for _ in 0..<200 where !events.all.contains("ssh.hostkey.trusted") {
      try await Task.sleep(for: .milliseconds(25))
    }
    XCTAssertTrue(events.all.contains("ssh.hostkey.trusted"))
  }

  @MainActor
  func testStopDiscardsPendingVerification() async throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
    defer { try? FileManager.default.removeItem(at: directory) }
    let host = HostRecord(id: UUID().uuidString, workspaceID: "test", displayName: "Loopback",
      address: "127.0.0.1", environment: .development, version: 1, protocols: ["ssh"])
    let model = HostMetricsViewModel(host: host, trustService: NativeSSHHostTrustService(
      knownHostsFileURL: directory.appendingPathComponent("known_hosts")))
    model.portString = "1"
    model.refresh()
    model.stop()
    try await Task.sleep(for: .milliseconds(200))
    XCTAssertFalse(model.isLoading)
    XCTAssertNil(model.trustChallenge)
    XCTAssertNil(model.errorMessage, "Cancelled verification must not publish a stale error")
  }
}
