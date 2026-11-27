import AppCore
import SwiftUI

/// Resolves Quick Connect presentation copy via `AppLocalization` so fallback English is used until S1-05 catalog sync.
func quickConnectText(_ key: String) -> String {
  AppLocalization.string(key)
}

/// Short-lived repository adapter that opens and closes `SQLiteHostRepository` on each operation.
/// Ensures Quick Connect RDP sessions never hold a leaked SQLite handle across session lifetime or reconnects,
/// while resolving fresh credential references and recording RDP host trust / audit events per session attempt.
final class QuickConnectRdpSessionResources: RdpHostTrustRepository, AuditRepository, @unchecked Sendable {
  private let openRepository: @Sendable () throws -> SQLiteHostRepository
  private let fallbackTrustRepository = InMemoryRdpHostTrustRepository()
  private let fallbackCredentialRefs: [CredentialRefRecord]

  init(
    fallbackCredentialRefs: [CredentialRefRecord] = [],
    openRepository: @escaping @Sendable () throws -> SQLiteHostRepository = {
      try SQLiteHostRepository.openApplicationRepository()
    }
  ) {
    self.fallbackCredentialRefs = fallbackCredentialRefs
    self.openRepository = openRepository
  }

  private func withRepository<T>(
    fallback: () throws -> T,
    _ body: (SQLiteHostRepository) throws -> T
  ) rethrows -> T {
    guard let repository = try? openRepository() else {
      return try fallback()
    }
    defer { try? repository.close() }
    return try body(repository)
  }

  func lookupCredentialRef(id: String) throws -> CredentialRefRecord? {
    try withRepository(fallback: { fallbackCredentialRefs.first { $0.id == id } }) { repository in
      try repository.listCredentialRefs().first { $0.id == id }
    }
  }

  func getRdpHostTrust(host: String, port: Int) throws -> RdpCertificateRecord? {
    try withRepository(fallback: { try fallbackTrustRepository.getRdpHostTrust(host: host, port: port) }) {
      try $0.getRdpHostTrust(host: host, port: port)
    }
  }

  func recordRdpHostTrust(record: RdpCertificateRecord) throws {
    try withRepository(fallback: { try fallbackTrustRepository.recordRdpHostTrust(record: record) }) {
      try $0.recordRdpHostTrust(record: record)
    }
  }

  func deleteRdpHostTrust(host: String, port: Int) throws {
    try withRepository(fallback: { try fallbackTrustRepository.deleteRdpHostTrust(host: host, port: port) }) {
      try $0.deleteRdpHostTrust(host: host, port: port)
    }
  }

  func listRdpHostTrust() throws -> [RdpCertificateRecord] {
    try withRepository(fallback: { try fallbackTrustRepository.listRdpHostTrust() }) {
      try $0.listRdpHostTrust()
    }
  }

  func recordAuditEvent(
    action: String,
    entityType: String,
    entityID: String?,
    outcome: AuditOutcome,
    errorCode: String?
  ) throws {
    try withRepository(fallback: {}) {
      try $0.recordAuditEvent(
        action: action,
        entityType: entityType,
        entityID: entityID,
        outcome: outcome,
        errorCode: errorCode
      )
    }
  }

  func listAuditEvents(limit: Int) throws -> [AuditEventRecord] {
    try withRepository(fallback: { [] }) {
      try $0.listAuditEvents(limit: limit)
    }
  }

  static func makeEmbeddedSessionFactory(
    target: QuickConnectTarget,
    username: String,
    credentialRefID: String,
    options: RdpConnectionOptions,
    fallbackCredentialRefs: [CredentialRefRecord] = [],
    keychainStore: CredentialSecretStore = KeychainCredentialStore(),
    openRepository: @escaping @Sendable () throws -> SQLiteHostRepository = {
      try SQLiteHostRepository.openApplicationRepository()
    }
  ) -> () -> NativeRdpSession {
    let resources = QuickConnectRdpSessionResources(
      fallbackCredentialRefs: fallbackCredentialRefs,
      openRepository: openRepository
    )
    return {
      let verifier = NativeRdpCertificateTrustService(repository: resources)
      let resolver = RdpCredentialResolver(
        keychainStore: keychainStore,
        credentialLookup: { id in try resources.lookupCredentialRef(id: id) }
      )
      return NativeRdpSession(
        configuration: RdpSessionConfiguration(
          host: target.host,
          port: target.port,
          username: username,
          credentialRefID: credentialRefID,
          sharedFolderPath: nil,
          options: options
        ),
        certificateVerifier: verifier,
        credentialResolver: resolver
      )
    }
  }
}

