import CoreGraphics
import Foundation

public struct RdpOCRTextObservation: Sendable, Equatable {
  public let text: String
  public let boundingBox: CGRect
  public let confidence: Float

  public init(text: String, boundingBox: CGRect, confidence: Float) {
    self.text = text
    self.boundingBox = boundingBox
    self.confidence = confidence
  }
}

public struct RdpScreenTable: Sendable, Equatable, Codable {
  public let id: Int
  public let headers: [String]
  public let rows: [[String]]
  public var rowCount: Int { rows.count }
  public var columnCount: Int { headers.count }

  public init(id: Int, headers: [String], rows: [[String]]) {
    self.id = id
    self.headers = headers
    self.rows = rows
  }

  public func toMarkdown(maxRows: Int? = nil) -> String {
    guard !headers.isEmpty else { return "" }
    func line(_ cells: [String]) -> String {
      let escaped = headers.indices.map { index in
        (cells.indices.contains(index) ? cells[index] : "")
          .replacingOccurrences(of: "\\", with: "\\\\")
          .replacingOccurrences(of: "|", with: "\\|")
          .components(separatedBy: .newlines).joined(separator: " ")
      }
      return "| " + escaped.joined(separator: " | ") + " |"
    }
    let separator = line(Array(repeating: "---", count: columnCount))
    return ([line(headers), separator] + rows.prefix(max(0, maxRows ?? rowCount)).map(line)).joined(separator: "\n")
  }

  public func toCSV() -> String {
    ([headers] + rows).map { cells in
      headers.indices.map { index in
        Self.csvCell(cells.indices.contains(index) ? cells[index] : "")
      }.joined(separator: ",")
    }.joined(separator: "\r\n")
  }

  public static func csvCell(_ value: String) -> String {
    let scalars = value.unicodeScalars
    let formulaPrefixes = "=+-@＝＋－＠".unicodeScalars
    let leadingControls = "\t\r\n".unicodeScalars
    let ignored = CharacterSet.whitespacesAndNewlines.union(.controlCharacters)
    let firstContent = scalars.drop(while: { ignored.contains($0) }).first
    let firstAfterSpaces = scalars.drop(while: { $0 == " " }).first
    let needsPrefix = firstAfterSpaces.map { leadingControls.contains($0) } == true
      || firstContent.map { formulaPrefixes.contains($0) } == true
    let safe = needsPrefix ? "'" + value : value
    guard safe.rangeOfCharacter(from: CharacterSet(charactersIn: ",\"\r\n")) != nil else { return safe }
    return "\"" + safe.replacingOccurrences(of: "\"", with: "\"\"") + "\""
  }
}

public struct RdpScreenDocument: Sendable, Equatable, Codable {
  public let tables: [RdpScreenTable]
  public let paragraphs: [String]
  public let plainText: String
  public let regionOfInterest: CGRect?
  public let wasTruncated: Bool
  public let hadRedactions: Bool
  public let hadPIIMasking: Bool
  public let lineCount: Int

  public init(tables: [RdpScreenTable], paragraphs: [String], plainText: String, regionOfInterest: CGRect?,
              wasTruncated: Bool, hadRedactions: Bool, hadPIIMasking: Bool, lineCount: Int) {
    self.tables = tables
    self.paragraphs = paragraphs
    self.plainText = plainText
    self.regionOfInterest = regionOfInterest
    self.wasTruncated = wasTruncated
    self.hadRedactions = hadRedactions
    self.hadPIIMasking = hadPIIMasking
    self.lineCount = lineCount
  }

  public func compactSummary(maxCharacters: Int) -> String {
    guard maxCharacters > 0 else { return "" }
    let metadata = "\(lineCount) lines, \(tables.count) tables"
      + (wasTruncated ? ", truncated" : "")
      + (hadRedactions ? ", secrets redacted" : "")
      + (hadPIIMasking ? ", PII masked in text (best effort)" : "")
    let tableSummaries = tables.map {
      "Table \($0.id): \($0.rowCount) rows, \($0.columnCount) columns (\($0.headers.joined(separator: ", ")))"
    }
    return String(([metadata] + tableSummaries + [plainText]).joined(separator: "\n").prefix(maxCharacters))
  }
}

