import Foundation

public enum AISFTPConfigDiffError: LocalizedError, Equatable, Sendable {
  case emptyFile
  case fileTooLarge(maxBytes: Int)
  case binaryContentUnsupported
  case invalidUTF8
  case manualExcerptRequired

  public var errorDescription: String? {
    switch self {
    case .manualExcerptRequired:
      "Select an excerpt manually. This configuration could not be parsed safely for AI."
    default: nil
    }
  }
}

public struct AISFTPConfigPayload: Sendable, Equatable {
  public let fileName: String
  public let sanitizedPrompt: String
  public let redactedContent: String
  public let hadRedactions: Bool

  public init(fileName: String, sanitizedPrompt: String, redactedContent: String, hadRedactions: Bool) {
    self.fileName = fileName
    self.sanitizedPrompt = sanitizedPrompt
    self.redactedContent = redactedContent
    self.hadRedactions = hadRedactions
  }
}

/// US-028 / SEC-T01 / SEC-T02: prepares in-memory previews without network or file writes.
public enum AISFTPConfigDiffService {
  public static let maxFileBytes = 64 * 1024

  public static func validateTextData(_ data: Data) throws -> String {
    guard !data.isEmpty else { throw AISFTPConfigDiffError.emptyFile }
    guard data.count <= maxFileBytes else { throw AISFTPConfigDiffError.fileTooLarge(maxBytes: maxFileBytes) }
    guard !data.contains(0) else { throw AISFTPConfigDiffError.binaryContentUnsupported }
    guard let text = String(data: data, encoding: .utf8) else { throw AISFTPConfigDiffError.invalidUTF8 }
    return text
  }

  public static func buildExplainPayload(fileName: String, data: Data) throws -> AISFTPConfigPayload {
    try buildPayload(fileName: fileName, data: data, instruction: "Explain this configuration file.")
  }

  public static func buildDiffPayload(fileName: String, data: Data, goal: String) throws -> AISFTPConfigPayload {
    try buildPayload(fileName: fileName, data: data,
                     instruction: "Draft the complete revised configuration for the user's goal. Return only the proposed file content.",
                     goal: goal)
  }

  private static func buildPayload(fileName: String, data: Data, instruction: String,
                                   goal: String? = nil) throws -> AISFTPConfigPayload {
    let text = try validateTextData(data)
    let redacted = try AIRedactionFilter.configuration(text, fileName: fileName)
    let redactedName = AIRedactionFilter.preview(fileName)
    let redactedGoal = goal.map(AIRedactionFilter.preview)
    var prompt = [AIPromptDefense.systemGuardrailInstruction, instruction,
                  AIPromptDefense.wrapUntrustedContext(source: "sftp-filename", content: redactedName)]
    if let redactedGoal {
      prompt.append(AIPromptDefense.wrapUntrustedContext(source: "sftp-goal", content: redactedGoal))
    }
    prompt.append(AIPromptDefense.wrapUntrustedContext(source: "sftp-file", content: redacted))
    return AISFTPConfigPayload(fileName: redactedName, sanitizedPrompt: prompt.joined(separator: "\n"),
                              redactedContent: redacted,
                              hadRedactions: redacted != text || redactedName != fileName || redactedGoal != goal)
  }

  public static func extractProposedFileContent(from rawResponse: String) -> String {
    fencedContent(in: rawResponse) ?? rawResponse
  }

