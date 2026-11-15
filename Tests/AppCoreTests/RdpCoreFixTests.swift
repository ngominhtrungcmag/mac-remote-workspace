import AppKit
import Darwin
import Foundation
import XCTest
@testable import AppCore

final class RdpCoreFixTests: XCTestCase {
  func testCancelledTextResponseDrainsBeforeNewRequest() throws {
    let h = ClipboardBridgeHarness()
    h.ready(active: true)
    h.remoteList(files: false)
    h.bridge.cancelFileTransfer()
    h.bridge.pollLocalChange()
    h.remoteList(files: false)
    XCTAssertEqual(h.requestedFormats, [13])
    h.remoteData(try XCTUnwrap(RdpClipboardText.encode("stale")))
    XCTAssertNil(h.pb.string(forType: .string))
    XCTAssertEqual(h.requestedFormats, [13, 13])
    h.remoteData(try XCTUnwrap(RdpClipboardText.encode("current")))
    XCTAssertEqual(h.pb.string(forType: .string), "current")
  }

  func testCancelledManifestDrainsBeforeNewRequest() throws {
    let h = ClipboardBridgeHarness()
    h.ready(active: true)
    h.remoteList(files: true)
    h.bridge.cancelFileTransfer()
    h.bridge.pollLocalChange()
    h.remoteList(files: true)
    XCTAssertEqual(h.requestedFormats, [0xD001])
    h.remoteData(try RdpClipboardFiles.encode([.init(name: "stale", size: 1, isDirectory: false)]))
    XCTAssertTrue(h.requestedFiles.isEmpty)
    XCTAssertEqual(h.requestedFormats, [0xD001, 0xD001])
    h.remoteData(try RdpClipboardFiles.encode([.init(name: "current", size: 1, isDirectory: false)]))
    XCTAssertEqual(h.requestedFiles.count, 1)
  }

  func testNonReadingHelperDoesNotBlockSendOrAbort() async throws {
    let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: false)
    defer { try? FileManager.default.removeItem(at: dir) }
    let script = dir.appendingPathComponent("helper")
    try "#!/bin/sh\ntrap '' TERM\n/bin/sleep 60 &\necho $! > '\(dir.path)/child'\nexec /bin/sleep 60\n".write(to: script, atomically: true, encoding: .utf8)
    try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: script.path)
    let helper = RdpHelperProcess(helperURL: script, host: "fixture", port: 3389,
      resolution: .init(width: 800, height: 600), callbacks: .init(
        onCertificate: { _, _ in }, onConnected: {}, onFrame: { _ in }, onEnded: { _, _, _ in }, onCrash: { _ in }))
    try helper.start()
    let pid = try XCTUnwrap(helper.processIdentifier)
    defer {
      if kill(pid, 0) == 0 { kill(pid, SIGKILL) }
      if let text = try? String(contentsOf: dir.appendingPathComponent("child"), encoding: .utf8),
        let child = Int32(text.trimmingCharacters(in: .whitespacesAndNewlines)) { kill(child, SIGKILL) }
    }
    let sent = expectation(description: "backpressure never blocks caller")
    DispatchQueue.global().async {
      for _ in 0..<100_000 { helper.sendPointer(x: 1, y: 1, buttonFlags: 0x800) }
      for _ in 0..<1024 { helper.sendKey(.init(scancode: 0x1E, isExtended: false, isKeyUp: false)) }
      helper.abort()
      sent.fulfill()
    }
    await fulfillment(of: [sent], timeout: 2)
    let finished = helper.waitUntilFinished(timeout: 8)
    XCTAssertTrue(finished)
    if !finished { kill(pid, SIGKILL); _ = helper.waitUntilFinished(timeout: 2) }
    XCTAssertEqual(kill(pid, 0), -1)
    XCTAssertFalse(FileManager.default.fileExists(atPath: helper.clipboardDirectory.path))
  }
}

private actor SuspendedApprovalVerifier: RdpHostCertificateVerifier {
  let entered: XCTestExpectation
  let certificate: RdpCertificateRecord
  var continuation: CheckedContinuation<Void, Never>?
  init(entered: XCTestExpectation, certificate: RdpCertificateRecord) {
    self.entered = entered
    self.certificate = certificate
  }
  func evaluateTrust(host: String, port: Int, presented: RdpCertificateRecord) async throws -> RdpHostTrustStatus {
    .unknown(challenge: .init(host: host, port: port, presentedCertificate: certificate))
  }
  func approveChallenge(_ challenge: RdpCertificateTrustChallenge) async throws {
    await withCheckedContinuation { continuation in
      self.continuation = continuation
      entered.fulfill()
    }
  }
  func revokeTrust(host: String, port: Int) async throws {}
  func listTrustedCertificates() async throws -> [RdpCertificateRecord] { [] }
  func release() { continuation?.resume(); continuation = nil }
}

extension RdpCoreFixTests {
  func testApprovalResumingAfterCloseCompletesWithoutAuthenticating() async throws {
    try await approvalResumingAfterTermination(close: true)
  }

  func testApprovalResumingAfterCrashCompletesWithoutAuthenticating() async throws {
    try await approvalResumingAfterTermination(close: false)
  }

  private func approvalResumingAfterTermination(close: Bool) async throws {
    let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: false)
    defer { try? FileManager.default.removeItem(at: dir) }
    let certificate = RdpCertificateRecord(host: "fixture", port: 3389,
      sha256Fingerprint: String(repeating: "AB", count: 32), subjectCN: "s", issuerCN: "i")
    try RdpHelperMessage.certificate(host: "fixture", port: 3389, sha256: certificate.sha256Fingerprint,
      subjectCN: "s", issuerCN: "i", changed: false).encoded().write(to: dir.appendingPathComponent("cert"))
    let script = dir.appendingPathComponent("helper")
    try "#!/bin/sh\n/bin/cat '\(dir.path)/cert'\nexec /bin/sleep 60\n".write(to: script, atomically: true, encoding: .utf8)
    try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: script.path)
    let entered = expectation(description: "approval suspended")
    let verifier = SuspendedApprovalVerifier(entered: entered, certificate: certificate)
    let session = NativeRdpSession(configuration: .init(host: "fixture", username: "u", credentialRefID: nil),
      certificateVerifier: verifier, credentialResolver: UnusedCredentialResolver(), helperURL: script)
    try await session.connect()
    let completed = expectation(description: "confirmation observes close")
    let confirmation = Task {
      do { try await session.confirmTrustAndAuthenticate(); XCTFail("closed session must reject approval") }
      catch { }
      completed.fulfill()
    }
    await fulfillment(of: [entered], timeout: 2)
    kill(try XCTUnwrap(session.helperProcessIdentifier), SIGKILL)
    if close {
      await session.disconnect()
    } else {
      for _ in 0..<100 {
        if case .failed = session.state { break }
        try await Task.sleep(for: .milliseconds(20))
      }
      guard case .failed = session.state else {
        await session.disconnect()
        await verifier.release()
        return XCTFail("helper crash must be observed before approval resumes")
      }
    }
    await verifier.release()
    await fulfillment(of: [completed], timeout: 2)
    confirmation.cancel()
  }
}