public struct RdpScreenTableQuery: Sendable, Equatable {
  public let tableIndex: Int?
  public let column: String?
  public let contains: String?
  public let equals: String?
  public let limit: Int

  public init(tableIndex: Int? = nil, column: String? = nil, contains: String? = nil,
              equals: String? = nil, limit: Int = 25) {
    self.tableIndex = tableIndex
    self.column = column
    self.contains = contains
    self.equals = equals
    self.limit = min(100, max(1, limit))
  }
}

public struct RdpScreenTableQueryResult: Sendable, Equatable, Codable {
  public let tableIndex: Int
  public let headers: [String]
  public let totalRowsScanned: Int
  public let matchCount: Int
  public let matchedRows: [[String]]
  public let wasCapped: Bool

  public func formattedSummary() -> String {
    let count = "Table \(tableIndex): \(matchCount) of \(totalRowsScanned) rows matched"
      + (wasCapped ? " (showing \(matchedRows.count))" : "")
    guard !matchedRows.isEmpty else { return count }
    return count + "\n\n" + RdpScreenTable(id: tableIndex, headers: headers, rows: matchedRows).toMarkdown()
  }
}

public enum RdpScreenLayoutParser {
  public static func parse(observations: [RdpOCRTextObservation]) -> (tables: [RdpScreenTable], paragraphs: [String]) {
    let sorted = observations.filter {
      let box = $0.boundingBox
      return !box.isEmpty && box.minX >= 0 && box.maxX <= 1 && box.minY >= 0 && box.maxY <= 1
        && !$0.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }.sorted {
      if $0.boundingBox.midY != $1.boundingBox.midY { return $0.boundingBox.midY > $1.boundingBox.midY }
      if $0.boundingBox.minX != $1.boundingBox.minX { return $0.boundingBox.minX < $1.boundingBox.minX }
      if $0.boundingBox.height != $1.boundingBox.height { return $0.boundingBox.height < $1.boundingBox.height }
      if $0.boundingBox.width != $1.boundingBox.width { return $0.boundingBox.width < $1.boundingBox.width }
      return $0.text < $1.text
    }
    var rows: [[RdpOCRTextObservation]] = []
    for item in sorted {
      if let first = rows.last?.first,
         abs(first.boundingBox.midY - item.boundingBox.midY) <= max(first.boundingBox.height, item.boundingBox.height) * 0.55 {
        rows[rows.count - 1].append(item)
      } else {
        rows.append([item])
      }
    }
    for index in rows.indices {
      rows[index].sort { $0.boundingBox.minX < $1.boundingBox.minX }
    }

    func align(_ row: [RdpOCRTextObservation], to anchors: [RdpOCRTextObservation]) -> [String]? {
      guard row.count >= 2, row.count <= anchors.count else { return nil }
      var cells = Array(repeating: "", count: anchors.count)
      var previous = -1
      for item in row {
        let box = item.boundingBox
        guard let slot = anchors.indices.min(by: {
          abs(anchors[$0].boundingBox.minX - box.minX) < abs(anchors[$1].boundingBox.minX - box.minX)
        }), slot > previous else { return nil }
        let anchor = anchors[slot].boundingBox
        let tolerance = max(anchor.height, box.height) * 0.65
        let overlap = min(anchor.maxX, box.maxX) - max(anchor.minX, box.minX)
        guard abs(anchor.minX - box.minX) <= tolerance ||
          (overlap >= min(anchor.width, box.width) * 0.65 &&
            abs(anchor.midX - box.midX) <= max(anchor.width, box.width) / 2)
        else { return nil }
        cells[slot] = item.text
        previous = slot
      }
      return cells
    }

    func adjacent(_ first: [RdpOCRTextObservation], _ second: [RdpOCRTextObservation]) -> Bool {
      let a = first[0].boundingBox, b = second[0].boundingBox
      return abs(a.midY - b.midY) <= max(a.height, b.height) * 3
    }

    var tables: [RdpScreenTable] = []
    var paragraphs: [String] = []
    var index = 0
    // shortcut: grid detection uses text boxes; use native Vision tables when one OCR box spans several cells.
    while index < rows.count {
      let first = rows[index]
      let next = index + 1
      if next < rows.count, adjacent(first, rows[next]) {
        let anchors = first.count >= rows[next].count ? first : rows[next]
        if let header = align(first, to: anchors), let second = align(rows[next], to: anchors) {
          var body = [second]
          index += 2
          while index < rows.count, adjacent(rows[index - 1], rows[index]),
                let cells = align(rows[index], to: anchors) {
            body.append(cells)
            index += 1
          }
          tables.append(.init(id: tables.count, headers: header, rows: body))
          continue
        }
      }
      paragraphs.append(first.map(\.text).joined(separator: " "))
      index += 1
    }
    return (tables, paragraphs)
  }

