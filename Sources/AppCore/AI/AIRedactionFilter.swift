import Foundation

public enum AIRedactionFilter {
  private static let pem = #"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----.*?(?:-----END [A-Z0-9 ]*PRIVATE KEY-----|$)"#

  private static let patterns: [(NSRegularExpression, String)] = [
    (pem, "[REDACTED]"),
    (#"(?i)("(?:[\w-]*[-_])?(?:auth|identitytoken|registrytoken|password|passwd|pwd|token|secret|api[-_]?key|client[-_]?secret|private[-_]?key|authorization|cookie|credential|passphrase|access[-_]?key|client[-_]key[-_]data|client[-_]certificate[-_]data)"\s*:\s*)"(?:\\.|[^"\\\r\n])*""#, #"$1"[REDACTED]""#),
    (###"(?i)((?:--)?(?<![\w-])(?:[\w-]*[-_])?(?:api[-_]?key|client[-_]secret|secret[-_]key|access[-_]token|refresh[-_]token|auth[-_]token|private[-_]key|password|passwd|pwd|passphrase|token|secret|aws_secret_access_key|aws_session_token|aws_access_key_id|auth|identitytoken|registrytoken|authorization|cookie|credential|access[-_]key|client[-_]key[-_]data|client[-_]certificate[-_]data)\b(?!["'])[^\S\r\n]*[:=][^\S\r\n]*)(?:"""[\s\S]*?"""|'''[\s\S]*?'''|"(?:\\.|[^"\\\n])*"|'(?:\\.|[^'\\\n])*'|(?:Basic|Bearer)[^\S\r\n]+[^\s,;]+|[^\s,;]+)"###, "$1[REDACTED]"),
    (#"(?i)\b(?:Basic|Bearer)[^\S\r\n]+[^\s\"']+"#, "[REDACTED]"),
    (#"[a-zA-Z][a-zA-Z0-9+.-]*://[^\s/@]+:[^\s@]*@"#, "[REDACTED]"),
    (#"(?i)(?:--)?\b(?:password|passwd|passphrase|token|secret|aws_secret_access_key|aws_session_token|aws_access_key_id)\b["']?[^\S\r\n]+(?:"[^"]*"|'[^']*'|[^\s:=,;&"'][^\s,;&]*)"#, "[REDACTED]"),
    (#"(?i)\b(?:machine|default)\b[^\r\n]*\blogin[ \t]+(?:"[^"]*"|'[^']*'|[^\s]+)"#, "[REDACTED]"),
    (#"(?i)(?<=^|\n)[ \t]*login[ \t]+(?:"[^"]*"|'[^']*'|[^\s]+)"#, "[REDACTED]"),
    (#"(?<![\w-])(?:ghp_[A-Za-z0-9]+|github_pat_[A-Za-z0-9_]+|sk-[A-Za-z0-9_-]+|xox[baprs]-[A-Za-z0-9-]+|AIza[A-Za-z0-9_-]{35}|eyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]*)"#, "[REDACTED]"),
    (#"\b(?:AKIA|ASIA)[A-Z0-9]{16}\b"#, "[REDACTED]"),
  ].map { (try! NSRegularExpression(pattern: $0.0), $0.1) }

  private static let redacted = "[REDACTED]"
  private static let sensitiveKey = try! NSRegularExpression(
    pattern: #"(?i)(?:^|[-_])(?:auth|identitytoken|registrytoken|password|passwd|pwd|token|secret|secret[-_]?key|api[-_]?key|private[-_]?key|authorization|cookie|credentials?|passphrase|access[-_]?key|access[-_]?key[-_]id|client[-_]key[-_]data|client[-_]certificate[-_]data)$"#)

  private static let normalizedSensitiveKeys: Set<String> = [
    "auth", "password", "passwd", "pwd", "passphrase", "secret", "token", "credential", "credentials",
    "authorization", "cookie", "clientsecret", "accesstoken", "refreshtoken", "authtoken",
    "sessiontoken", "identitytoken", "registrytoken", "privatekey", "secretkey", "apikey",
    "accesskey", "accesskeyid", "awsaccesskeyid", "awssecretaccesskey", "awssessiontoken",
    "clientkeydata", "clientcertificatedata",
  ]

  private static func isSensitive(_ key: String) -> Bool {
    let normalized = key.lowercased().filter { !$0.isWhitespace && $0 != "_" && $0 != "-" }
    return normalizedSensitiveKeys.contains(normalized) ||
      sensitiveKey.firstMatch(in: key, range: NSRange(key.startIndex..., in: key)) != nil
  }

  /// The exact sanitized payload can be shown before sending; never retains the original.
  public static func preview(_ payload: String) -> String {
    redactPrompt(payload, blockMalformedJSON: false)
  }

  static func cloudPreview(_ payload: String) -> String {
    redactPrompt(payload, blockMalformedJSON: true)
  }

  private static func redactPrompt(_ rawPayload: String, blockMalformedJSON: Bool) -> String {
    let withoutPEM = patterns[0].0.stringByReplacingMatches(in: rawPayload,
      range: NSRange(rawPayload.startIndex..., in: rawPayload), withTemplate: redacted)
    var documents: [String] = []
    let marker = "MRWJSON" + UUID().uuidString.replacingOccurrences(of: "-", with: "")
    let markers = try! NSRegularExpression(pattern: "[{\\[]\(marker)X([0-9]+)X[}\\]]")

    var text = replaceJSONSpans(in: withoutPEM) { span, balanced in
      guard balanced, let safe = redactJSON(String(span)) else { return nil }
      let token = "\(marker)X\(documents.count)X"
      documents.append(safe)
      return span.first == "{" ? "{\(token)}" : "[\(token)]"
    }

    text = redactJSONFragments(text)
    if blockMalformedJSON {
      text = replaceJSONSpans(in: text) { span, _ in
        isStructuredJSON(span) ? redacted : nil
      }
    }

    // Preserve YAML context across JSON values so credential assignments redact the whole value.
    let sanitized = redactPromptText(text)
    guard !documents.isEmpty else { return sanitized }
    var result = ""
    var cursor = sanitized.startIndex
    for match in markers.matches(in: sanitized, range: NSRange(sanitized.startIndex..., in: sanitized)) {
      guard let range = Range(match.range, in: sanitized),
            let number = Range(match.range(at: 1), in: sanitized),
            let document = Int(sanitized[number]), documents.indices.contains(document) else { continue }
      result += sanitized[cursor..<range.lowerBound]
      result += documents[document]
      cursor = range.upperBound
    }
    return result + sanitized[cursor...]
  }

  private static func isStructuredJSON(_ span: Substring) -> Bool {
    (span.contains(":") && (span.first == "{" || span.contains("\""))) ||
      (span.first == "[" && (span.dropFirst().drop(while: \.isWhitespace).first == "{" || span.contains("\"")))
  }

  private static func replaceJSONSpans(in payload: String, replace: (Substring, Bool) -> String?) -> String {
    let source = payload.unicodeScalars
    var text = ""
    var cursor = source.startIndex
    var index = cursor
    while index < source.endIndex {
      let open = index
      let opener = source[index]
      source.formIndex(after: &index)
      guard opener == "{" || opener == "[" else { continue }

      var end = index
      var stack: [Unicode.Scalar] = [opener == "{" ? "}" : "]"]
      var quoted = false
      var escaped = false
      while end < source.endIndex && !stack.isEmpty {
        let character = source[end]
        if escaped { escaped = false }
        else if quoted && character == "\\" { escaped = true }
        else if character == "\"" { quoted.toggle() }
        else if !quoted {
          if character == "{" { stack.append("}") }
          else if character == "[" { stack.append("]") }
          else if character == stack.last { stack.removeLast() }
        }
        source.formIndex(after: &end)
      }

      let span = payload[open..<end]
      let balanced = stack.isEmpty
      if let safe = replace(span, balanced) {
        text.unicodeScalars.append(contentsOf: source[cursor..<open])
        text += safe
        cursor = end
        index = end
      } else if isStructuredJSON(span) {
        // Keep children in their parent’s context for fragment redaction.
        index = end
      }
    }
    text.unicodeScalars.append(contentsOf: source[cursor...])
    return text
  }

  private static func redactPromptText(_ text: String) -> String {
    redactText(redactYAML(text, excerpt: true) ?? text, redactFragments: false)
  }

  static func configuration(_ text: String, fileName: String) throws -> String {
    let path = fileName.lowercased()
    let name = path.split(separator: "/").last ?? ""
    let ext = name.split(separator: ".").last ?? ""
    let result: String?
    switch true {
    case ext == "json" || name == ".dockercfg": result = redactJSON(text)
    case ext == "yaml" || ext == "yml" || name.contains("kubeconfig") || path.hasSuffix(".kube/config"):
      result = looksLikeJSON(text) ? redactJSON(text) : redactYAML(text)
    case ext == "toml": result = redactAssignments(text, format: .toml)
    case ext == "ini": result = redactAssignments(text, format: .ini)
    case ext == "env" || name.hasPrefix(".env."): result = redactAssignments(text, format: .env)
    case looksLikeJSON(text): result = redactJSON(text)
    case text.range(of: #"(?m)^[ \t]*(?:apiVersion|kind|client-key-data|client-certificate-data)[ \t]*:"#,
                     options: .regularExpression) != nil: result = redactYAML(text)
    default: return preview(text)
    }
    guard let result, !text.unicodeScalars.contains(where: { $0.value < 32 && !"\t\r\n".unicodeScalars.contains($0) }) else { throw AISFTPConfigDiffError.manualExcerptRequired }
    return result
  }

  private static func looksLikeJSON(_ text: String) -> Bool {
    let trimmed = text.drop(while: { $0.isWhitespace || $0 == "\u{FEFF}" })
    if trimmed.hasPrefix("{") { return true }
    guard trimmed.hasPrefix("[") else { return false }
    let first = trimmed.dropFirst().drop(while: \.isWhitespace)
    return first.isEmpty || first.hasPrefix("true") || first.hasPrefix("false") || first.hasPrefix("null") ||
      first.first.map { "{[\"-0123456789]".contains($0) } == true
  }

  private static let jsonToken = try! NSRegularExpression(
    pattern: #""(?:\\.|[^"\\])*"(?:(\s*:))?|(,(?=\s*[}\]]))"#)

  private static func redactJSON(_ text: String) -> String? {
    guard let parsed = try? JSONSerialization.jsonObject(with: Data(text.utf8)),
          JSONSerialization.isValidJSONObject(parsed) else { return nil }
    let tokens = jsonToken.matches(in: text, range: NSRange(text.startIndex..., in: text))
    guard !tokens.contains(where: { $0.range(at: 2).location != NSNotFound }) else { return nil }
    var changed = false
    var keyCount = 0
    func redact(_ value: Any, insideExec: Bool = false) -> Any {
      if let object = value as? [String: Any] {
        keyCount += object.count
        let isSecret = (object["kind"] as? String) == "Secret"
        let sensitiveName = (object["name"] as? String).map(isSensitive) == true
        return object.reduce(into: [String: Any]()) { result, pair in
          let (key, child) = pair
          let sanitizedChild = redact(child, insideExec: insideExec || key == "exec")
          if isSensitive(key) || (isSecret && ["data", "stringData"].contains(key)) ||
              (insideExec && key == "env") || (sensitiveName && ["value", "val"].contains(key)) {
            changed = changed || (child as? String) != redacted
            result[key] = redacted
          } else {
            let safeKey = redactText(key)
            result[safeKey] = sanitizedChild
            changed = changed || safeKey != key
          }
        }
      }
      if let array = value as? [Any] { return array.map { redact($0, insideExec: insideExec) } }
      if let string = value as? String {
        let safe = redactText(string)
        changed = changed || safe != string
        return safe
      }
      return value
    }
    let sanitized = redact(parsed)
    // Foundation collapses duplicate keys. Reject the ambiguity before using the original or parsed values.
    guard tokens.count(where: { $0.range(at: 1).location != NSNotFound }) == keyCount else { return nil }
    guard changed else { return text }
    guard let data = try? JSONSerialization.data(withJSONObject: sanitized, options: [.sortedKeys, .withoutEscapingSlashes])
    else { return nil }
    return String(decoding: data, as: UTF8.self)
  }

  private static func redactJSONFragments(_ payload: String) -> String {
    let source = payload.unicodeScalars
    var index = source.startIndex
    var structures: [(closingDelimiter: Unicode.Scalar, start: String.Index, key: String)] = []
    var foundSensitiveName = false
    var hasSecretKind = false
    var hasExecKey = false
    var secretDataValues: [Range<String.Index>] = []
    var execEnvValues: [Range<String.Index>] = []
    var siblingValues: [Range<String.Index>] = []
    var replacements: [Range<String.Index>] = []
    let decoder = JSONDecoder()

    func recordValue(_ value: Range<String.Index>, for key: String) {
      if key == "value" || key == "val" {
        siblingValues.append(value)
      } else if key == "data" || key == "stringData" {
        secretDataValues.append(value)
      } else if key == "env" {
        execEnvValues.append(value)
      } else if isSensitive(key) {
        replacements.append(value)
      }
    }

    func skipWhitespace() {
      while index < source.endIndex && source[index].properties.isWhitespace {
        source.formIndex(after: &index)
      }
    }

    func scanString() -> Range<String.Index> {
      let start = index
      source.formIndex(after: &index)
      while index < source.endIndex {
        let character = source[index]
        source.formIndex(after: &index)
        if character == "\"" { break }
        if character == "\\" && index < source.endIndex { source.formIndex(after: &index) }
      }
      return start..<index
    }

    func decode(_ range: Range<String.Index>) -> String? {
      try? decoder.decode(String.self, from: Data(String(source[range]).utf8))
    }

    while index < source.endIndex {
      switch source[index] {
      case "{", "[":
        structures.append((source[index] == "{" ? "}" : "]", index, ""))
      case "}", "]":
        let delimiter = source[index]
        source.formIndex(after: &index)
        if let structure = structures.last, structure.closingDelimiter == delimiter {
          structures.removeLast()
          recordValue(structure.start..<index, for: structure.key)
        }
        continue
      case "\"":
        let keyRange = scanString()
        skipWhitespace()
        guard index < source.endIndex, source[index] == ":", let key = decode(keyRange) else { continue }
        if key == "exec" { hasExecKey = true }
        source.formIndex(after: &index)
        skipWhitespace()
        guard index < source.endIndex else { break }
        let start = index
        if source[index] == "{" || source[index] == "[" {
          structures.append((source[index] == "{" ? "}" : "]", start, key))
          source.formIndex(after: &index)
          continue
        }
        if source[index] == "\"" {
          _ = scanString()
        } else {
          while index < source.endIndex, !source[index].properties.isWhitespace,
                !",{}[]\"".unicodeScalars.contains(source[index]) {
            source.formIndex(after: &index)
          }
        }
        guard start < index else { continue }
        let value = start..<index
        if key == "name", source[start] == "\"", decode(value).map(isSensitive) == true {
          foundSensitiveName = true
        } else if key == "kind", source[start] == "\"", decode(value) == "Secret" {
          hasSecretKind = true
        } else {
          recordValue(value, for: key)
        }
        continue
      default:
        break
      }
      if index < source.endIndex { source.formIndex(after: &index) }
    }
    for structure in structures { recordValue(structure.start..<index, for: structure.key) }
    if foundSensitiveName { replacements += siblingValues }
    if hasSecretKind { replacements += secretDataValues }
    if hasExecKey { replacements += execEnvValues }
    guard !replacements.isEmpty else { return payload }

    var text = ""
    var cursor = source.startIndex
    for value in replacements.sorted(by: { $0.lowerBound < $1.lowerBound }) {
      // Redacting a whole value also covers any sensitive fields inside it.
      guard value.lowerBound >= cursor else { continue }
      text.unicodeScalars.append(contentsOf: source[cursor..<value.lowerBound])
      text += source[value.lowerBound] == "\"" ? "\"\(redacted)\"" : redacted
      cursor = value.upperBound
    }
    text.unicodeScalars.append(contentsOf: source[cursor...])
    return text
  }

  private static func redactText(_ payload: String, redactFragments: Bool = true) -> String {
    let text = redactFragments ? redactJSONFragments(payload) : payload
    return patterns.reduce(text) { text, pattern in
      pattern.0.stringByReplacingMatches(in: text, range: NSRange(text.startIndex..., in: text), withTemplate: pattern.1)
    }
  }

  private enum AssignmentFormat { case toml, ini, env }

  // shortcut: accept scalar assignments and simple tables; use full parsers if automatic previews need more syntax.
  private static func redactAssignments(_ text: String, format: AssignmentFormat) -> String? {
    let tomlKey = #"(?:[\w-]+|"[\w-]+"|'[\w-]+')"#
    let dotted = tomlKey + #"(?:[ \t]*\.[ \t]*"# + tomlKey + ")*"
    let key = format == .toml ? dotted : (format == .env ? #"[A-Za-z_][A-Za-z0-9_]*"# : #"[\w.-]+"#)
    let prefix = format == .env ? #"(?:export[ \t]+)?"# : ""
    let separator = format == .ini ? "[:=]" : "="
    let indent = format == .ini ? "" : #"[ \t]*"#
    let comment = format == .ini ? "[#;]" : "#"
    let escape = #"\\(?:[btnfr"\\]|u[0-9A-Fa-f]{4}|U[0-9A-Fa-f]{8})"#
    let quoted = format == .toml
      ? #""(?:"# + escape + #"|[^"\\\r\n])*"|'[^'\r\n]*'"#
      : #""(?:\\[^\r\n]|[^"\\\r\n])*"|'[^'\r\n]*'"#
    let multiline = ####""""(?:"#### + escape +
      ####"|\\[ \t]*\r?\n[ \t\r\n]*|(?!""")[^\\])*"""|'''(?:(?!''')[\s\S])*'''"####
    let scalar = format == .toml
      ? multiline + "|" + quoted + #"|true|false|[+-]?(?:(?:0|[1-9](?:_?[0-9])*)(?:\.[0-9](?:_?[0-9])*)?(?:[eE][+-]?[0-9](?:_?[0-9])*)?|inf|nan)"#
      : quoted + #"|[^"'\\\r\n]*"#
    let assignment = try! NSRegularExpression(
      pattern: "(" + indent + prefix + "(" + key + ")[ \\t]*" + separator + "[ \\t]*)(" + scalar +
        #")[ \t]*(?:"# + comment + #"[^\r\n]*)?(?=\r?$|\r?\n)"#)
    let table = format == .toml ? "\\[" + dotted + "\\]" : #"\[[^\[\]\r\n]+\]"#
    var remaining = text[...]
    var result = ""
    var sensitiveTable = false
    var tomlTablePrefix = ""
    var seenTOMLKeys = Set<String>()
    var explicitTOMLTables = Set<String>()
    func canonicalTOMLPath(_ path: Substring) -> String {
      path.filter { !$0.isWhitespace && $0 != "\"" && $0 != "'" }.precomposedStringWithCanonicalMapping
    }
    while !remaining.isEmpty {
      let line = remaining.prefix(while: { !$0.isNewline })
      let trimmed = line.trimmingCharacters(in: .whitespaces)
      if format != .env,
         let tableRange = trimmed.range(of: "^" + table + #"(?=[ \t]*(?:"# + comment + #"|$))"#,
                                        options: .regularExpression) {
        let tableKey = trimmed[tableRange].dropFirst().dropLast()
        sensitiveTable = hasSensitiveSegment(tableKey)
        if format == .toml {
          tomlTablePrefix = canonicalTOMLPath(tableKey) + "."
          guard explicitTOMLTables.insert(tomlTablePrefix).inserted else { return nil }
        }
        result += redactText(String(line))
        remaining = remaining.dropFirst(line.count)
      } else if trimmed.isEmpty || trimmed.hasPrefix("#") || (format == .ini && trimmed.hasPrefix(";")) {
        result += redactText(String(line))
        remaining = remaining.dropFirst(line.count)
      } else {
        guard let match = assignment.firstMatch(in: text,
          options: [.anchored, .withTransparentBounds], range: NSRange(remaining.startIndex..., in: text)),
          let whole = Range(match.range, in: text), let prefixRange = Range(match.range(at: 1), in: text),
          let keyRange = Range(match.range(at: 2), in: text),
          let valueRange = Range(match.range(at: 3), in: text) else { return nil }
        if format == .toml {
          let path = tomlTablePrefix + canonicalTOMLPath(text[keyRange]) + "."
          guard seenTOMLKeys.insert(path).inserted else { return nil }
        }
        if sensitiveTable || hasSensitiveSegment(text[keyRange]) {
          result += String(text[prefixRange]) + redacted
        } else {
          // Escape sequences in quoted values can conceal credential prefixes.
          guard !text[valueRange].contains("\\") else { return nil }
          result += redactText(String(text[whole]))
        }
        remaining = text[whole.upperBound...]
      }
      if let newline = remaining.first, newline.isNewline {
        result.append(newline)
        remaining = remaining.dropFirst()
      }
    }
    guard seenTOMLKeys.isDisjoint(with: explicitTOMLTables) else { return nil }
    // The trailing dot keeps each path adjacent to its descendants, which imply table prefixes.
    let tomlPaths = seenTOMLKeys.union(explicitTOMLTables).sorted()
    for (path, next) in zip(tomlPaths, tomlPaths.dropFirst()) {
      if seenTOMLKeys.contains(path), next.unicodeScalars.starts(with: path.unicodeScalars) { return nil }
    }
    return result
  }

  private static func hasSensitiveSegment(_ key: Substring) -> Bool {
    key.split(separator: ".").contains {
      isSensitive($0.trimmingCharacters(in: CharacterSet(charactersIn: " \t\"'")))
    }
  }

  private static let yamlEntry = try! NSRegularExpression(
    pattern: #"^([ ]*)(-[ ]+)?([\w./-]+|~|"[\w./~-]+"|'[\w./~-]+'):(?:[ ]+|$)(.*)$"#)
  private static let yamlScalar = try! NSRegularExpression(
    pattern: #"^(?:[|>][+-]?|\[\]|\{\}|"(?:\\[^\r\n]|[^"\\])*"|'(?:''|[^'])*'|[^!&*"'\[\]{}>|%@`?,#: \t-](?:[^:#\t]|:(?! |$)|(?<! )#)*|-\d(?:[^:#\t]|:(?! |$)|(?<! )#)*)?(?: +#.*)?$|^#.*$"#)

  private enum YAMLMappingKey: Hashable {
    case string(String)
    case boolean(Bool)
    case null
  }

  private static let yamlName = try! NSRegularExpression(
    pattern: #"^("(?:(?:\\.)|[^"\\])*"|'(?:''|[^'])*'|[^ #]+)(?: +#.*)? *$"#)

  private struct YAMLMapping {
    let indent: Int
    var keys: Set<YAMLMappingKey> = []
    var sensitiveName = false
    var values: [(index: Int, replacement: String, allowsSequence: Bool)] = []
  }

  // shortcut: accept block mappings, mapping sequences and block scalars; reject YAML features that can relocate values.
  private static func redactYAML(_ text: String, excerpt: Bool = false) -> String? {
    let lines = text.components(separatedBy: "\n")
    var output: [String?] = []
    var parents: [Int] = []
    var ancestors: [(indent: Int, key: String)] = []
    var mappings: [YAMLMapping] = []
    var previous: (indent: Int, keyIndent: Int, hasChildren: Bool)?
    var block: (indent: Int, redact: Bool)?
    var hidden: (indent: Int, allowsSequence: Bool)?
    for raw in lines {
      let line = raw.hasSuffix("\r") ? String(raw.dropLast()) : raw
      let indent = line.prefix(while: { $0 == " " }).count
      if line.dropFirst(indent).isEmpty {
        if excerpt || (hidden == nil && block?.redact != true) { output.append(line) }
        continue
      }
      if let scalar = block, indent > scalar.indent {
        if !scalar.redact { output.append(excerpt ? line : redactText(line)) }
        continue
      }
      block = nil
      if line.dropFirst(indent).hasPrefix("#") {
        if hidden == nil { output.append(excerpt ? line : redactText(line)) }
        continue
      }
      if line == "---" {
        parents.removeAll()
        mappings.removeAll()
        ancestors.removeAll()
        previous = nil
        hidden = nil
        output.append(line)
        continue
      }
      let range = NSRange(line.startIndex..., in: line)
      guard let entry = yamlEntry.firstMatch(in: line, range: range),
            let keyRange = Range(entry.range(at: 3), in: line),
            let valueRange = Range(entry.range(at: 4), in: line) else {
        guard excerpt else { return nil }
        if let parent = hidden, indent > parent.indent || (indent == parent.indent && parent.allowsSequence &&
            line.dropFirst(indent).hasPrefix("- ")) { continue }
        parents.removeAll()
        mappings.removeAll()
        ancestors.removeAll()
        previous = nil
        hidden = nil
        output.append(excerpt ? line : redactText(line))
        continue
      }
      let sequence = entry.range(at: 2).location != NSNotFound
      let rawKey = line[keyRange]
      let key = rawKey.trimmingCharacters(in: CharacterSet(charactersIn: "\"'"))
      let mappingKey: YAMLMappingKey
      switch rawKey {
      case "true", "True", "TRUE": mappingKey = .boolean(true)
      case "false", "False", "FALSE": mappingKey = .boolean(false)
      case "null", "Null", "NULL", "~": mappingKey = .null
      default: mappingKey = .string(key)
      }
      let keyIndent = line.distance(from: line.startIndex, to: keyRange.lowerBound)
      let value = String(line[valueRange])
      let valueSpan = NSRange(value.startIndex..., in: value)
      guard excerpt || value == redacted ||
          yamlScalar.firstMatch(in: value, range: valueSpan)?.range == valueSpan else { return nil }

      if !excerpt, let previous, indent > previous.indent {
        guard indent >= previous.keyIndent, indent == previous.keyIndent || previous.hasChildren else { return nil }
        parents.append(previous.indent)
        if previous.keyIndent > previous.indent && indent > previous.keyIndent {
          parents.append(previous.keyIndent)
        }
      } else if !excerpt, let previous, indent < previous.indent {
        guard parents.contains(indent) else { return nil }
        parents.removeAll { $0 >= indent }
      } else if !excerpt && previous == nil && indent != 0 { return nil }

      // A new list item starts a fresh mapping below the dash, even without an outdent.
      let scopeIndent = sequence ? indent : keyIndent
      while let mapping = mappings.last, mapping.indent > scopeIndent {
        mappings.removeLast()
      }
      if mappings.last?.indent != keyIndent {
        mappings.append(YAMLMapping(indent: keyIndent))
      }
      let mapping = mappings.count - 1
      let uniqueKey = mappings[mapping].keys.insert(mappingKey).inserted
      guard excerpt || uniqueKey else { return nil }

      let hasChildren = value.isEmpty || value.hasPrefix("#")
      previous = (indent, keyIndent, hasChildren)

      if let parent = hidden, indent < parent.indent ||
          (indent == parent.indent && !(parent.allowsSequence && sequence)) {
        hidden = nil
      }
      while let ancestor = ancestors.last, ancestor.indent > indent ||
          (ancestor.indent == indent && !sequence) {
        ancestors.removeLast()
      }
      let execEnvironment = key == "env" && ancestors.contains { $0.key == "exec" }
      if hasChildren { ancestors.append((keyIndent, key)) }

      let isValue = key == "value" || key == "val"
      let replacement = String(line[..<valueRange.lowerBound]) + (value.isEmpty ? " " : "") + redacted
      if hidden == nil && key == "name" {
        let nameRange = yamlName.firstMatch(in: value, range: valueSpan)
          .flatMap { Range($0.range(at: 1), in: value) }
        let name = nameRange.map { String(value[$0]) } ?? ""
        let unquoted = name.hasPrefix("\"")
          ? (try? JSONDecoder().decode(String.self, from: Data(name.utf8)))
          : name.trimmingCharacters(in: CharacterSet(charactersIn: "'"))
        if unquoted.map(isSensitive) == true || unquoted == nil || name.isEmpty {
          mappings[mapping].sensitiveName = true
          for prior in mappings[mapping].values.reversed() {
            output[prior.index] = prior.replacement
            for index in (prior.index + 1)..<output.count {
              guard let child = output[index], !child.isEmpty else { continue }
              let prefix = child.prefix(while: { $0 == " " }).count
              guard prefix > keyIndent ||
                (prior.allowsSequence && prefix == keyIndent && child.dropFirst(prefix).hasPrefix("- ")) else { break }
              output[index] = nil
            }
          }
          mappings[mapping].values.removeAll()
        }
      }
      let sensitive = isSensitive(key) || ["data", "stringData"].contains(key) || execEnvironment ||
        (isValue && mappings[mapping].sensitiveName)
      if value.hasPrefix("|") || value.hasPrefix(">") {
        block = (keyIndent, sensitive || hidden != nil)
      }
      if hidden != nil { continue }
      if sensitive {
        output.append(replacement)
        hidden = (keyIndent, hasChildren)
      } else {
        guard excerpt || !value.hasPrefix("\"") || !value.contains("\\") else { return nil }
        if isValue { mappings[mapping].values.append((output.count, replacement, hasChildren)) }
        output.append(excerpt ? line : redactText(line))
      }
    }
    return previous == nil && !excerpt ? nil : output.compactMap { $0 }.joined(separator: "\n")
  }
}
