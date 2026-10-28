import Foundation
import Security
import XCTest

@testable import NativeStorage

final class KeychainSecretStoreTests: XCTestCase {
  func testGeneratedCanaryRoundTripsAndDeletesUsingOnlyItsUniqueItem() throws {
    let store = KeychainSecretStore()
    let reference = KeychainReference(
      service: "org.macremoteworkspace.spike.\(UUID().uuidString)",
      account: "mrw.cred.\(UUID().uuidString)"
    )
    let canary = Data((0..<32).map { _ in UInt8.random(in: .min ... .max) })
    defer { try? store.delete(at: reference) }

    try store.add(canary, at: reference)
    XCTAssertTrue(try store.read(at: reference).elementsEqual(canary))
    try store.delete(at: reference)
    XCTAssertThrowsError(try store.read(at: reference)) { error in
      XCTAssertEqual(error as? KeychainFailure, .itemNotFound)
    }
  }

  func testCanaryAndKeychainSecretStayOutOfSQLiteWhenOnlyReferenceIsPersisted() throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(
      "mrw-keychain-proof-\(UUID().uuidString)")
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: directory) }
    let databaseURL = directory.appendingPathComponent("metadata.sqlite")
    let reference = KeychainReference(
      service: "org.macremoteworkspace.spike.\(UUID().uuidString)",
      account: "mrw.cred.\(UUID().uuidString)"
    )
    let canary = Data((0..<32).map { _ in UInt8.random(in: .min ... .max) })
    let store = KeychainSecretStore()
    defer { try? store.delete(at: reference) }
    try store.add(canary, at: reference)

    let repository = try SQLiteRepository(
      databaseURL: databaseURL, migrationDirectory: legacyMigrationDirectory)
    try repository.saveWorkspace(id: "workspace", name: "Fixture")
    try repository.saveCredentialReference(
      CredentialReferenceMetadata(
        id: "credential-ref",
        label: "Fixture",
        kind: "password",
        keychainItemID: reference.account
      ))
    try repository.close()

    let files = try FileManager.default.contentsOfDirectory(
      at: directory, includingPropertiesForKeys: nil)
    for file in files {
      XCTAssertNil(
        try Data(contentsOf: file).range(of: canary),
        "Keychain canary leaked to local metadata files")
    }
  }

  func testAccessDenialAndLockedKeychainStatusesRemainDistinguishable() {
    XCTAssertEqual(
      KeychainSecretStore.failure(for: errSecUserCanceled), .accessDenied(errSecUserCanceled))
    XCTAssertEqual(
      KeychainSecretStore.failure(for: errSecAuthFailed), .accessDenied(errSecAuthFailed))
    XCTAssertEqual(
      KeychainSecretStore.failure(for: errSecInteractionNotAllowed),
      .unavailable(errSecInteractionNotAllowed))
    XCTAssertEqual(
      KeychainSecretStore.failure(for: errSecNotAvailable), .unavailable(errSecNotAvailable))
  }

  private var legacyMigrationDirectory: URL {
    var root = URL(fileURLWithPath: #filePath)
    for _ in 0..<5 { root.deleteLastPathComponent() }
    return root.appendingPathComponent("apps/desktop/src-tauri/migrations")
  }
}
