import Foundation

public struct TerminalSearchMatch: Equatable, Sendable {
  public let lineIndex: Int
  public let column: Int
  public let length: Int
}

public enum TerminalBufferSearch {
  public static func findMatches(in text: String, query: String, caseSensitive: Bool = false) -> (matches: [TerminalSearchMatch], totalLines: Int) {
    var lines = text.components(separatedBy: "\n")
    if text.hasSuffix("\n") { lines.removeLast() }
    guard !query.isEmpty else { return ([], lines.count) }
    var matches: [TerminalSearchMatch] = []
    for (lineIndex, line) in lines.enumerated() {
      var start = line.startIndex
      while start < line.endIndex, let range = line.range(of: query, options: caseSensitive ? [] : [.caseInsensitive], range: start..<line.endIndex) {
        matches.append(TerminalSearchMatch(lineIndex: lineIndex, column: line.distance(from: line.startIndex, to: range.lowerBound), length: line.distance(from: range.lowerBound, to: range.upperBound)))
        start = range.upperBound
      }
    }
    return (matches, lines.count)
  }

  public static func scrollPosition(forLine lineIndex: Int, totalLines: Int) -> Double {
    guard totalLines > 1 else { return 0 }
    return min(1, max(0, Double(lineIndex) / Double(totalLines - 1)))
  }

  public static func nextIndex(current: Int?, count: Int, forward: Bool) -> Int? {
    guard count > 0 else { return nil }
    guard let current, (0..<count).contains(current) else { return forward ? 0 : count - 1 }
    return forward ? (current + 1) % count : (current + count - 1) % count
  }
}
