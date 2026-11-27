import AppKit
import SwiftUI
import XCTest
@testable import MacRemoteWorkspace

final class TerminalAppearanceTests: XCTestCase {
  func testThemePalettesAndColors() {
    for theme in TerminalColorTheme.allCases {
      if theme == .system { XCTAssertNil(theme.ansiPalette) }
      else { XCTAssertEqual(theme.ansiPalette?.count, 16) }
      for scheme in [ColorScheme.light, .dark] {
        for color in [theme.backgroundColor(for: scheme), theme.foregroundColor(for: scheme), theme.caretColor(for: scheme)] {
          XCTAssertNotNil(color.usingColorSpace(.deviceRGB))
        }
      }
    }
  }

  func testFontFamiliesRespectSize() {
    for family in TerminalFontFamily.allCases {
      XCTAssertEqual(family.nsFont(size: 15).pointSize, 15)
    }
  }
}