  static func fencedContent(in response: String) -> String? {
    let scalars = response.unicodeScalars
    guard let start = scalars.firstIndex(where: { !CharacterSet.whitespacesAndNewlines.contains($0) }),
          response[start...].hasPrefix("```"),
          let end = scalars.lastIndex(where: { !CharacterSet.whitespacesAndNewlines.contains($0) }),
          let firstBreak = scalars[start...end].firstIndex(of: "\n") else { return nil }
    let trimmedEnd = scalars.index(after: end)
    let closingLine = scalars[..<trimmedEnd].lastIndex(of: "\n").map { scalars.index(after: $0) }
    let marker = response[start..<firstBreak].trimmingCharacters(in: .whitespacesAndNewlines)
    guard let closingLine, closingLine > firstBreak, response[closingLine..<trimmedEnd] == "```",
          marker.dropFirst(3).allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || "_-+".contains($0)) })
    else { return nil }
    return String(scalars[scalars.index(after: firstBreak)..<closingLine])
  }

  public static func computeUnifiedDiff(original: String, proposed: String, fileName: String,
                                        contextLines: Int = 3) -> String {
    guard !original.utf8.elementsEqual(proposed.utf8) else { return "" }
    let old = lines(original)
    let new = lines(proposed)
    let edits = lineEdits(old, new)
    let context = min(max(0, contextLines), edits.count)
    var hunks: [Range<Int>] = []
    for index in edits.indices where edits[index] != .equal {
      let range = max(0, index - context)..<min(edits.count, index + 1 + context)
      if let last = hunks.last, last.upperBound >= range.lowerBound {
        hunks[hunks.count - 1] = last.lowerBound..<range.upperBound
      } else {
        hunks.append(range)
      }
    }

    let safeName = safeFileName(fileName)
    var result = "--- a/\(safeName)\n+++ b/\(safeName)\n"
    var oldIndex = 0
    var newIndex = 0
    var previousEnd = 0
    for hunk in hunks {
      oldIndex += hunk.lowerBound - previousEnd
      newIndex += hunk.lowerBound - previousEnd
      let oldCount = edits[hunk].count(where: { $0 != .insert })
      let newCount = edits[hunk].count(where: { $0 != .remove })
      let oldStart = oldIndex + (oldCount == 0 ? 0 : 1)
      let newStart = newIndex + (newCount == 0 ? 0 : 1)
      result += "@@ -\(oldStart),\(oldCount) +\(newStart),\(newCount) @@\n"
      for edit in edits[hunk] {
        let line = edit == .insert ? new[newIndex] : old[oldIndex]
        if edit != .insert { oldIndex += 1 }
        if edit != .remove { newIndex += 1 }
        result += edit.rawValue + line
        if line.utf8.last != 10 {
          result += "\n\\ No newline at end of file\n"
        }
      }
      previousEnd = hunk.upperBound
    }
    return result
  }

  private static func safeFileName(_ name: String) -> String {
    let basename = AIRedactionFilter.preview(name).split(separator: "/").last ?? ""
    let safe = String(basename.unicodeScalars.map {
      CharacterSet.controlCharacters.contains($0) || CharacterSet.newlines.contains($0) || $0 == "\\" ? "_" : Character($0)
    })
    return safe.isEmpty || safe == "." || safe == ".." ? "config" : safe
  }

  private static func lines(_ text: String) -> [String] {
    var result: [String] = []
    var start = text.utf8.startIndex
    for end in text.utf8.indices where text.utf8[end] == 10 {
      let next = text.utf8.index(after: end)
      result.append(String(decoding: text.utf8[start..<next], as: UTF8.self))
      start = next
    }
    if start != text.utf8.endIndex {
      result.append(String(decoding: text.utf8[start...], as: UTF8.self))
    }
    return result
  }

  private enum Edit: String {
    case equal = " ", remove = "-", insert = "+"
  }

  private static func lineEdits(_ old: [String], _ new: [String]) -> [Edit] {
    let prefix = zip(old, new).prefix { $0.utf8.elementsEqual($1.utf8) }.count
    let suffix = zip(old.dropFirst(prefix).reversed(), new.dropFirst(prefix).reversed())
      .prefix { $0.utf8.elementsEqual($1.utf8) }.count
    let a = old[prefix..<(old.count - suffix)].map { Data($0.utf8) }
    let b = new[prefix..<(new.count - suffix)].map { Data($0.utf8) }
    var edits = Array(repeating: Edit.equal, count: prefix)
    let columns = b.count + 1
    // shortcut: use a whole replacement beyond the matrix budget, upgrade to a faster diff for large rewrites.
    if a.isEmpty || b.isEmpty || a.count + 1 > 4_000_000 / columns {
      edits += Array(repeating: .remove, count: a.count)
      edits += Array(repeating: .insert, count: b.count)
    } else {
      var lengths = Array(repeating: UInt32(0), count: (a.count + 1) * columns)
      for i in a.indices.reversed() {
        for j in b.indices.reversed() {
          let cell = i * columns + j
          lengths[cell] = a[i] == b[j] ? 1 + lengths[cell + columns + 1]
            : max(lengths[cell + columns], lengths[cell + 1])
        }
      }
      var i = 0
      var j = 0
      while i < a.count || j < b.count {
        let cell = i * columns + j
        if i < a.count, j < b.count, a[i] == b[j] {
          edits.append(.equal)
          i += 1
          j += 1
        } else if j == b.count || (i < a.count && lengths[cell + columns] >= lengths[cell + 1]) {
          edits.append(.remove)
          i += 1
        } else {
          edits.append(.insert)
          j += 1
        }
      }
    }
    edits += Array(repeating: .equal, count: suffix)
    return edits
  }
}