/// Ephemeral, process-local registry for Quick Connect SSH sessions.
/// Never persists to SQLite inventory, `session-layout.json`, or exports.
@MainActor
final class QuickConnectSessionRegistry: ObservableObject {
  static let shared = QuickConnectSessionRegistry()

  struct Entry: Equatable {
    let windowID: String
    let host: HostRecord
    let target: QuickConnectTarget
    let authentication: SSHSessionViewModel.AuthenticationChoice
  }

  @Published private(set) var entries: [String: Entry] = [:]

  func open(
    windowID: String = UUID().uuidString,
    target: QuickConnectTarget,
    environment: HostEnvironment = .development,
    authentication: SSHSessionViewModel.AuthenticationChoice
  ) -> Entry {
    let host = Self.makeTemporaryHost(for: target, id: "quick-connect-\(windowID)", environment: environment)
    let entry = Entry(
      windowID: windowID,
      host: host,
      target: target,
      authentication: authentication
    )
    entries[windowID] = entry
    return entry
  }

  func entry(for windowID: String) -> Entry? {
    entries[windowID]
  }

  func close(windowID: String) {
    entries.removeValue(forKey: windowID)
  }

  static func makeTemporaryHost(
    for target: QuickConnectTarget,
    id: String = "quick-connect-\(UUID().uuidString.lowercased())",
    environment: HostEnvironment = .development
  ) -> HostRecord {
    HostRecord(
      id: id,
      workspaceID: "quick-connect-ephemeral",
      groupID: nil,
      displayName: target.endpointString,
      address: target.host,
      environment: environment,
      version: 1,
      tags: [],
      protocols: [target.connectionProtocol.rawValue]
    )
  }
}

/// Pure, testable form model for Quick Connect target parsing, previewing, and authentication validation.
/// Validation errors never echo raw target strings or secrets (C4).
@MainActor
final class QuickConnectFormModel: ObservableObject {
  enum SSHAuthMethod: String, CaseIterable, Identifiable {
    case password
    case keychainCredential
    case sshAgent

    var id: Self { self }
  }

  @Published private(set) var isPreparing = true
  @Published private(set) var isRdpClientAvailable = false
  @Published private(set) var preparationError: String?

  func prepare(
    launcher: any RdpClientLaunching,
    credentialReferenceSource: @escaping @Sendable () throws -> [CredentialRefRecord]
  ) async {
    guard !Task.isCancelled else { return }
    isPreparing = true
    preparationError = nil
    let preparation = Task.detached {
      let available = launcher.isClientAvailable()
      let credentials = Result { try credentialReferenceSource() }
      return (available, credentials)
    }
    let (available, credentials) = await preparation.value
    guard !Task.isCancelled else { return }
    isRdpClientAvailable = available
    switch credentials {
    case .success(let records):
      updateCredentialRefs(records)
    case .failure:
      updateCredentialRefs([])
      preparationError = AppLocalization.format(
        "Credential metadata unavailable: %1$@",
        AppLocalization.string("The operation could not be completed.")
      )
    }
    isPreparing = false
  }

  private var isSyncingProtocolAndScheme = false

  @Published var rawInput: String = "" {
    didSet {
      if rawInput != oldValue {
        submitError = nil
        syncProtocolSelectionWithSchemeIfPresent()
      }
    }
  }

  @Published var selectedProtocol: QuickConnectProtocol = .ssh {
    didSet {
      if selectedProtocol != oldValue {
        submitError = nil
        syncSchemeIfPresentWithSelectedProtocol()
      }
    }
  }

  @Published var environment: HostEnvironment = .development
  @Published var sshUsernameOverride: String = NSUserName()
  @Published var sshAuthMethod: SSHAuthMethod = .password
  @Published var sshPassword: String = ""
  @Published var sshKeyFilePath: String = ""
  @Published var selectedCredentialID: String?
  @Published var rdpLaunchMode: RdpLaunchMode
  @Published var rdpUsername: String = ""
  @Published var credentialRefs: [CredentialRefRecord] = []
  @Published var submitError: String?
  @Published var launchState: RdpLaunchState = .idle

