import AppCore
import XCTest
@testable import MacRemoteWorkspace

private final class VaultRepositoryMock: CredentialVaultRepository, @unchecked Sendable {
  var records: [CredentialRefRecord] = []
  var usage = 0
  var fails = false
  func listCredentialRefs() throws -> [CredentialRefRecord] {
    if fails { throw Failure.expected }
    return records
  }
  func createCredentialRef(label: String, kind: CredentialKind, keychainItemID: String) throws -> CredentialRefRecord {
    if fails { throw Failure.expected }
    let record = CredentialRefRecord(id: "1", label: label, kind: kind, keychainItemID: keychainItemID)
    records.append(record)
    return record
  }
  func updateCredentialRef(id: String, expectedLabel: String, label: String) throws -> CredentialRefRecord {
    let old = records[0]
    let record = CredentialRefRecord(id: id, label: label, kind: old.kind, keychainItemID: old.keychainItemID)
    records = [record]
    return record
  }
  func deleteCredentialRef(id: String) throws { records.removeAll { $0.id == id } }
  func credentialRefUsageCount(id: String) throws -> Int {
    if fails { throw Failure.expected }
    return usage
  }
  enum Failure: Error { case expected }
}

private final class VaultSecretStoreMock: CredentialSecretStore, @unchecked Sendable {
  var exists = false
  let reference = KeychainCredentialReference(service: "test", account: "item")
  func create(secret: ProtectedSecret) throws -> KeychainCredentialReference { exists = true; return reference }
  func create(reference: KeychainCredentialReference, secret: ProtectedSecret) throws { exists = true }
  func read(_ reference: KeychainCredentialReference) throws -> ProtectedSecret { throw CredentialStoreError.notFound }
  func update(_ reference: KeychainCredentialReference, secret: ProtectedSecret) throws {}
  func delete(_ reference: KeychainCredentialReference) throws { exists = false }
  func contains(_ reference: KeychainCredentialReference) -> Bool { exists }
}

@MainActor
final class CredentialVaultViewModelTests: XCTestCase {
  func testLoadCreateRenameAndDelete() async throws {
    let repository = VaultRepositoryMock()
    let secrets = VaultSecretStoreMock()
    let model = CredentialVaultViewModel(openRepository: { repository }, secretStore: secrets)
    await model.load()
    XCTAssertTrue(model.credentialRefs.isEmpty)
    try await model.create(label: "Login", kind: .password, secret: ProtectedSecret(bytes: [1]))
    XCTAssertTrue(secrets.exists)
    XCTAssertEqual(model.credentialRefs.first?.label, "Login")
    try await model.rename(try XCTUnwrap(model.credentialRefs.first), to: "New")
    let record = try XCTUnwrap(model.credentialRefs.first)
    XCTAssertEqual(record.label, "New")
    repository.usage = 1
    await model.requestDeletion(record)
    XCTAssertEqual(model.deleteUsageCount, 1)
    await model.deleteSelectedCredential()
    XCTAssertNotNil(model.deleteBlockedReason)
    XCTAssertTrue(secrets.exists)
    repository.usage = 0
    await model.requestDeletion(record)
    await model.deleteSelectedCredential()
    XCTAssertFalse(secrets.exists)
    XCTAssertTrue(model.credentialRefs.isEmpty)
  }

  func testErrorsAndCreateRollback() async {
    let repository = VaultRepositoryMock()
    let secrets = VaultSecretStoreMock()
    let model = CredentialVaultViewModel(openRepository: { repository }, secretStore: secrets)
    repository.fails = true
    await model.load()
    XCTAssertNotNil(model.storageError)
    do {
      try await model.create(label: "Login", kind: .password, secret: ProtectedSecret(bytes: [1]))
      XCTFail("Expected failure")
    } catch {
      XCTAssertFalse(secrets.exists)
    }
    let record = CredentialRefRecord(id: "1", label: "Login", kind: .password, keychainItemID: secrets.reference.encoded)
    await model.requestDeletion(record)
    XCTAssertNil(model.deleteTarget)
    XCTAssertNotNil(model.storageError)
  }
}
