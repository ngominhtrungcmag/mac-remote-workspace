import Foundation

public enum HostEnvironment: String, CaseIterable, Identifiable, Sendable {
  case development
  case staging
  case production

  public var id: Self { self }

  public var title: String {
    switch self {
    case .development: "Development"
    case .staging: "Staging"
    case .production: "Production"
    }
  }
}

public struct WorkspaceRecord: Equatable, Identifiable, Sendable {
  public let id: String
  public let name: String
  public let version: Int64

  public init(id: String, name: String, version: Int64 = 1) {
    self.id = id
    self.name = name
    self.version = version
  }
}

public struct HostGroupRecord: Equatable, Identifiable, Sendable {
  public let id: String
  public let workspaceID: String
  public let name: String
  public let sortOrder: Int
  public let version: Int64

  public init(id: String, workspaceID: String, name: String, sortOrder: Int = 0, version: Int64 = 1) {
    self.id = id
    self.workspaceID = workspaceID
    self.name = name
    self.sortOrder = sortOrder
    self.version = version
  }
}

public enum OrganizationNameValidationError: Error, Equatable, AppCoreLocalizedError {
  case emptyName
  case nameTooLong
  case invalidName

  public func displayDescription(locale: Locale?) -> String? {
    switch self {
    case .emptyName: AppCoreLocalization.string("Enter a name.", locale: locale)
    case .nameTooLong: AppCoreLocalization.string("Names must be 80 characters or fewer.", locale: locale)
    case .invalidName: AppCoreLocalization.string("Names cannot contain control characters.", locale: locale)
    }
  }
}

public struct HostDraft: Equatable, Sendable {
  public let displayName: String
  public let address: String
  public let environment: HostEnvironment
  public let workspaceID: String?
  public let groupID: String?
  public let tags: [String]?
  public let protocols: [String]?

  public init(
    displayName: String,
    address: String,
    environment: HostEnvironment,
    workspaceID: String? = nil,
    groupID: String? = nil,
    tags: [String]? = nil, protocols: [String]? = nil
  ) {
    self.tags = tags
    self.protocols = protocols
    self.displayName = displayName
    self.address = address
    self.environment = environment
    self.workspaceID = workspaceID
    self.groupID = groupID
  }
}

public struct HostRecord: Equatable, Identifiable, Sendable {
  public let id: String
  public let workspaceID: String
  public let groupID: String?
  public let displayName: String
  public let address: String
  public let environment: HostEnvironment
  public let version: Int64
  /// Tag names and connection protocols ("ssh"/"rdp"); populated by listHosts for search/filter (FR-003).
  public let tags: [String]
  public let protocols: [String]
  public let isFavorite: Bool

  public init(
    id: String,
    workspaceID: String,
    groupID: String? = nil,
    displayName: String,
    address: String,
    environment: HostEnvironment,
    version: Int64,
    tags: [String] = [],
    protocols: [String] = [],
    isFavorite: Bool = false
  ) {
    self.isFavorite = isFavorite
    self.tags = tags
    self.protocols = protocols
    self.id = id
    self.workspaceID = workspaceID
    self.groupID = groupID
    self.displayName = displayName
    self.address = address
    self.environment = environment
    self.version = version
  }
}

public protocol HostRepository: AnyObject {
  func listWorkspaces() throws -> [WorkspaceRecord]
  func listGroups(workspaceID: String) throws -> [HostGroupRecord]
  func listHosts() throws -> [HostRecord]
  func createWorkspace(name: String) throws -> WorkspaceRecord
  func updateWorkspace(id: String, expectedVersion: Int64, name: String) throws -> WorkspaceRecord
  func deleteWorkspace(id: String, expectedVersion: Int64) throws
  func createGroup(workspaceID: String, name: String) throws -> HostGroupRecord
  func updateGroup(id: String, expectedVersion: Int64, name: String) throws -> HostGroupRecord
  func deleteGroup(id: String, expectedVersion: Int64) throws
  func createHost(_ draft: HostDraft) throws -> HostRecord
  func updateHost(id: String, expectedVersion: Int64, draft: HostDraft) throws -> HostRecord
  func setHostFavorite(id: String, isFavorite: Bool) throws -> HostRecord
  func moveHost(id: String, expectedVersion: Int64, toWorkspaceID: String, groupID: String?) throws -> HostRecord
  func deleteHost(id: String) throws
  func importInventory(
    workspaces: [ImportedWorkspaceDraft],
    groups: [ImportedGroupDraft],
    hosts: [ImportedHostDraft],
    conflictPolicy: ImportConflictPolicy
  ) throws -> ImportExecutionResult
}