  init(
    defaultSSHUsername: String = UserDefaults.standard.string(forKey: "defaultSSHUsername") ?? "",
    defaultProtocol: String = UserDefaults.standard.string(forKey: HostRecord.preferredProtocolKey) ?? "ssh",
    defaultRdpLaunchMode: RdpLaunchMode = RdpLaunchMode(
      rawValue: UserDefaults.standard.string(forKey: "rdpLaunchMode") ?? ""
    ) ?? .external
  ) {
    let trimmedDefaultUser = defaultSSHUsername.trimmingCharacters(in: .whitespacesAndNewlines)
    self.sshUsernameOverride = trimmedDefaultUser.isEmpty ? NSUserName() : trimmedDefaultUser
    self.selectedProtocol = defaultProtocol == "rdp" ? .rdp : .ssh
    self.rdpLaunchMode = defaultRdpLaunchMode
  }

  /// Live parse result for the current input and selected protocol.
  var parseResult: Result<QuickConnectTarget, QuickConnectValidationError> {
    do {
      let target = try QuickConnectTarget.parse(rawInput, explicitProtocol: selectedProtocol)
      return .success(target)
    } catch let error as QuickConnectValidationError {
      return .failure(error)
    } catch {
      return .failure(.invalidSyntax)
    }
  }

  var parsedTarget: QuickConnectTarget? {
    if case .success(let target) = parseResult {
      return target
    }
    return nil
  }

  /// Live validation error shown when input is non-empty and invalid, or when submission failed.
  var validationErrorMessage: String? {
    if let submitError {
      return submitError
    }
    let trimmed = rawInput.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !trimmed.isEmpty else { return nil }
    if case .failure(let error) = parseResult {
      return error.localizedDescription
    }
    return nil
  }

  /// Resolved SSH username: URI username takes precedence when present; otherwise uses the form field.
  var effectiveSSHUsername: String {
    if let parsedUser = parsedTarget?.username, !parsedUser.isEmpty {
      return parsedUser
    }
    return sshUsernameOverride.trimmingCharacters(in: .whitespacesAndNewlines)
  }

  var isConnectingExternalRDP: Bool {
    launchState == .launching
  }

  var canConnect: Bool {
    guard !isConnectingExternalRDP, let target = parsedTarget else { return false }
    switch target.connectionProtocol {
    case .ssh:
      guard (try? QuickConnectTarget(
        connectionProtocol: .ssh,
        host: target.host,
        port: target.port,
        username: effectiveSSHUsername
      )) != nil else {
        return false
      }
      switch sshAuthMethod {
      case .password:
        return !sshPassword.isEmpty
      case .keychainCredential:
        guard let selectedCredentialID else { return false }
        return credentialRefs.contains(where: { $0.id == selectedCredentialID })
      case .sshAgent:
        return true
      }
    case .rdp:
      switch rdpLaunchMode {
      case .embedded:
        let user = rdpUsername.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !user.isEmpty, let selectedCredentialID else { return false }
        return credentialRefs.contains(where: { $0.id == selectedCredentialID })
      case .external:
        return true
      }
    }
  }

  func updateCredentialRefs(_ records: [CredentialRefRecord]) {
    let sorted = records.sorted { a, b in
      if (a.kind == .rdpPassword) != (b.kind == .rdpPassword) {
        return a.kind == .rdpPassword
      }
      return a.label.localizedCaseInsensitiveCompare(b.label) == .orderedAscending
    }
    credentialRefs = sorted
    if let current = selectedCredentialID, sorted.contains(where: { $0.id == current }) {
      return
    }
    selectedCredentialID = sorted.first?.id
  }

  enum ValidatedConnectionPlan: Equatable {
    case ssh(target: QuickConnectTarget, environment: HostEnvironment, authentication: SSHSessionViewModel.AuthenticationChoice)
    case rdpEmbedded(target: QuickConnectTarget, environment: HostEnvironment, username: String, credentialRefID: String)
    case rdpExternal(target: QuickConnectTarget, endpoint: String)
  }

