import AppCore
import SwiftUI

/// Security → Credentials destination: explicit Keychain-backed credential
/// management (US-005 / FR-004 / FR-025 / TC-003). This view only edits
/// labels, kinds, and opaque Keychain references. Secret values never leave
/// SecureField input before being written directly to the Keychain, and they
/// are never placed in SQLite, logs, or process arguments.
struct CredentialVaultView: View {
  @State private var credentialRefs: [CredentialRefRecord] = []
  @State private var repository: SQLiteHostRepository?
  @State private var storageError: String?
  @State private var isShowingCreateSheet = false
  @State private var renameTarget: CredentialRefRecord?
  @State private var deleteTarget: CredentialRefRecord?
  @State private var deleteUsageCount: Int = 0
  @State private var deleteBlockedReason: String?
  @State private var selectedCredentialID: CredentialRefRecord.ID?

  var body: some View {
    VStack(alignment: .leading, spacing: 0) {
      if let storageError {
        inlineError(storageError)
      }
      if credentialRefs.isEmpty {
        emptyView
      } else {
        credentialTable
      }
    }
    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
    .navigationTitle("Credentials")
    .navigationSubtitle(credentialSubtitle)
    .toolbar {
      ToolbarItem(placement: .primaryAction) {
        Button("Add Credential…", systemImage: "plus") {
          isShowingCreateSheet = true
        }
        .help("Save a new credential reference in the macOS Keychain")
        .accessibilityLabel("Add credential")
      }
    }
    .task { await loadCredentialRefs() }
    .sheet(isPresented: $isShowingCreateSheet) {
      CredentialFormSheet { label, kind, secret in
        try persistCredential(label: label, kind: kind, secret: secret)
      }
    }
    .sheet(item: $renameTarget) { record in
      CredentialRenameSheet(record: record) { newLabel in
        try renameCredential(record, to: newLabel)
      }
    }
    .alert("Remove credential?", isPresented: deleteConfirmationPresented) {
      Button("Remove from Keychain", role: .destructive) {
        deleteSelectedCredential()
      }
      Button("Cancel", role: .cancel) { deleteTarget = nil }
    } message: {
      Text(deleteConfirmationMessage)
    }
    .alert("Credential unavailable", isPresented: blockedAlertPresented) {
      Button("OK", role: .cancel) { deleteBlockedReason = nil }
    } message: {
      Text(deleteBlockedReason ?? "The credential is still referenced by a saved connection profile.")
    }
  }

  // MARK: - Content

  private var credentialSubtitle: String {
    credentialRefs.isEmpty ? "" : "\(credentialRefs.count) Keychain reference(s) on this Mac"
  }

  private var emptyView: some View {
    VStack(spacing: 12) {
      Image(systemName: "key.horizontal")
        .font(.system(size: 44))
        .foregroundStyle(.secondary)
        .accessibilityHidden(true)
      Text("No Keychain credentials yet")
        .font(.title3.weight(.semibold))
        .accessibilityAddTraits(.isHeader)
      Text("Credentials save passwords and key passphrases in the macOS Keychain. Connection metadata stores only an opaque reference — never the secret value.")
        .foregroundStyle(.secondary)
        .multilineTextAlignment(.center)
        .frame(maxWidth: 460)
    }
    .frame(maxWidth: .infinity, maxHeight: .infinity)
    .frame(minHeight: 260)
  }

  private var credentialTable: some View {
    Table(credentialRefs, selection: $selectedCredentialID) {
      TableColumn("Label") { record in
        VStack(alignment: .leading, spacing: 2) {
          Text(record.label)
          Text(record.keychainReferenceDescription)
            .font(.caption)
            .foregroundStyle(.secondary)
            .accessibilityLabel("Keychain reference \(record.keychainReferenceDescription)")
        }
      }
      TableColumn("Kind") { record in
        Text(record.kind.title)
      }
      TableColumn("Protection") { record in
        Label("macOS Keychain", systemImage: "lock.shield")
          .accessibilityLabel("Stored in the macOS Keychain")
      }
      TableColumn("Actions") { record in
        HStack(spacing: 8) {
          Button("Rename") {
            renameTarget = record
          }
          .buttonStyle(.link)
          .accessibilityLabel("Rename credential \(record.label)")
          Button("Delete", role: .destructive) {
            requestDeletion(record)
          }
          .buttonStyle(.link)
          .accessibilityLabel("Delete credential \(record.label)")
        }
      }
    }
    .contextMenu(forSelectionType: CredentialRefRecord.ID.self) { ids in
      if let record = credentialRefs.first(where: { ids.contains($0.id) }) {
        Button("Rename…") { renameTarget = record }
        Divider()
        Button("Delete…", role: .destructive) { requestDeletion(record) }
      }
    }
    .onDeleteCommand {
      if let record = credentialRefs.first(where: { $0.id == selectedCredentialID }) {
        requestDeletion(record)
      }
    }
    .padding(.bottom, 8)
  }

