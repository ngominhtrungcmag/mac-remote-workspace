import XCTest

@testable import AppCore

final class MCPRDPKeyMapperTests: XCTestCase {
  func testAllowlistedKeysAreBalanced() throws {
    XCTAssertEqual(MCPRDPKeyMapper.supportedKeyNames.count, 74)
    for name in MCPRDPKeyMapper.supportedKeyNames {
      let events = try MCPRDPKeyMapper.keyEvents(key: name, modifiers: [])
      XCTAssertEqual(events.map(\.isKeyUp), [false, true], name)
      XCTAssertEqual(events.first?.scancode, events.last?.scancode, name)
      XCTAssertEqual(events.first?.isExtended, events.last?.isExtended, name)
    }
  }

  func testModifierOrderAndValidation() throws {
    let events = try MCPRDPKeyMapper.keyEvents(key: "a", modifiers: ["shift", "control", "alt", "meta"])
    XCTAssertEqual(events.map(\.scancode), [0x2A, 0x1D, 0x38, 0x5B, 0x1E, 0x1E, 0x5B, 0x38, 0x1D, 0x2A])
    XCTAssertEqual(events.map(\.isKeyUp), Array(repeating: false, count: 5) + Array(repeating: true, count: 5))
    for modifiers in [["shift", "shift"], ["super"], ["shift", "control", "alt", "meta", "shift"]] {
      XCTAssertThrowsError(try MCPRDPKeyMapper.keyEvents(key: "a", modifiers: modifiers)) {
        XCTAssertEqual($0 as? MCPRDPKeyError, .invalidRequest)
      }
    }
    for key in ["A", "unknown"] {
      XCTAssertThrowsError(try MCPRDPKeyMapper.keyEvents(key: key, modifiers: [])) {
        XCTAssertEqual($0 as? MCPRDPKeyError, .unsupportedKey)
      }
    }
  }

  func testUnicodeUnitsAndRejections() throws {
    for text in ["ASCII", "Xin chào Việt Nam", "éàçù€", String(repeating: "é", count: 2048)] {
      XCTAssertEqual(try MCPRDPKeyMapper.unicodeTypeUnits(for: text), Array(text.utf16))
    }
    for text in ["", String(repeating: "é", count: 2049), "\n", "\r", "\t", "\0",
                 "\u{7F}", "\u{85}", "\u{9F}", "\u{2028}", "\u{2029}", "\u{202E}",
                 "\u{E000}", "\u{0378}"] {
      XCTAssertThrowsError(try MCPRDPKeyMapper.unicodeTypeUnits(for: text)) {
        XCTAssertEqual($0 as? MCPRDPKeyError, .invalidRequest)
      }
    }
    XCTAssertThrowsError(try MCPRDPKeyMapper.unicodeTypeUnits(for: "😀")) {
      XCTAssertEqual($0 as? MCPRDPKeyError, .unavailable)
    }
  }
}
