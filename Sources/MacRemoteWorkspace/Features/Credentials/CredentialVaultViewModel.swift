import AppCore
import Foundation
import Observation

protocol CredentialVaultRepository: CredentialRefRepository, Sendable {}
extension SQLiteHostRepository: CredentialVaultRepository {}

private struct CredentialRollbackError: LocalizedError {
  var errorDescription: String? { "Credential metadata could not be saved and the Keychain item could not be removed." }
}

@MainActor
@Observable
final class CredentialVaultViewModel {
  private(set) var credentialRefs: [CredentialRefRecord] = []
  var storageError: String?
  var deleteTarget: CredentialRefRecord?
  var deleteUsageCount = 0
  var deleteBlockedReason: String?

  private let openRepository: @Sendable () throws -> any CredentialVaultRepository
  private let secretStore: any CredentialSecretStore
  @ObservationIgnored private var loadTask: Task<[CredentialRefRecord], Error>?
  @ObservationIgnored private var operationTasks: [UUID: @Sendable () -> Void] = [:]

  init(
    openRepository: @escaping @Sendable () throws -> any CredentialVaultRepository = { try SQLiteHostRepository.openApplicationRepository() },
    secretStore: any CredentialSecretStore = KeychainCredentialStore()
  ) {
    self.openRepository = openRepository
    self.secretStore = secretStore
  }

  deinit {
    loadTask?.cancel()
    for cancel in operationTasks.values { cancel() }
  }

  func load() async {
    loadTask?.cancel()
    let task = Task.detached { [openRepository] in try openRepository().listCredentialRefs() }
    loadTask = task
    do {
      let records = try await task.value
      guard !task.isCancelled else { return }
      credentialRefs = records
      storageError = nil
    } catch {
      guard !task.isCancelled else { return }
      storageError = AppLocalization.format("Credential metadata unavailable: %1$@", error.localizedDescription)
    }
  }

  private func perform<T: Sendable>(_ body: @escaping @Sendable () throws -> T) async throws -> T {
    let task = Task.detached(priority: .userInitiated, operation: body)
    let id = UUID()
    operationTasks[id] = { task.cancel() }
    defer { operationTasks[id] = nil }
    return try await withTaskCancellationHandler {
      try await task.value
    } onCancel: {
      task.cancel()
    }
  }

  func create(label: String, kind: CredentialKind, secret: ProtectedSecret) async throws {
    let validated = try CredentialRefDraft(label: label).validated()
    loadTask?.cancel()
    let records = try await perform { [openRepository, secretStore] in
      let reference = try secretStore.create(secret: secret)
      do {
        let repository = try openRepository()
        _ = try repository.createCredentialRef(label: validated, kind: kind, keychainItemID: reference.encoded)
      } catch {
        let saveError = error
        do { try secretStore.delete(reference) } catch { throw CredentialRollbackError() }
        throw saveError
      }
      return try openRepository().listCredentialRefs()
    }
    credentialRefs = records
    storageError = nil
  }

  func rename(_ record: CredentialRefRecord, to label: String) async throws {
    let validated = try CredentialRefDraft(label: label).validated()
    loadTask?.cancel()
    let records = try await perform { [openRepository] in
      let repository = try openRepository()
      _ = try repository.updateCredentialRef(id: record.id, expectedLabel: record.label, label: validated)
      return try repository.listCredentialRefs()
    }
    credentialRefs = records
    storageError = nil
  }

  func requestDeletion(_ record: CredentialRefRecord) async {
    deleteBlockedReason = nil
    do {
      let count = try await perform { [openRepository] in
        try openRepository().credentialRefUsageCount(id: record.id)
      }
      deleteUsageCount = count
      deleteTarget = record
    } catch {
      storageError = AppLocalization.format("Could not read credential usage: %1$@", error.localizedDescription)
    }
  }

  func deleteSelectedCredential() async {
    guard let record = deleteTarget else { return }
    deleteTarget = nil
    loadTask?.cancel()
    do {
      let records = try await perform { [openRepository, secretStore] in
        let repository = try openRepository()
        let count = try repository.credentialRefUsageCount(id: record.id)
        guard count == 0 else { throw SQLiteRepositoryError.credentialRefInUse }
        if let reference = KeychainCredentialReference.decode(record.keychainItemID) {
          do { try secretStore.delete(reference) } catch CredentialStoreError.notFound {}
        }
        try repository.deleteCredentialRef(id: record.id)
        return try repository.listCredentialRefs()
      }
      credentialRefs = records
      storageError = nil
    } catch let error as SQLiteRepositoryError where error == .credentialRefInUse {
      deleteBlockedReason = AppLocalization.format(
        "%1$@ is still referenced by a saved connection profile. Unlink it before deleting.", record.label)
    } catch {
      storageError = AppLocalization.format("Credential removal failed: %1$@", error.localizedDescription)
    }
  }
}