  private func inlineError(_ message: String) -> some View {
    HStack(spacing: 8) {
      Image(systemName: "exclamationmark.triangle.fill")
        .foregroundStyle(.yellow)
      Text(message)
        .font(.callout)
      Spacer()
    }
    .padding(10)
    .background(Color.yellow.opacity(0.15))
    .cornerRadius(6)
    .padding(12)
  }

  // MARK: - Data

  private func loadCredentialRefs() async {
    do {
      let repository = try openRepository()
      credentialRefs = try repository.listCredentialRefs()
      storageError = nil
    } catch {
      repository = nil
      storageError = "Credential metadata unavailable: \(error.localizedDescription)"
    }
  }

  @discardableResult
  private func openRepository() throws -> SQLiteHostRepository {
    if let repository {
      return repository
    }
    let opened = try SQLiteHostRepository.openApplicationRepository()
    repository = opened
    return opened
  }

  private func persistCredential(label: String, kind: CredentialKind, secret: ProtectedSecret) throws {
    let store = KeychainCredentialStore()
    let reference = try store.create(secret: secret)
    do {
      let repository = try openRepository()
      _ = try repository.createCredentialRef(
        label: label, kind: kind, keychainItemID: reference.encoded)
      try loadCredentialRefsSync()
    } catch {
      // Roll the orphaned Keychain item back so metadata and secrets stay in sync.
      try? store.delete(reference)
      throw error
    }
  }

  private func renameCredential(_ record: CredentialRefRecord, to label: String) throws {
    let repository = try openRepository()
    _ = try repository.updateCredentialRef(id: record.id, expectedLabel: record.label, label: label)
    try loadCredentialRefsSync()
  }

  private func loadCredentialRefsSync() throws {
    let repository = try openRepository()
    credentialRefs = try repository.listCredentialRefs()
    storageError = nil
  }

  // MARK: - Deletion (FR-025 / TC-023)

  private func requestDeletion(_ record: CredentialRefRecord) {
    deleteTarget = record
    deleteUsageCount = 0
    deleteBlockedReason = nil
    do {
      let repository = try openRepository()
      deleteUsageCount = try repository.credentialRefUsageCount(id: record.id)
    } catch {
      storageError = "Could not read credential usage: \(error.localizedDescription)"
    }
  }

  private var deleteConfirmationMessage: String {
    guard let record = deleteTarget else { return "" }
    if deleteUsageCount > 0 {
      return "\(record.label) is still referenced by \(deleteUsageCount) saved connection profile(s). Unlink it before deleting so they keep working."
    }
    return "This removes the secret for \(record.label) from the macOS Keychain and its reference from the local metadata. Saved hosts keep working without it."
  }

  private var deleteConfirmationPresented: Binding<Bool> {
    Binding(
      get: { deleteTarget != nil && deleteBlockedReason == nil },
      set: { if !$0 { deleteTarget = nil } }
    )
  }

  private var blockedAlertPresented: Binding<Bool> {
    Binding(
      get: { deleteBlockedReason != nil },
      set: { if !$0 { deleteBlockedReason = nil } }
    )
  }

  private func deleteSelectedCredential() {
    guard let record = deleteTarget else { return }
    deleteTarget = nil
    do {
      let repository = try openRepository()
      let usageCount = try repository.credentialRefUsageCount(id: record.id)
      guard usageCount == 0 else {
        deleteBlockedReason = "\(record.label) is still referenced by \(usageCount) saved connection profile(s). Unlink it before deleting."
        return
      }
      // Keychain first: a denied/locked delete must leave metadata intact so the user can retry.
      if let reference = KeychainCredentialReference.decode(record.keychainItemID) {
        do { try KeychainCredentialStore().delete(reference) } catch CredentialStoreError.notFound {}
      }
      try repository.deleteCredentialRef(id: record.id)
      try loadCredentialRefsSync()
    } catch let error as SQLiteRepositoryError where error == .credentialRefInUse {
      deleteBlockedReason = "\(record.label) is still referenced by a saved connection profile. Unlink it before deleting."
    } catch {
      storageError = "Credential removal failed: \(error.localizedDescription)"
    }
  }
}

extension CredentialRefRecord {
  /// Human-safe, secret-free description of the opaque Keychain reference.
  var keychainReferenceDescription: String {
    let accountSuffix = keychainItemID.suffix(8)
    return "keychain item …\(accountSuffix)"
  }
}

/// Creates a new Keychain-backed credential through explicit user input.
struct CredentialFormSheet: View {
  @Environment(\.dismiss) private var dismiss
  var onCommit: (String, CredentialKind, ProtectedSecret) throws -> Void