// MARK: - Audit Events (FR-013, FR-026)

public enum AuditOutcome: String, Sendable, Codable, Equatable {
  case success
  case failure
  case denied
}

public struct AuditEventRecord: Equatable, Identifiable, Sendable {
  public let id: String
  public let action: String
  public let entityType: String
  public let entityID: String?
  public let outcome: AuditOutcome
  public let errorCode: String?
  public let occurredAt: Date

  public init(
    id: String = UUID().uuidString.lowercased(),
    action: String,
    entityType: String,
    entityID: String? = nil,
    outcome: AuditOutcome,
    errorCode: String? = nil,
    occurredAt: Date = Date()
  ) {
    self.id = id
    self.action = action
    self.entityType = entityType
    self.entityID = entityID
    self.outcome = outcome
    self.errorCode = errorCode
    self.occurredAt = occurredAt
  }
}

public protocol AuditRepository: AnyObject {
  func recordAuditEvent(
    action: String,
    entityType: String,
    entityID: String?,
    outcome: AuditOutcome,
    errorCode: String?
  ) throws
  func listAuditEvents(limit: Int) throws -> [AuditEventRecord]
}

public protocol RdpHostTrustRepository: AnyObject, Sendable {
  func getRdpHostTrust(host: String, port: Int) throws -> RdpCertificateRecord?
  func recordRdpHostTrust(record: RdpCertificateRecord) throws
  func deleteRdpHostTrust(host: String, port: Int) throws
  func listRdpHostTrust() throws -> [RdpCertificateRecord]
}

// MARK: - Import & Export Models (FR-014, US-004)

public struct ImportedWorkspaceDraft: Sendable, Equatable {
  public let name: String
  public init(name: String) { self.name = name }
}

public struct ImportedGroupDraft: Sendable, Equatable {
  public let workspaceName: String
  public let name: String
  public let snippets: [ExportedSnippet]?
  public init(workspaceName: String, name: String, snippets: [ExportedSnippet]? = nil) {
    self.workspaceName = workspaceName
    self.name = name
    self.snippets = snippets
  }
}

public struct ImportedHostDraft: Sendable, Equatable {
  public let workspaceName: String
  public let groupName: String?
  public let displayName: String
  public let address: String
  public let environment: HostEnvironment
  public let tags: [String]?
  public let profiles: [ExportedProfile]?
  public let protocols: [String]?
  public let sshSettings: SSHConnectionSettings?
  public let snippets: [ExportedSnippet]?
  public let matchAliasOnly: Bool

  public init(
    workspaceName: String,
    groupName: String?,
    displayName: String,
    address: String,
    environment: HostEnvironment, tags: [String]? = nil, profiles: [ExportedProfile]? = nil, protocols: [String]? = nil,
    sshSettings: SSHConnectionSettings? = nil, snippets: [ExportedSnippet]? = nil, matchAliasOnly: Bool = false
  ) {
    self.tags = tags; self.profiles = profiles; self.protocols = protocols; self.sshSettings = sshSettings
    self.snippets = snippets; self.matchAliasOnly = matchAliasOnly
    self.workspaceName = workspaceName
    self.groupName = groupName
    self.displayName = displayName
    self.address = address
    self.environment = environment
  }
}

