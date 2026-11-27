import AppCore
import Foundation
import XCTest
@testable import MacRemoteWorkspace

final class KnownHostsViewModelTests: XCTestCase {
  @MainActor
  func testLoadFilterAndRemove() async throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
    defer { try? FileManager.default.removeItem(at: directory) }
    let file = directory.appendingPathComponent("known_hosts")
    let key = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAILM+rvN+ot98qgEN796jTiQfZfG1KaT0PtFDJ/XFSqti"
    try "alpha.example \(key) first\nbeta.example \(key) second\n".write(to: file, atomically: true, encoding: .utf8)
    try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: file.path)
    let model = KnownHostsViewModel(trustService: NativeSSHHostTrustService(knownHostsFileURL: file))
    for _ in 0..<20 { model.loadEntries() }
    await awaitState(timeout: 5) { !model.isLoading && model.entries.count == 2 }
    XCTAssertEqual(model.entries.count, 2)
    XCTAssertTrue(model.rdpCertificates.isEmpty)
    model.searchQuery = " BETA "
    XCTAssertEqual(model.filteredEntries.map(\.hostPattern), ["beta.example"])
    model.searchQuery = "  "
    XCTAssertEqual(model.filteredEntries.count, 2)
    let entry = try XCTUnwrap(model.entries.first)
    model.selectedEntry = entry
    model.confirmRemoval(for: entry)
    model.removeEntry(entry)
    await awaitState(timeout: 5) { model.entries.count == 1 }
    XCTAssertEqual(model.entries.map(\.hostPattern), ["beta.example"])
    XCTAssertNil(model.selectedEntry)
    XCTAssertNil(model.entryPendingDeletion)
  }

  @MainActor
  func testMissingFileAndFileError() async throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: directory) }
    let file = directory.appendingPathComponent("known_hosts")
    let model = KnownHostsViewModel(trustService: NativeSSHHostTrustService(knownHostsFileURL: file))
    model.loadEntries()
    await awaitState(timeout: 5) { !model.isLoading }
    XCTAssertTrue(model.entries.isEmpty)
    XCTAssertNil(model.errorMessage)
    try FileManager.default.createDirectory(at: file, withIntermediateDirectories: false)
    model.loadEntries()
    await awaitState(timeout: 5) { model.errorMessage != nil }
    XCTAssertNotNil(model.errorMessage)
  }

  @MainActor
  func testRdpCertificatesSearchAndRevoke() async throws {
    let cert = RdpCertificateRecord(host: "windows.example", port: 3390, sha256Fingerprint: String(repeating: "AB", count: 32), subjectCN: "server-name", issuerCN: "issuer-name")
    let repository = InMemoryRdpHostTrustRepository(initialRecords: [cert])
    let service = NativeRdpCertificateTrustService(repository: repository)
    let file = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    let model = KnownHostsViewModel(trustService: NativeSSHHostTrustService(knownHostsFileURL: file), rdpTrustService: service)
    model.loadEntries()
    await awaitState(timeout: 5) { !model.isLoading }
    XCTAssertEqual(model.rdpCertificates, [cert])
    for query in ["WINDOWS", "3390", "windows.example:3390", "server-name", "issuer-name", "abab", "AB:AB"] {
      model.searchQuery = query
      XCTAssertEqual(model.filteredRdpCertificates, [cert], query)
    }
    model.searchQuery = "missing"
    XCTAssertTrue(model.filteredRdpCertificates.isEmpty)
    model.selectedRdpCertificate = cert
    model.confirmRevocation(for: cert)
    XCTAssertEqual(model.rdpCertificatePendingRevocation, cert)
    model.revokeRdpCertificate(cert)
    await awaitState(timeout: 5) { model.rdpCertificates.isEmpty && !model.isLoading }
    let remaining = try await service.listTrustedCertificates()
    XCTAssertTrue(remaining.isEmpty)
    XCTAssertNil(model.selectedRdpCertificate)
    XCTAssertNil(model.rdpCertificatePendingRevocation)
  }

  @MainActor
  func testRdpLoadErrorIsDisplayed() async {
    let file = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    let model = KnownHostsViewModel(trustService: NativeSSHHostTrustService(knownHostsFileURL: file), rdpTrustService: FailingRdpVerifier())
    model.loadEntries()
    await awaitState(timeout: 5) { !model.isLoading }
    XCTAssertNotNil(model.errorMessage)
  }

  @MainActor
  private func awaitState(timeout: TimeInterval, condition: () -> Bool) async {
    let deadline = Date().addingTimeInterval(timeout)
    while !condition() && Date() < deadline {
      try? await Task.sleep(for: .milliseconds(10))
    }
  }
}

private struct FailingRdpVerifier: RdpHostCertificateVerifier {
  func evaluateTrust(host: String, port: Int, presented: RdpCertificateRecord) async throws -> RdpHostTrustStatus { throw RdpCertificateTrustError.challengeExpired }
  func approveChallenge(_ challenge: RdpCertificateTrustChallenge) async throws { throw RdpCertificateTrustError.challengeExpired }
  func revokeTrust(host: String, port: Int) async throws { throw RdpCertificateTrustError.challengeExpired }
  func listTrustedCertificates() async throws -> [RdpCertificateRecord] { throw RdpCertificateTrustError.challengeExpired }
}