  /// Validates the full form and returns a connection plan without side effects.
  /// Preserves `rawInput` on error and never includes raw input in error messages (C4).
  func validateForConnect() -> ValidatedConnectionPlan? {
    submitError = nil
    let baseTarget: QuickConnectTarget
    switch parseResult {
    case .success(let target):
      baseTarget = target
    case .failure(let error):
      submitError = error.localizedDescription
      return nil
    }

    switch baseTarget.connectionProtocol {
    case .ssh:
      let resolvedTarget: QuickConnectTarget
      do {
        resolvedTarget = try QuickConnectTarget(
          connectionProtocol: .ssh,
          host: baseTarget.host,
          port: baseTarget.port,
          username: effectiveSSHUsername
        )
      } catch let error as QuickConnectValidationError {
        submitError = error.localizedDescription
        return nil
      } catch {
        submitError = QuickConnectValidationError.invalidUsername.localizedDescription
        return nil
      }

      let authChoice: SSHSessionViewModel.AuthenticationChoice
      switch sshAuthMethod {
      case .password:
        guard !sshPassword.isEmpty else {
          submitError = AppLocalization.string("Password cannot be empty")
          return nil
        }
        let secret = ProtectedSecret(data: Data(sshPassword.utf8))
        // Never persist temporary Quick Connect passwords to Keychain (G1).
        authChoice = .password(secret: secret, saveToKeychain: false, label: nil)

      case .keychainCredential:
        guard let selectedCredentialID,
              let record = credentialRefs.first(where: { $0.id == selectedCredentialID }) else {
          submitError = AppLocalization.string("Choose a saved Keychain credential, or manage credentials in Security → Credentials.")
          return nil
        }
        let trimmedKeyPath = sshKeyFilePath.trimmingCharacters(in: .whitespacesAndNewlines)
        let identityURL: URL? = trimmedKeyPath.isEmpty
          ? nil
          : URL(fileURLWithPath: (trimmedKeyPath as NSString).expandingTildeInPath)
        authChoice = .keychainCredential(reference: record, identityFileURL: identityURL)

      case .sshAgent:
        authChoice = .sshAgent
      }

      return .ssh(target: resolvedTarget, environment: environment, authentication: authChoice)

    case .rdp:
      switch rdpLaunchMode {
      case .embedded:
        let user = rdpUsername.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !user.isEmpty else {
          submitError = RdpCredentialError.emptyUsername.localizedDescription
          return nil
        }
        guard let selectedCredentialID,
              credentialRefs.contains(where: { $0.id == selectedCredentialID }) else {
          submitError = RdpCredentialError.missingCredentialReference.localizedDescription
          return nil
        }
        return .rdpEmbedded(
          target: baseTarget,
          environment: environment,
          username: user,
          credentialRefID: selectedCredentialID
        )

      case .external:
        guard let endpoint = try? RdpLauncher.formatEndpoint(
          address: baseTarget.host,
          port: UInt16(baseTarget.port)
        ) else {
          submitError = QuickConnectValidationError.invalidPort.localizedDescription
          return nil
        }
        return .rdpExternal(target: baseTarget, endpoint: endpoint)
      }
    }
  }

  func clearSensitiveFields() {
    sshPassword = ""
  }

  private func syncProtocolSelectionWithSchemeIfPresent() {
    guard !isSyncingProtocolAndScheme else { return }
    let trimmed = rawInput.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    isSyncingProtocolAndScheme = true
    defer { isSyncingProtocolAndScheme = false }
    if trimmed.hasPrefix("ssh://") && selectedProtocol != .ssh {
      selectedProtocol = .ssh
    } else if trimmed.hasPrefix("rdp://") && selectedProtocol != .rdp {
      selectedProtocol = .rdp
    }
  }

  private func syncSchemeIfPresentWithSelectedProtocol() {
    guard !isSyncingProtocolAndScheme else { return }
    let trimmed = rawInput.trimmingCharacters(in: .whitespacesAndNewlines)
    let lower = trimmed.lowercased()
    let newPrefix = "\(selectedProtocol.rawValue)://"
    let updated: String?
    if lower.hasPrefix("ssh://") && selectedProtocol != .ssh {
      updated = newPrefix + String(trimmed.dropFirst("ssh://".count))
    } else if lower.hasPrefix("rdp://") && selectedProtocol != .rdp {
      updated = newPrefix + String(trimmed.dropFirst("rdp://".count))
    } else {
      updated = nil
    }
    if let updated {
      isSyncingProtocolAndScheme = true
      defer { isSyncingProtocolAndScheme = false }
      rawInput = updated
    }
  }
}