public enum ImportConflictPolicy: String, CaseIterable, Identifiable, Sendable {
  case skip = "Skip existing"
  case overwrite = "Update existing"
  case keepBoth = "Import as copy"

  public var id: Self { self }
}

public struct ImportExecutionResult: Sendable, Equatable {
  public let addedHostsCount: Int
  public let updatedHostsCount: Int
  public let skippedHostsCount: Int
  public let createdWorkspacesCount: Int
  public let createdGroupsCount: Int

  public init(
    addedHostsCount: Int = 0,
    updatedHostsCount: Int = 0,
    skippedHostsCount: Int = 0,
    createdWorkspacesCount: Int = 0,
    createdGroupsCount: Int = 0
  ) {
    self.addedHostsCount = addedHostsCount
    self.updatedHostsCount = updatedHostsCount
    self.skippedHostsCount = skippedHostsCount
    self.createdWorkspacesCount = createdWorkspacesCount
    self.createdGroupsCount = createdGroupsCount
  }
}

/// Kind of secret a credential reference protects.
public enum CredentialKind: String, CaseIterable, Sendable, Equatable {
  case password
  case keyPassphrase = "key_passphrase"
  case rdpPassword = "rdp_password"

  public var title: String {
    switch self {
    case .password: "SSH password"
    case .keyPassphrase: "Key passphrase"
    case .rdpPassword: "Windows / RDP password"
    }
  }
}

/// Opaque reference metadata for a Keychain-backed credential. Secret values
/// never pass through this record (FR-004).
public struct CredentialRefRecord: Equatable, Identifiable, Sendable {
  public let id: String
  public let label: String
  public let kind: CredentialKind
  /// Opaque Keychain reference (service/account) with no secret material.
  public let keychainItemID: String

  public init(id: String, label: String, kind: CredentialKind, keychainItemID: String) {
    self.id = id
    self.label = label
    self.kind = kind
    self.keychainItemID = keychainItemID
  }
}

public enum CredentialRefValidationError: Error, Equatable, AppCoreLocalizedError {
  case emptyLabel
  case labelTooLong
  case invalidLabel

  public func displayDescription(locale: Locale?) -> String? {
    switch self {
    case .emptyLabel: AppCoreLocalization.string("Enter a credential label.", locale: locale)
    case .labelTooLong: AppCoreLocalization.string("Credential labels must be 120 characters or fewer.", locale: locale)
    case .invalidLabel: AppCoreLocalization.string("Credential labels cannot contain control characters.", locale: locale)
    }
  }
}

/// Metadata repository for Keychain credential references.
public protocol CredentialRefRepository: AnyObject {
  func listCredentialRefs() throws -> [CredentialRefRecord]
  /// Persists one reference after the secret already exists in the Keychain.
  func createCredentialRef(label: String, kind: CredentialKind, keychainItemID: String) throws -> CredentialRefRecord
  func updateCredentialRef(id: String, expectedLabel: String, label: String) throws -> CredentialRefRecord
  func deleteCredentialRef(id: String) throws
  /// Number of stored connection profiles that still reference this credential.
  func credentialRefUsageCount(id: String) throws -> Int
}


public enum HostValidationError: Error, Equatable, AppCoreLocalizedError {
  case emptyDisplayName
  case displayNameTooLong
  case invalidDisplayName
  case invalidAddress

  public func displayDescription(locale: Locale?) -> String? {
    switch self {
    case .emptyDisplayName: AppCoreLocalization.string("Enter a host name.", locale: locale)
    case .displayNameTooLong: AppCoreLocalization.string("Host names must be 120 characters or fewer.", locale: locale)
    case .invalidDisplayName: AppCoreLocalization.string("Host names cannot contain control characters.", locale: locale)
    case .invalidAddress: AppCoreLocalization.string("Enter a host name or IP address using supported characters.", locale: locale)
    }
  }
}

