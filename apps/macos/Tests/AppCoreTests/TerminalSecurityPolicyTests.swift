import XCTest
@testable import AppCore

final class TerminalSecurityPolicyTests: XCTestCase {
  func testOSC52ClipboardStripped() {
    var p = TerminalSecurityPolicy()
    XCTAssertEqual(p.sanitize("a\u{1B}]52;c;SGVsbG8=\u{07}b"), "ab")
    XCTAssertEqual(p.sanitize("a\u{1B}]52;c;SGVsbG8=\u{1B}\\b"), "ab")
  }

  func testOSC8LinkTextKeptTargetDropped() {
    var p = TerminalSecurityPolicy()
    XCTAssertEqual(p.sanitize("\u{1B}]8;;https://evil.test\u{1B}\\click\u{1B}]8;;\u{1B}\\"), "click")
  }

  func testSplitAcrossChunksAndCSIPreserved() {
    var p = TerminalSecurityPolicy()
    XCTAssertEqual(p.sanitize("x\u{1B}]52;c;SGV"), "x")
    XCTAssertEqual(p.sanitize("sbG8=\u{07}y\u{1B}[0m"), "y\u{1B}[0m")
    XCTAssertEqual(p.sanitize("\u{1B}"), "")
    XCTAssertEqual(p.sanitize("]52;c;AA\u{07}z"), "z")
  }

  func testURLAllowlist() {
    XCTAssertEqual(TerminalSecurityPolicy.validatedLinkURL("https://example.com/a?b=1")?.host, "example.com")
    XCTAssertNotNil(TerminalSecurityPolicy.validatedLinkURL("http://example.com"))
    let bad = [
      "file:///etc/passwd", "javascript:alert(1)", "ssh://h", "x-custom://a", "mailto:a@b.c",
      "https://exa mple.com", "https://example.com/\u{1B}[", "https://example.com/\n",
      "https://u:p@example.com", "https://", "",
      "https://example.com/" + String(repeating: "a", count: 3000),
    ]
    for b in bad { XCTAssertNil(TerminalSecurityPolicy.validatedLinkURL(b), b) }
  }
}
