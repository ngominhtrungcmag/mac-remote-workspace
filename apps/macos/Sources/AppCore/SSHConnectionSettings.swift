import Foundation

/// Non-secret connection settings; credentials are referenced only by their inventory ID.
public struct SSHConnectionSettings: Codable, Equatable, Sendable {
  public enum Auth: String, Codable, CaseIterable, Sendable { case password, keychainCredential, sshAgent }

  public var username: String
  public var port: Int
  public var auth: Auth
  public var credentialID: String?
  public var keyFilePath: String

  public init(username: String, port: Int, auth: Auth = .password, credentialID: String? = nil, keyFilePath: String = "") {
    self.username = username
    self.port = port
    self.auth = auth
    self.credentialID = credentialID
    self.keyFilePath = keyFilePath
  }
}