  public static func query(tables: [RdpScreenTable], query: RdpScreenTableQuery) -> [RdpScreenTableQueryResult] {
    let locale = Locale(identifier: "vi-VN")
    func fold(_ string: String, options: String.CompareOptions = .caseInsensitive) -> String {
      string.trimmingCharacters(in: .whitespacesAndNewlines).folding(options: options, locale: locale)
        .precomposedStringWithCanonicalMapping
    }
    let equals = query.equals.map { fold($0) }
    let contains = query.contains.map { fold($0) }
    return tables.compactMap { table in
      guard query.tableIndex == nil || query.tableIndex == table.id else { return nil }
      var indices = Array(table.headers.indices)
      if let column = query.column {
        let needle = fold(column)
        let names = table.headers.map { fold($0) }
        let options: String.CompareOptions = [.caseInsensitive, .diacriticInsensitive]
        let fallback = { (value: String) in
          fold(value, options: options).replacingOccurrences(of: "đ", with: "d")
        }
        let plainNeedle = fallback(needle)
        if let index = names.firstIndex(of: needle) ?? names.firstIndex(where: { $0.contains(needle) }) ??
          (needle == plainNeedle ? names.firstIndex(where: { fallback($0) == plainNeedle }) ??
            names.firstIndex(where: { fallback($0).contains(plainNeedle) }) : nil) {
          indices = [index]
        } else {
          return nil
        }
      }
      var matchedRows: [[String]] = []
      var count = 0
      for row in table.rows {
        let matches = indices.contains { index in
          guard row.indices.contains(index) else { return false }
          let value = fold(row[index])
          return (equals == nil || value == equals) && (contains.map { value.contains($0) } ?? true)
        }
        if matches || (query.column == nil && equals == nil && contains == nil) {
          count += 1
          if matchedRows.count < query.limit { matchedRows.append(row) }
        }
      }
      return .init(tableIndex: table.id, headers: table.headers, totalRowsScanned: table.rowCount,
        matchCount: count, matchedRows: matchedRows, wasCapped: count > matchedRows.count)
    }
  }
}

/// Best-effort text masking. Screenshot pixels are unaffected.
public struct RdpScreenPIIRedactor: Sendable {
  private static let patterns: [(NSRegularExpression, String)] = [
    (#"(?i)(\bCCCD[ \t]*[:=]?[ \t]*)(?:[0-9][ .-]?){11}[0-9]\b"#, "$1[REDACTED_ID]"),
    (#"(?i)(\bCMND[ \t]*[:=]?[ \t]*)(?:[0-9][ .-]?){8}[0-9]\b"#, "$1[REDACTED_ID]"),
    (#"(?i)\b[A-Z0-9._%+\-]+@[A-Z0-9.\-]+\.[A-Z]{2,}\b"#, "[REDACTED_EMAIL]"),
    (#"\b[0-9]{12}\b"#, "[REDACTED_ID]"),
    (#"(?<![\w+])(?:\+84[ .-]?|0)[35789](?:[ .-]?[0-9]){8}\b"#, "[REDACTED_PHONE]"),
    (#"\b[0-9]{9}\b"#, "[REDACTED_ID]"),
  ].map { (try! NSRegularExpression(pattern: $0.0), $0.1) }

  public static func redact(_ text: String) -> (text: String, didMask: Bool) {
    let masked = patterns.reduce(text) { value, pattern in
      pattern.0.stringByReplacingMatches(in: value, range: NSRange(value.startIndex..., in: value),
        withTemplate: pattern.1)
    }
    return (masked, masked != text)
  }
}
