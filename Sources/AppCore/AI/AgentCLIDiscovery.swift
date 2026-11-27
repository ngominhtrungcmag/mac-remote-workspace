import Darwin
import Foundation
import Security

public protocol AgentCLICodeSignatureVerifying: Sendable {
  func verify(executable: URL, kind: AIProviderKind) throws
}

public struct AppleCodeSignatureVerifier: AgentCLICodeSignatureVerifying {
  public init() {}

  public func verify(executable: URL, kind: AIProviderKind) throws {
    let team: String
    let identifier: String
    switch kind {
    case .claudeAgent: (team, identifier) = ("Q6L2SF6YDW", "com.anthropic.claude-code")
    case .codexCLI: (team, identifier) = ("2DC432GLL2", "codex")
    default: throw AIProviderError.invalidProfile
    }
    var requirement: SecRequirement?
    var code: SecStaticCode?
    var information: CFDictionary?
    let flags = SecCSFlags()
    let rule = """
      anchor apple generic and certificate leaf[field.1.2.840.113635.100.6.1.13] exists
      and certificate leaf[subject.OU] = "\(team)" and identifier "\(identifier)"
      """
    guard SecRequirementCreateWithString(rule as CFString, flags, &requirement) == errSecSuccess,
          SecStaticCodeCreateWithPath(executable as CFURL, flags, &code) == errSecSuccess,
          let code, let requirement,
          SecStaticCodeCheckValidity(code, SecCSFlags(rawValue: kSecCSCheckAllArchitectures), requirement) == errSecSuccess,
          SecCodeCopySigningInformation(code, SecCSFlags(rawValue: kSecCSSigningInformation), &information) == errSecSuccess,
          let signing = information as? [String: Any],
          signing[kSecCodeInfoTeamIdentifier as String] as? String == team,
          signing[kSecCodeInfoIdentifier as String] as? String == identifier else {
      throw AIProviderError.unavailable
    }
  }
}

public struct AgentCLIDiscovery: Sendable {
  let verifier: any AgentCLICodeSignatureVerifying
  private let home: String

  public init(verifier: any AgentCLICodeSignatureVerifying = AppleCodeSignatureVerifier()) {
    self.init(verifier: verifier, home: FileManager.default.homeDirectoryForCurrentUser.path)
  }

  init(verifier: any AgentCLICodeSignatureVerifying, home: String) {
    self.verifier = verifier
    self.home = home
  }

  public func resolve(profile: AIProviderProfile, trustCustomExecutable: Bool = false) throws -> URL {
    try profile.validateCLI()
    if let path = profile.cliExecutablePath {
      guard trustCustomExecutable else { throw AIProviderError.invalidProfile }
      let url = try Self.resolvePath(path, excluding: excludedRoots)
      try verifier.verify(executable: url, kind: profile.kind)
      return url
    }
    let name = profile.kind == .claudeAgent ? "claude" : "codex"
    let roots = [".local/bin", ".local/share/claude", ".claude", ".codex", ".npm-global", ".bun", ".volta", ".nvm"]
      .map { home + "/" + $0 } + ["/opt/homebrew", "/usr/local", "/usr/bin"]
    let nvm = home + "/.nvm/versions/node"
    let nodeVersions = (try? FileManager.default.contentsOfDirectory(atPath: nvm)) ?? []
    let bins = [home + "/.local/bin", "/opt/homebrew/bin", "/usr/local/bin", home + "/.npm-global/bin",
                home + "/.bun/bin", home + "/.volta/bin", "/usr/bin"]
      + nodeVersions.sorted().reversed().map { nvm + "/" + $0 + "/bin" }
    for bin in bins {
      guard let url = try? Self.resolvePath(bin + "/" + name, excluding: excludedRoots),
            roots.contains(where: { url.path.hasPrefix($0 + "/") }) else { continue }
      if (try? verifier.verify(executable: url, kind: profile.kind)) != nil { return url }
    }
    throw AIProviderError.unavailable
  }

