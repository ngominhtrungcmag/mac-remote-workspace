import Foundation
import XCTest
@testable import AppCore

/// docs/09-security §4 / FR-006 / FR-013: explicit host-key rotation is audited; mismatch stays fail-closed.
final class HostKeyRotationAuditTests: XCTestCase {
  private final class Events: @unchecked Sendable {
    private let lock = NSLock()
    private var items: [(action: String, entity: String)] = []
    func add(_ a: String, _ e: String) { lock.lock(); items.append((a, e)); lock.unlock() }
    var all: [(action: String, entity: String)] { lock.lock(); defer { lock.unlock() }; return items }
    func count(_ action: String) -> Int { all.filter { $0.action == action }.count }
  }

  private var dir: URL!
  private var file: URL!
  private var events: Events!
  private var service: NativeSSHHostTrustService!

  override func setUpWithError() throws {
    dir = FileManager.default.temporaryDirectory.appendingPathComponent("mrw-rotate-\(UUID().uuidString)")
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
    file = dir.appendingPathComponent("known_hosts")
    events = Events()
    let sink = events!
    service = NativeSSHHostTrustService(knownHostsFileURL: file, audit: { action, entity, _, _ in sink.add(action, entity) })
  }

  override func tearDownWithError() throws {
    try? FileManager.default.removeItem(at: dir)
  }

  private func makeKey() throws -> SSHHostKeyRecord {
    let keyPath = dir.appendingPathComponent("id_\(UUID().uuidString)")
    let gen = Process()
    gen.executableURL = URL(fileURLWithPath: "/usr/bin/ssh-keygen")
    gen.arguments = ["-q", "-N", "", "-t", "ed25519", "-f", keyPath.path]
    try gen.run()
    gen.waitUntilExit()
    guard gen.terminationStatus == 0 else { throw XCTSkip("ssh-keygen unavailable") }
    let pub = try String(contentsOfFile: keyPath.path + ".pub", encoding: .utf8)
    let parts = pub.split(whereSeparator: { $0.isWhitespace })
    return try service.parseHostKeyLine("127.0.0.1 \(parts[0]) \(parts[1])")
  }

  private func challenge(_ key: SSHHostKeyRecord) -> SSHHostTrustChallenge {
    SSHHostTrustChallenge(host: "127.0.0.1", port: 22, presentedKey: key)
  }

  func testRotationEmitsOneRotatedEventAndReplacesKey() throws {
    let oldKey = try makeKey()
    let newKey = try makeKey()
    try service.approveChallenge(challenge(oldKey), expectedHost: "127.0.0.1", expectedPort: 22)

    try service.rotateKnownHostKey(challenge(newKey), expectedHost: "127.0.0.1", expectedPort: 22)

    let rotated = events.all.filter { $0.action == "ssh.hostkey.rotated" }
    XCTAssertEqual(rotated.count, 1)
    XCTAssertEqual(
      rotated.first?.entity,
      "127.0.0.1:22 old=\(oldKey.fingerprintSHA256) new=\(newKey.fingerprintSHA256)")

    let recorded = try service.queryRecordedKeys(host: "127.0.0.1", port: 22)
    XCTAssertEqual(recorded.map(\.keyBase64), [newKey.keyBase64])
    // Old key no longer trusted: approving it again is now a blocked mismatch.
    XCTAssertThrowsError(try service.approveChallenge(challenge(oldKey), expectedHost: "127.0.0.1", expectedPort: 22))
  }

  func testMismatchWithoutRotationRejectsAndDoesNotRotate() throws {
    let oldKey = try makeKey()
    let newKey = try makeKey()
    try service.approveChallenge(challenge(oldKey), expectedHost: "127.0.0.1", expectedPort: 22)

    XCTAssertThrowsError(try service.approveChallenge(challenge(newKey), expectedHost: "127.0.0.1", expectedPort: 22)) {
      guard case SSHHostTrustError.mismatchBlocked = $0 else { return XCTFail("unexpected \($0)") }
    }
    XCTAssertEqual(events.count("ssh.hostkey.rejected"), 1)
    XCTAssertEqual(events.count("ssh.hostkey.rotated"), 0)
    XCTAssertEqual(try service.queryRecordedKeys(host: "127.0.0.1", port: 22).map(\.keyBase64), [oldKey.keyBase64])
  }

  func testRotationWithoutExistingEntryFailsAndDoesNotEmit() throws {
    let newKey = try makeKey()
    XCTAssertThrowsError(try service.rotateKnownHostKey(challenge(newKey), expectedHost: "127.0.0.1", expectedPort: 22)) {
      guard case SSHHostTrustError.hostKeyNotFound = $0 else { return XCTFail("unexpected \($0)") }
    }
    XCTAssertEqual(events.count("ssh.hostkey.rotated"), 0)
    XCTAssertTrue(try service.queryRecordedKeys(host: "127.0.0.1", port: 22).isEmpty)
  }

  func testRotationToAlreadyTrustedKeyIsRejectedWithoutEvent() throws {
    let key = try makeKey()
    try service.approveChallenge(challenge(key), expectedHost: "127.0.0.1", expectedPort: 22)
    XCTAssertThrowsError(try service.rotateKnownHostKey(challenge(key), expectedHost: "127.0.0.1", expectedPort: 22))
    XCTAssertEqual(events.count("ssh.hostkey.rotated"), 0)
  }
}
