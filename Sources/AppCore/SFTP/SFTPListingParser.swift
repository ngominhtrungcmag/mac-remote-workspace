import Foundation

enum SFTPListingParser {
  // shortcut: crafted newlines can imitate listing rows, switch to structured SFTP enumeration.
  static func parseListing(_ output: String, inDirectory: String) -> [SFTPFileEntry]? {
    var entries: [SFTPFileEntry] = []
    let lines = output.components(separatedBy: .newlines)

    for rawLine in lines {
      let line = rawLine
      guard !line.isEmpty else { continue }
      // Skip prompts or headers
      if line.hasPrefix("sftp>") || line.hasPrefix("Changing to:") { continue }

      // Standard Unix ls -l format:
      // [perms] [links] [owner] [group] [size] [month] [day] [time/year] [name]
      let tokens = line.split(whereSeparator: { $0.isWhitespace })
      guard tokens.count >= 9 else { return nil }

      let perms = String(tokens[0])
      // Verify permissions start with d, l, c, b, or -
      guard let firstChar = perms.first, "dlcb-ps".contains(firstChar) else { return nil }
      // OpenSSH formats unavailable SFTP link counts as "?".
      guard tokens[1] == "?" || tokens[1].allSatisfy({ $0.isASCII && $0.isNumber }) else { return nil }

      guard let (sizeIndex, size) = locateSizeAndDateTokens(in: tokens) else { return nil }
      let dateString = String(line[tokens[sizeIndex + 1].startIndex..<tokens[sizeIndex + 3].endIndex])

      // Name is everything after the date/time token (tokens[sizeIndex + 3])
      let suffix = line[tokens[sizeIndex + 3].endIndex...]
      guard let separator = suffix.first, separator.isWhitespace else { return nil }
      let rawName = String(suffix.dropFirst())
      guard !rawName.isEmpty, rawName != ".", rawName != ".." else { continue }
      guard !rawName.unicodeScalars.contains(where: { CharacterSet.controlCharacters.contains($0) }) else {
        return nil
      }

      let isDirectory = perms.hasPrefix("d")
      let isSymlink = perms.hasPrefix("l")

      let fileName: String
      let symlinkTarget: String?
      if isSymlink && rawName.contains(" -> ") {
        let parts = rawName.components(separatedBy: " -> ")
        guard parts.count == 2, !parts[0].isEmpty, !parts[1].isEmpty else { continue }
        fileName = parts[0]
        symlinkTarget = parts[1]
      } else {
        fileName = rawName
        symlinkTarget = nil
      }

      let fullPath = inDirectory == "/" ? "/\(fileName)" : "\(inDirectory)/\(fileName)"

      entries.append(
        SFTPFileEntry(
          name: fileName,
          path: fullPath,
          isDirectory: isDirectory,
          isSymlink: isSymlink,
          size: size,
          permissions: perms,
          modificationDateString: dateString,
          symlinkTarget: symlinkTarget
        )
      )
    }

    // Sort: directories first, then alphabetically
    return entries.sorted { lhs, rhs in
      if lhs.isDirectory != rhs.isDirectory {
        return lhs.isDirectory && !rhs.isDirectory
      }
      return lhs.name.localizedStandardCompare(rhs.name) == .orderedAscending
    }
  }

  private static let lsMonths: Set<String> = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun",
    "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
  ]

  // Numeric ownership from ls -lna fixes metadata positions; filenames are never scanned.
  private static func locateSizeAndDateTokens(in tokens: [Substring]) -> (index: Int, size: Int64)? {
    guard tokens.count >= 9,
          tokens[2].allSatisfy({ $0.isASCII && $0.isNumber }),
          tokens[3].allSatisfy({ $0.isASCII && $0.isNumber }),
          let size = Int64(tokens[4]), size >= 0,
          lsMonths.contains(String(tokens[5])),
          let day = Int(tokens[6]), (1...31).contains(day),
          isValidLsTimeOrYear(tokens[7]) else { return nil }
    return (4, size)
  }

  private static func isValidLsTimeOrYear(_ token: Substring) -> Bool {
    if token.count == 4, token.allSatisfy({ $0.isASCII && $0.isNumber }) {
      return true
    }
    let parts = token.split(separator: ":", omittingEmptySubsequences: false)
    guard parts.count == 2,
          parts[0].count == 2, parts[1].count == 2,
          let hour = Int(parts[0]), (0...23).contains(hour),
          let minute = Int(parts[1]), (0...59).contains(minute) else {
      return false
    }
    return true
  }

}

extension NativeSFTPClient {
  /// Parses `ls -lna` output lines into structured SFTPFileEntry objects.
  public static func parseListingOutput(_ output: String, inDirectory: String) -> [SFTPFileEntry] {
    SFTPListingParser.parseListing(output, inDirectory: inDirectory) ?? []
  }
}