  private var excludedRoots: [String] {
    ["/tmp", "/private/tmp", "/var/tmp", "/private/var/tmp", "/var/folders", "/private/var/folders",
     "/" + NSTemporaryDirectory().trimmingCharacters(in: CharacterSet(charactersIn: "/")),
     home + "/Downloads", home + "/Desktop"]
  }

  static func safeOwner(_ entry: stat) -> Bool { entry.st_uid == getuid() || entry.st_uid == 0 }

  static func safeExecutable(_ entry: stat) -> Bool {
    safeOwner(entry) && entry.st_mode & S_IFMT == S_IFREG && entry.st_mode & 0o022 == 0
      && entry.st_mode & 0o111 != 0
  }

  static func resolvePath(_ path: String, excluding roots: [String]) throws -> URL {
    guard path.hasPrefix("/") else { throw AIProviderError.invalidProfile }
    var remaining = Array(path.split(separator: "/").reversed())
    var resolved: [Substring] = []
    var hops = 0
    var root = stat()
    guard lstat("/", &root) == 0, safeOwner(root), root.st_mode & S_IFMT == S_IFDIR,
          root.st_mode & 0o022 == 0 else { throw AIProviderError.unavailable }
    while let component = remaining.popLast() {
      if component == "." { continue }
      if component == ".." {
        if !resolved.isEmpty { resolved.removeLast() }
        continue
      }
      let candidate = "/" + (resolved + [component]).joined(separator: "/")
      guard !roots.contains(where: {
        candidate.caseInsensitiveCompare($0) == .orderedSame || candidate.lowercased().hasPrefix($0.lowercased() + "/")
      }) else { throw AIProviderError.invalidProfile }

      var entry = stat()
      guard lstat(candidate, &entry) == 0, safeOwner(entry) else { throw AIProviderError.unavailable }
      if entry.st_mode & S_IFMT == S_IFLNK {
        hops += 1
        guard hops <= 16 else { throw AIProviderError.unavailable }
        var bytes = [UInt8](repeating: 0, count: Int(PATH_MAX))
        let count = candidate.withCString { readlink($0, &bytes, bytes.count) }
        guard count > 0, count < bytes.count, let link = String(bytes: bytes.prefix(count), encoding: .utf8) else {
          throw AIProviderError.unavailable
        }
        if link.hasPrefix("/") { resolved.removeAll() }
        remaining.append(contentsOf: link.split(separator: "/").reversed())
      } else if remaining.isEmpty {
        guard safeExecutable(entry) else { throw AIProviderError.unavailable }
        return URL(fileURLWithPath: candidate)
      } else {
        guard entry.st_mode & S_IFMT == S_IFDIR, entry.st_mode & 0o022 == 0 else {
          throw AIProviderError.unavailable
        }
        resolved.append(component)
      }
    }
    throw AIProviderError.unavailable
  }
}

extension AIProviderProfile {
  func validateCLI() throws {
    guard kind.isCLIAgent, endpointURL == nil, credentialRefID == nil else { throw AIProviderError.invalidProfile }
    if let modelName {
      let allowed = CharacterSet(charactersIn: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789._:/-")
      guard !modelName.isEmpty, !modelName.hasPrefix("-"), modelName.utf8.count <= 256,
            modelName.unicodeScalars.allSatisfy(allowed.contains),
            AIRedactionFilter.preview(modelName) == modelName else { throw AIProviderError.invalidProfile }
    }
    if let cliExecutablePath {
      guard cliExecutablePath.hasPrefix("/"), cliExecutablePath.utf8.count <= 512,
            cliExecutablePath.rangeOfCharacter(from: .controlCharacters) == nil,
            !cliExecutablePath.split(separator: "/").contains(".."),
            AIRedactionFilter.preview(cliExecutablePath) == cliExecutablePath else { throw AIProviderError.invalidProfile }
    }
  }
}
