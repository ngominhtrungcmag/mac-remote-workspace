import Foundation

/// Per-host SSH connection defaults set in Edit Host, so Connect needs no typing.
/// Holds no secrets: passwords/keys live in Keychain and are referenced by credential ID.
// ponytail: UserDefaults keyed by host ID; move to a host_ssh_settings table if import/export must carry it.
struct SSHConnectionPreset: Codable, Equatable {
  enum Auth: String, Codable, CaseIterable { case password, keychainCredential, sshAgent }

  var username = NSUserName()
  var port = 22
  var auth = Auth.password
  var credentialID: String?
  var keyFilePath = ""

  private static func key(_ hostID: String) -> String { "ssh.preset.\(hostID)" }

  static func load(hostID: String) -> SSHConnectionPreset? {
    UserDefaults.standard.data(forKey: key(hostID)).flatMap { try? JSONDecoder().decode(Self.self, from: $0) }
  }

  func save(hostID: String) {
    UserDefaults.standard.set(try? JSONEncoder().encode(self), forKey: Self.key(hostID))
  }
}
