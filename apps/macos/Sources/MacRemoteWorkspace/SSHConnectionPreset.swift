import Foundation

/// Per-host SSH connection defaults set in Edit Host, so Connect needs no typing.
/// Holds no secrets: passwords/keys live in Keychain and are referenced by credential ID.
// ponytail: UserDefaults keyed by host ID; move to a host_ssh_settings table if import/export must carry it.
struct SSHConnectionPreset: Codable, Equatable {
  enum Auth: String, Codable, CaseIterable { case password, keychainCredential, sshAgent }

  // Defaults come from Settings > SSH.
  var username = UserDefaults.standard.string(forKey: "defaultSSHUsername").flatMap { $0.isEmpty ? nil : $0 } ?? ""
  var port = UserDefaults.standard.object(forKey: "defaultSSHPort") as? Int ?? 22
  var auth = Auth.password
  var credentialID: String?
  var keyFilePath = ""

  var canConnectWithoutPrompt: Bool {
    switch auth {
    case .password: false
    case .keychainCredential: credentialID != nil
    case .sshAgent: true
    }
  }

  private static func key(_ hostID: String) -> String { "ssh.preset.\(hostID)" }

  static func load(hostID: String) -> SSHConnectionPreset? {
    UserDefaults.standard.data(forKey: key(hostID)).flatMap { try? JSONDecoder().decode(Self.self, from: $0) } ?? Self()
  }

  func save(hostID: String) {
    UserDefaults.standard.set(try? JSONEncoder().encode(self), forKey: Self.key(hostID))
  }
}
