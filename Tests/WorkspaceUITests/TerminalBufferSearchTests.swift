import XCTest
@testable import MacRemoteWorkspace

final class TerminalBufferSearchTests: XCTestCase {
  func testMatching() {
    let text = "Hello hello\nHELLO world\n"
    let insensitive = TerminalBufferSearch.findMatches(in: text, query: "hello")
    XCTAssertEqual(insensitive.totalLines, 2)
    XCTAssertEqual(insensitive.matches, [
      TerminalSearchMatch(lineIndex: 0, column: 0, length: 5),
      TerminalSearchMatch(lineIndex: 0, column: 6, length: 5),
      TerminalSearchMatch(lineIndex: 1, column: 0, length: 5)
    ])
    XCTAssertEqual(TerminalBufferSearch.findMatches(in: text, query: "hello", caseSensitive: true).matches.count, 1)
    XCTAssertTrue(TerminalBufferSearch.findMatches(in: text, query: "").matches.isEmpty)
  }

  func testNavigationAndScrollBounds() {
    XCTAssertEqual(TerminalBufferSearch.nextIndex(current: 2, count: 3, forward: true), 0)
    XCTAssertEqual(TerminalBufferSearch.nextIndex(current: 0, count: 3, forward: false), 2)
    XCTAssertNil(TerminalBufferSearch.nextIndex(current: nil, count: 0, forward: true))
    XCTAssertEqual(TerminalBufferSearch.scrollPosition(forLine: -1, totalLines: 5), 0)
    XCTAssertEqual(TerminalBufferSearch.scrollPosition(forLine: 10, totalLines: 5), 1)
    XCTAssertEqual(TerminalBufferSearch.scrollPosition(forLine: 0, totalLines: 1), 0)
  }
}
