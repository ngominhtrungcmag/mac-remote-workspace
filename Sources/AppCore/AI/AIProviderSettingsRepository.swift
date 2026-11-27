import Foundation
import SQLite3

public enum AIProviderKind: String, Codable, Sendable, CaseIterable {
  case appleFoundationModels
  case localOpenAICompatible
  case openAI
  case anthropic
  case googleGemini
  case openRouter
  case claudeAgent
  case codexCLI
}

public struct AIProviderProfile: Identifiable, Equatable, Sendable {
  public let id: String
  public let name: String
  public let kind: AIProviderKind
  public let endpointURL: URL?
  public let modelName: String?
  public let credentialRefID: String?
  public let cliExecutablePath: String?
  public let isEnabled: Bool

  public init(id: String = UUID().uuidString.lowercased(), name: String, kind: AIProviderKind,
              endpointURL: URL? = nil, modelName: String? = nil, credentialRefID: String? = nil,
              isEnabled: Bool = true, cliExecutablePath: String? = nil) {
    self.id = id
    self.name = name
    self.kind = kind
    self.endpointURL = endpointURL
    self.modelName = modelName
    self.credentialRefID = credentialRefID
    self.cliExecutablePath = cliExecutablePath
    self.isEnabled = isEnabled
  }
}

/// Open after SQLiteHostRepository applies migration 0013. Never owns secret values.
public final class AIProviderSettingsRepository: @unchecked Sendable {
  private let lock = NSLock()
  private let connection: OpaquePointer

  public init(databaseURL: URL) throws {
    var handle: OpaquePointer?
    guard sqlite3_open_v2(databaseURL.path, &handle, SQLITE_OPEN_READWRITE | SQLITE_OPEN_FULLMUTEX, nil) == SQLITE_OK,
          let handle else {
      if let handle { sqlite3_close_v2(handle) }
      throw AIProviderError.storageFailure
    }
    guard sqlite3_exec(handle, "PRAGMA foreign_keys=ON; PRAGMA busy_timeout=5000;", nil, nil, nil) == SQLITE_OK else {
      sqlite3_close_v2(handle)
      throw AIProviderError.storageFailure
    }
    self.connection = handle
  }

  deinit { sqlite3_close_v2(connection) }

  public func listProfiles() throws -> [AIProviderProfile] {
    lock.lock()
    defer { lock.unlock() }
    let statement = try prepare("SELECT id, name, kind, endpoint_url, model_name, credential_ref_id, is_enabled, cli_executable_path FROM ai_provider_profiles ORDER BY created_at, id")
    defer { sqlite3_finalize(statement) }
    var profiles: [AIProviderProfile] = []
    while true {
      let status = sqlite3_step(statement)
      if status == SQLITE_DONE { return profiles }
      guard status == SQLITE_ROW, let id = text(statement, 0), let name = text(statement, 1),
            let rawKind = text(statement, 2), let kind = AIProviderKind(rawValue: rawKind) else {
        throw AIProviderError.storageFailure
      }
      let endpoint = text(statement, 3)
      guard endpoint == nil || URL(string: endpoint!) != nil else { throw AIProviderError.invalidProfile }
      let profile = AIProviderProfile(id: id, name: name, kind: kind, endpointURL: endpoint.flatMap(URL.init(string:)),
                                      modelName: text(statement, 4), credentialRefID: text(statement, 5),
                                      isEnabled: sqlite3_column_int(statement, 6) != 0, cliExecutablePath: text(statement, 7))
      try validate(profile)
      profiles.append(profile)
    }
  }

  public func saveProfile(_ profile: AIProviderProfile) throws {
    lock.lock()
    defer { lock.unlock() }
    try validate(profile)
    let statement = try prepare("""
      INSERT INTO ai_provider_profiles (id, name, kind, endpoint_url, model_name, credential_ref_id, is_enabled, cli_executable_path)
      VALUES (?, ?, ?, ?, ?, ?, ?, ?)
      ON CONFLICT(id) DO UPDATE SET name=excluded.name, kind=excluded.kind, endpoint_url=excluded.endpoint_url,
      model_name=excluded.model_name, credential_ref_id=excluded.credential_ref_id, is_enabled=excluded.is_enabled,
      cli_executable_path=excluded.cli_executable_path
      """)
    defer { sqlite3_finalize(statement) }
    try bind([profile.id, profile.name, profile.kind.rawValue, profile.endpointURL?.absoluteString,
              profile.modelName, profile.credentialRefID, profile.isEnabled ? "1" : "0", profile.cliExecutablePath], to: statement)
    guard sqlite3_step(statement) == SQLITE_DONE else { throw AIProviderError.storageFailure }
  }

  public func deleteProfile(id: String) throws {
    lock.lock()
    defer { lock.unlock() }
    let statement = try prepare("DELETE FROM ai_provider_profiles WHERE id=?")
    defer { sqlite3_finalize(statement) }
    try bind([id], to: statement)
    guard sqlite3_step(statement) == SQLITE_DONE else { throw AIProviderError.storageFailure }
  }

  private func validate(_ profile: AIProviderProfile) throws {
    for value in [profile.id, profile.name, profile.modelName, profile.credentialRefID].compactMap({ $0 }) {
      guard !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, value.utf8.count <= 256,
            value.rangeOfCharacter(from: .controlCharacters) == nil,
            AIRedactionFilter.preview(value) == value else { throw AIProviderError.invalidProfile }
    }
    if profile.kind.isCLIAgent {
      try profile.validateCLI()
      return
    }
    guard profile.cliExecutablePath == nil else { throw AIProviderError.invalidProfile }
    if profile.kind == .localOpenAICompatible {
      guard let endpoint = profile.endpointURL, let model = profile.modelName else { throw AIProviderError.invalidProfile }
      _ = try LocalOpenAICompatibleProvider(endpoint: endpoint, model: model)
    } else if profile.kind.isAPIKeyCloud {
      try BYOKCloudProvider.validateProfile(profile)
    } else if profile.endpointURL != nil || profile.credentialRefID != nil { throw AIProviderError.invalidProfile }
  }

  private func prepare(_ sql: String) throws -> OpaquePointer {
    var statement: OpaquePointer?
    guard sqlite3_prepare_v2(connection, sql, -1, &statement, nil) == SQLITE_OK, let statement else {
      throw AIProviderError.storageFailure
    }
    return statement
  }

  private func bind(_ values: [String?], to statement: OpaquePointer) throws {
    for (index, value) in values.enumerated() {
      let status = value.map { value in
        value.withCString { sqlite3_bind_text(statement, Int32(index + 1), $0, -1, unsafeBitCast(-1, to: sqlite3_destructor_type.self)) }
      } ?? sqlite3_bind_null(statement, Int32(index + 1))
      guard status == SQLITE_OK else { throw AIProviderError.storageFailure }
    }
  }

  private func text(_ statement: OpaquePointer, _ column: Int32) -> String? {
    sqlite3_column_text(statement, column).map { String(cString: $0) }
  }
}
