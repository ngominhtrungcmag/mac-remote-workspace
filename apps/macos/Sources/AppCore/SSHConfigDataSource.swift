import Foundation

// P2 optional data source (FR-024 scoped down): declarative, read-only import of
// host aliases from an OpenSSH config file. Pure text parsing; nothing is executed.
// Only `Host` and `HostName` are read. IdentityFile, ProxyCommand, Include,
// Match, passwords etc. are ignored so no secret or command is ever imported.

extension InventoryImportExportService {
  static let maxSSHConfigBytes = 1_048_576

  public static func previewSSHConfig(
    text: String,
    repository: HostRepository
  ) throws -> InventoryImportPreview {
    guard text.utf8.count <= maxSSHConfigBytes else {
      throw InventoryImportExportError.invalidCSV("SSH config exceeds 1 MiB.")
    }
    guard !text.unicodeScalars.contains(where: { $0.value == 0 }) else {
      throw InventoryImportExportError.invalidCSV("SSH config contains binary data.")
    }

    var blocks: [(alias: String, hostName: String?)] = []
    var current: [Int] = []  // indexes into blocks for the current Host line

    for rawLine in text.split(whereSeparator: \.isNewline) {
      let line = rawLine.trimmingCharacters(in: .whitespaces)
      if line.isEmpty || line.hasPrefix("#") { continue }
      let parts = line.split(maxSplits: 1, whereSeparator: { $0 == " " || $0 == "\t" || $0 == "=" })
      guard parts.count == 2 else { continue }
      let key = parts[0].lowercased()
      let value = parts[1].trimmingCharacters(in: CharacterSet(charactersIn: " \t="))

      switch key {
      case "host":
        current = []
        let aliases = value.split(whereSeparator: { $0 == " " || $0 == "\t" }).map(String.init)
        for a in aliases where !a.contains(where: { "*?!".contains($0) }) {
          blocks.append((a, nil))
          current.append(blocks.count - 1)
        }
      case "match":
        current = []  // conditional block unsupported; ignore until next Host
      case "hostname":
        let name = value.trimmingCharacters(in: CharacterSet(charactersIn: "\""))
        for i in current where blocks[i].hostName == nil { blocks[i].hostName = name }
      default:
        continue
      }
    }

    if blocks.isEmpty { throw InventoryImportExportError.emptyDocument }

    var hosts: [ImportedHostDraft] = []
    var errors: [String] = []
    var seen = Set<String>()
    for b in blocks {
      let address = b.hostName ?? b.alias
      guard isSafeToken(b.alias), isSafeToken(address) else {
        errors.append("Host '\(b.alias)' has an invalid alias or HostName.")
        continue
      }
      guard seen.insert(b.alias.lowercased()).inserted else { continue }
      hosts.append(ImportedHostDraft(
        workspaceName: "Local", groupName: nil, displayName: b.alias,
        address: address, environment: .development))
    }

    return try computePreview(
      totalHostsInFile: blocks.count,
      workspaces: [ImportedWorkspaceDraft(name: "Local")],
      groups: [],
      hosts: hosts,
      validationErrors: errors,
      repository: repository)
  }

  private static let unsafeChars = Set("`$;&|<>\"'\\")

  private static func isSafeToken(_ s: String) -> Bool {
    !s.isEmpty && s.count <= 255 && !s.hasPrefix("-")
      && s.unicodeScalars.allSatisfy {
        $0.value > 0x20 && $0.value < 0x7f && !unsafeChars.contains(Character($0))
      }
  }
}