public enum SQLiteRepositoryError: Error, Equatable, AppCoreLocalizedError {
  case sqlite(code: Int32, message: String)
  case unsupportedSchemaVersion(Int32)
  case missingMigration(String)
  case foreignKeyViolation
  case localPermissionDenied
  case invalidStoredEnvironment
  case workspaceNotFound
  case workspaceRequired
  case workspaceChanged
  case workspaceInUse
  case groupNotFound
  case groupChanged
  case groupNameAlreadyExists
  case groupWorkspaceMismatch
  case hostNotFound
  case hostChanged
  case hostInUse
  case commandSnippetNotFound
  case commandSnippetChanged
  case commandSnippetOwnerNotFound
  case invalidStoredCommandSnippet
  case credentialRefNotFound
  case credentialRefChanged
  case credentialRefInUse
  case invalidStoredCredentialRef
  case closed

  public func displayDescription(locale: Locale?) -> String? {
    switch self {
    case .sqlite:
      AppCoreLocalization.string("The local host database could not complete the operation.", locale: locale)
    case .unsupportedSchemaVersion:
      AppCoreLocalization.string("The local host database was created by a newer app version.", locale: locale)
    case .missingMigration:
      AppCoreLocalization.string("A required local database migration is missing.", locale: locale)
    case .foreignKeyViolation:
      AppCoreLocalization.string("The database migration would break existing references.", locale: locale)
    case .localPermissionDenied:
      AppCoreLocalization.string("The app could not secure the local host database file.", locale: locale)
    case .invalidStoredEnvironment:
      AppCoreLocalization.string("The database contains an unsupported host environment.", locale: locale)
    case .workspaceNotFound:
      AppCoreLocalization.string("The selected workspace no longer exists.", locale: locale)
    case .workspaceRequired:
      AppCoreLocalization.string("Select a workspace before adding a host.", locale: locale)
    case .workspaceChanged:
      AppCoreLocalization.string("This workspace changed in another window. Reopen it before saving.", locale: locale)
    case .workspaceInUse:
      AppCoreLocalization.string("Close active sessions or transfers in this workspace before deleting it.", locale: locale)
    case .groupNotFound:
      AppCoreLocalization.string("The selected group no longer exists.", locale: locale)
    case .groupChanged:
      AppCoreLocalization.string("This group changed in another window. Reopen it before saving.", locale: locale)
    case .groupNameAlreadyExists:
      AppCoreLocalization.string("A group with this name already exists in the workspace.", locale: locale)
    case .groupWorkspaceMismatch:
      AppCoreLocalization.string("Choose a group that belongs to the selected workspace.", locale: locale)
    case .hostNotFound:
      AppCoreLocalization.string("The host no longer exists.", locale: locale)
    case .hostChanged:
      AppCoreLocalization.string("This host changed in another window. Reopen it before saving.", locale: locale)
    case .hostInUse:
      AppCoreLocalization.string("Close the host's active session or transfer before deleting it.", locale: locale)
    case .commandSnippetNotFound:
      AppCoreLocalization.string("The command snippet no longer exists.", locale: locale)
    case .commandSnippetChanged:
      AppCoreLocalization.string("This command snippet changed in another window. Reopen it before saving.", locale: locale)
    case .commandSnippetOwnerNotFound:
      AppCoreLocalization.string("The host or group for this command snippet no longer exists.", locale: locale)
    case .invalidStoredCommandSnippet:
      AppCoreLocalization.string("The local database contains an invalid command snippet.", locale: locale)
    case .credentialRefNotFound:
      AppCoreLocalization.string("The credential reference no longer exists.", locale: locale)
    case .credentialRefChanged:
      AppCoreLocalization.string("This credential changed in another window. Reload it before saving.", locale: locale)
    case .credentialRefInUse:
      AppCoreLocalization.string("This credential is still referenced by a saved connection profile. Unlink it first.", locale: locale)
    case .invalidStoredCredentialRef:
      AppCoreLocalization.string("The local database contains an invalid credential reference.", locale: locale)
    case .closed:
      AppCoreLocalization.string("The local host database is closed.", locale: locale)
    }
  }
}
