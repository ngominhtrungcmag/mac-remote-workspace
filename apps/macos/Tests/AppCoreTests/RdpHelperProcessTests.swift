import Darwin
import Foundation
import XCTest

@testable import AppCore

final class RdpHelperProcessTests: XCTestCase {
  func testMessageRoundTrip() throws {
    let messages: [RdpHelperMessage] = [
      .start(host: "h", port: 3389, width: 1920, height: 1080, scaleFactor: 200),
      .trustDecision(accepted: true, username: "u", domain: nil, password: "p"),
      .key(scancode: 0x1E, isExtended: true, isKeyUp: false),
      .pointer(x: 1, y: 2, buttonFlags: 4),
      .resize(width: 800, height: 600, scaleFactor: 100),
      .clipboardActive(true),
      .abort,
      .certificate(host: "h", port: 3389, sha256: "AB", subjectCN: "s", issuerCN: "i", changed: false),
      .connected,
      .frame(width: 2, height: 2, bytesPerRow: 8, data: Data(repeating: 7, count: 16)),
      .ended(code: 5, message: "m", connected: true),
    ]
    for message in messages {
      let wire = try message.encoded()
      let length = wire.prefix(4).reduce(0) { ($0 << 8) | Int($1) }
      XCTAssertEqual(length, wire.count - 4)
      XCTAssertEqual(try RdpHelperMessage.decode(body: wire.dropFirst(4)), message)
    }
    XCTAssertThrowsError(try RdpHelperMessage.decode(body: Data([9])))
    XCTAssertThrowsError(try RdpHelperMessage.decode(body: Data([1, 0, 0, 0, 1])))
  }

  func testChannelOverSocketPairAndEOF() throws {
    var fds: [Int32] = [0, 0]
    XCTAssertEqual(socketpair(AF_UNIX, SOCK_STREAM, 0, &fds), 0)
    let a = RdpHelperChannel(fd: fds[0]), b = RdpHelperChannel(fd: fds[1])
    let frame = RdpHelperMessage.frame(width: 64, height: 64, bytesPerRow: 256, data: Data(repeating: 1, count: 256 * 64))
    let writer = Thread { a.send(frame); a.send(.abort); a.close() }
    writer.start()
    XCTAssertEqual(try b.receive(), frame)
    XCTAssertEqual(try b.receive(), .abort)
    XCTAssertNil(try b.receive())  // peer closed -> EOF
  }

  /// Fake helper: announces `connected`, then idles. Killing it must surface `.helperCrashed`.
  func testKillingHelperYieldsHelperCrashed() async throws {
    let dir = FileManager.default.temporaryDirectory.appendingPathComponent("rdp-helper-\(UUID())")
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: dir) }
    try RdpHelperMessage.connected.encoded().write(to: dir.appendingPathComponent("msg"))
    let script = dir.appendingPathComponent("fake-helper")
    try "#!/bin/sh\n/bin/cat '\(dir.path)/msg'\nexec /bin/sleep 60\n".write(to: script, atomically: true, encoding: .utf8)
    try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: script.path)

    let session = NativeRdpSession(
      configuration: RdpSessionConfiguration(host: "windows.example", username: "u", credentialRefID: nil),
      certificateVerifier: UnusedCertificateVerifier(), credentialResolver: UnusedCredentialResolver(),
      helperURL: script)
    try await session.connect()
    XCTAssertEqual(session.state, NativeRdpSessionState.connected)
    let pid = try XCTUnwrap(session.helperProcessIdentifier)
    kill(pid, SIGKILL)
    for _ in 0..<100 where session.state == .connected { try await Task.sleep(nanoseconds: 50_000_000) }
    XCTAssertEqual(session.state, NativeRdpSessionState.disconnected(reason: .helperCrashed))
  }

  func testHelperDyingBeforeConnectFailsConnect() async throws {
    let session = NativeRdpSession(
      configuration: RdpSessionConfiguration(host: "windows.example", username: "u", credentialRefID: nil),
      certificateVerifier: UnusedCertificateVerifier(), credentialResolver: UnusedCredentialResolver(),
      helperURL: URL(fileURLWithPath: "/usr/bin/true"))
    do {
      try await session.connect()
      XCTFail("must fail")
    } catch {
      guard case .helperProcessFailed = error as? RdpSessionError else { return XCTFail("\(error)") }
    }
  }

  /// Real helper binary + FreeRDP against a closed loopback port: error comes back over the socket.
  func testRealHelperReportsConnectFailure() async throws {
    XCTAssertNotNil(RdpHelperProcess.defaultHelperURL(), "RdpSessionHelper must be built next to the tests")
    let session = NativeRdpSession(
      configuration: RdpSessionConfiguration(host: "127.0.0.1", port: 1, username: "u", credentialRefID: nil),
      certificateVerifier: UnusedCertificateVerifier(), credentialResolver: UnusedCredentialResolver())
    do {
      try await session.connect()
      XCTFail("must fail")
    } catch {
      if case .helperProcessFailed = error as? RdpSessionError { XCTFail("helper did not report: \(error)") }
    }
  }
}
