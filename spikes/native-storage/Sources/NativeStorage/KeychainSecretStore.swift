import Foundation
import Security

public struct KeychainReference: Equatable {
  public let service: String
  public let account: String

  public init(service: String, account: String) {
    self.service = service
    self.account = account
  }
}

public enum KeychainFailure: Error, Equatable {
  case accessDenied(Int32)
  case unavailable(Int32)
  case itemNotFound
  case other(Int32)
}

public struct KeychainSecretStore {
  public init() {}

  public func add(_ value: Data, at reference: KeychainReference) throws {
    var query = attributes(for: reference)
    query[kSecValueData as String] = value
    let status = SecItemAdd(query as CFDictionary, nil)
    guard status == errSecSuccess else { throw Self.failure(for: status) }
  }

  public func read(at reference: KeychainReference) throws -> Data {
    var query = attributes(for: reference)
    query[kSecReturnData as String] = true
    query[kSecMatchLimit as String] = kSecMatchLimitOne
    var result: CFTypeRef?
    let status = SecItemCopyMatching(query as CFDictionary, &result)
    guard status == errSecSuccess else { throw Self.failure(for: status) }
    guard let value = result as? Data else { throw KeychainFailure.other(errSecDecode) }
    return value
  }

  public func delete(at reference: KeychainReference) throws {
    let status = SecItemDelete(attributes(for: reference) as CFDictionary)
    guard status == errSecSuccess else { throw Self.failure(for: status) }
  }

  static func failure(for status: OSStatus) -> KeychainFailure {
    switch status {
    case errSecUserCanceled, errSecAuthFailed: .accessDenied(status)
    case errSecInteractionNotAllowed, errSecNotAvailable: .unavailable(status)
    case errSecItemNotFound: .itemNotFound
    default: .other(status)
    }
  }

  private func attributes(for reference: KeychainReference) -> [String: Any] {
    [
      kSecClass as String: kSecClassGenericPassword,
      kSecAttrService as String: reference.service,
      kSecAttrAccount as String: reference.account,
    ]
  }
}