  @State private var label = ""
  @State private var kind: CredentialKind = .password
  @State private var secret = ""
  @State private var confirmSecret = ""
  @State private var error: CredentialRefValidationError?
  @State private var operationError: String?

  var body: some View {
    VStack(alignment: .leading, spacing: 12) {
      Text("Add Keychain Credential")
        .font(.headline)
        .accessibilityAddTraits(.isHeader)
      TextField("Label (e.g. staging admin)", text: $label)
        .accessibilityLabel("Credential label")
      Picker("Kind", selection: $kind) {
        ForEach(CredentialKind.allCases, id: \.self) { value in
          Text(value.title).tag(value)
        }
      }
      .pickerStyle(.radioGroup)
      .accessibilityLabel("Credential kind")

      SecureField("Secret", text: $secret)
        .accessibilityLabel("Credential secret")
        .privacySensitive()
      SecureField("Repeat secret", text: $confirmSecret)
        .accessibilityLabel("Repeat credential secret")
        .privacySensitive()
        .disabled(kind == .password)

      Text("The secret is written only to the macOS Keychain. The local metadata database stores a reference with no secret bytes (FR-004, TC-003).")
        .font(.caption2)
        .foregroundStyle(.secondary)

      if let error {
        Text(error.errorDescription ?? "The credential label is invalid.")
          .font(.caption)
          .foregroundStyle(.red)
      }
      if let operationError {
        Text(operationError)
          .font(.caption)
          .foregroundStyle(.red)
      }

      HStack {
        Spacer()
        Button("Cancel", role: .cancel) { dismiss() }
        Button("Save to Keychain") { commit() }
          .buttonStyle(.borderedProminent)
          .disabled(!isFormPlausible)
      }
    }
    .padding(20)
    .frame(width: 460)
  }

  private var isFormPlausible: Bool {
    !label.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
      && !secret.isEmpty
      && (kind == .password || confirmSecret == secret)
  }

  private func commit() {
    error = nil
    operationError = nil
    do {
      _ = try CredentialRefDraft(label: label).validated()
    } catch {
      if let validationError = error as? CredentialRefValidationError {
        self.error = validationError
      } else {
        operationError = error.localizedDescription
      }
      return
    }
    guard secret == confirmSecret || kind == .password else {
      operationError = "The repeated secret does not match."
      return
    }
    let protectedSecret = ProtectedSecret(bytes: Array(secret.utf8))
    do {
      try onCommit(
        label.trimmingCharacters(in: .whitespacesAndNewlines), kind, protectedSecret)
      dismiss()
    } catch {
      operationError = error.localizedDescription
      // Best effort: nothing else retains the secret buffer.
      unknownSecretDeinitFallback()
    }
  }

  private func unknownSecretDeinitFallback() {
    secret = ""
    confirmSecret = ""
  }
}

/// Minimal draft validation mirroring the repository contract without owning
/// any secret value.
struct CredentialRefDraft {
  let label: String

  func validated() throws -> String {
    let trimmed = label.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !trimmed.isEmpty else { throw CredentialRefValidationError.emptyLabel }
    guard trimmed.utf8.count <= 120 else { throw CredentialRefValidationError.labelTooLong }
    guard trimmed.unicodeScalars.allSatisfy({ !CharacterSet.controlCharacters.contains($0) }) else {
      throw CredentialRefValidationError.invalidLabel
    }
    return trimmed
  }
}

/// Renames only the metadata label; the Keychain item itself is untouched.
struct CredentialRenameSheet: View {
  @Environment(\.dismiss) private var dismiss
  let record: CredentialRefRecord
  var onCommit: (String) throws -> Void

  @State private var label: String
  @State private var error: String?

  init(record: CredentialRefRecord, onCommit: @escaping (String) throws -> Void) {
    self.record = record
    self.onCommit = onCommit
    _label = State(initialValue: record.label)
  }

  var body: some View {
    VStack(alignment: .leading, spacing: 12) {
      Text("Rename Credential")
        .font(.headline)
        .accessibilityAddTraits(.isHeader)
      TextField("Label", text: $label)
        .accessibilityLabel("Credential label")
      if let error {
        Text(error)
          .font(.caption)
          .foregroundStyle(.red)
      }
      HStack {
        Spacer()
        Button("Cancel", role: .cancel) { dismiss() }
        Button("Rename") {
          do {
            try onCommit(label.trimmingCharacters(in: .whitespacesAndNewlines))
            dismiss()
          } catch {
            self.error = error.localizedDescription
          }
        }
        .buttonStyle(.borderedProminent)
      }
    }
    .padding(20)
    .frame(width: 420)
  }
}
