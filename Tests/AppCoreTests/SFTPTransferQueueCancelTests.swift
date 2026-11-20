import XCTest
@testable import AppCore

@MainActor
final class SFTPTransferQueueCancelTests: XCTestCase {
  func testCancelAllOnEmptyQueueReturnsPromptly() async {
    let queue = SFTPTransferQueue()
    let start = Date()
    await queue.cancelAllAndWait(timeoutSeconds: 0.2)
    XCTAssertLessThan(Date().timeIntervalSince(start), 2)
    XCTAssertTrue(queue.items.isEmpty)
  }

  func testCancelAllFinishesRunningAndQueuedTransfers() async throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: directory) }
    let knownHosts = directory.appendingPathComponent("known_hosts")
    let agent = directory.appendingPathComponent("agent.sock")
    try Data().write(to: knownHosts)
    try Data().write(to: agent)
    let client = try NativeSFTPClient(configuration: NativeSSHConfiguration(
      host: "127.0.0.1", username: "user", knownHostsFileURL: knownHosts,
      authentication: .agent(socketURL: agent)))
    let queue = SFTPTransferQueue()
    for index in 0..<3 {
      _ = queue.enqueueUpload(client: client, localURL: directory.appendingPathComponent("missing"),
        remotePath: "/file\(index)", overwrite: false)
    }
    XCTAssertEqual(queue.items.filter { $0.status == .queued }.count, 1)
    await queue.cancelAllAndWait(timeoutSeconds: 2)
    XCTAssertFalse(queue.hasActiveTransfers)
    XCTAssertEqual(queue.items.count, 3)
    for item in queue.items {
      switch item.status {
      case .cancelled, .completed, .failed: break
      default: XCTFail("Transfer remained active")
      }
    }
  }
}
