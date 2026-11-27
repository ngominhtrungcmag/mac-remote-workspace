import AppKit
import SwiftTerm
import SwiftUI

enum TerminalColorTheme: String, CaseIterable, Identifiable {
  case system, solarizedDark, solarizedLight, dracula, nord, oneDark, gruvboxDark
  var id: String { rawValue }
  var localizedTitle: String {
    switch self {
    case .system: AppLocalization.string("System default")
    case .solarizedDark: AppLocalization.string("Solarized Dark")
    case .solarizedLight: AppLocalization.string("Solarized Light")
    case .dracula: AppLocalization.string("Dracula")
    case .nord: AppLocalization.string("Nord")
    case .oneDark: AppLocalization.string("One Dark")
    case .gruvboxDark: AppLocalization.string("Gruvbox Dark")
    }
  }

  private var colors: (Int, Int, [Int])? {
    switch self {
    case .system: nil
    case .solarizedDark: (0x002b36, 0x839496, [0x073642,0xdc322f,0x859900,0xb58900,0x268bd2,0xd33682,0x2aa198,0xeee8d5,0x002b36,0xcb4b16,0x586e75,0x657b83,0x839496,0x6c71c4,0x93a1a1,0xfdf6e3])
    case .solarizedLight: (0xfdf6e3, 0x657b83, [0x073642,0xdc322f,0x859900,0xb58900,0x268bd2,0xd33682,0x2aa198,0xeee8d5,0x002b36,0xcb4b16,0x586e75,0x657b83,0x839496,0x6c71c4,0x93a1a1,0xfdf6e3])
    case .dracula: (0x282a36, 0xf8f8f2, [0x21222c,0xff5555,0x50fa7b,0xf1fa8c,0xbd93f9,0xff79c6,0x8be9fd,0xf8f8f2,0x6272a4,0xff6e6e,0x69ff94,0xffffa5,0xd6acff,0xff92df,0xa4ffff,0xffffff])
    case .nord: (0x2e3440, 0xd8dee9, [0x3b4252,0xbf616a,0xa3be8c,0xebcb8b,0x81a1c1,0xb48ead,0x88c0d0,0xe5e9f0,0x4c566a,0xbf616a,0xa3be8c,0xebcb8b,0x81a1c1,0xb48ead,0x8fbcbb,0xeceff4])
    case .oneDark: (0x282c34, 0xabb2bf, [0x282c34,0xe06c75,0x98c379,0xe5c07b,0x61afef,0xc678dd,0x56b6c2,0xabb2bf,0x5c6370,0xe06c75,0x98c379,0xe5c07b,0x61afef,0xc678dd,0x56b6c2,0xffffff])
    case .gruvboxDark: (0x282828, 0xebdbb2, [0x282828,0xcc241d,0x98971a,0xd79921,0x458588,0xb16286,0x689d6a,0xa89984,0x928374,0xfb4934,0xb8bb26,0xfabd2f,0x83a598,0xd3869b,0x8ec07c,0xebdbb2])
    }
  }
  private func nativeColor(_ value: Int) -> NSColor {
    NSColor(srgbRed: CGFloat((value >> 16) & 255) / 255, green: CGFloat((value >> 8) & 255) / 255, blue: CGFloat(value & 255) / 255, alpha: 1)
  }
  func backgroundColor(for colorScheme: ColorScheme) -> NSColor { colors.map { nativeColor($0.0) } ?? .textBackgroundColor }
  func foregroundColor(for colorScheme: ColorScheme) -> NSColor { colors.map { nativeColor($0.1) } ?? .textColor }
  func caretColor(for colorScheme: ColorScheme) -> NSColor { colors.map { nativeColor($0.1) } ?? .selectedControlColor }
  var ansiPalette: [SwiftTerm.Color]? { colors?.2.map(Self.terminalColor) }
  private static func terminalColor(_ value: Int) -> SwiftTerm.Color {
    SwiftTerm.Color(red: UInt16((value >> 16) & 255) * 257, green: UInt16((value >> 8) & 255) * 257, blue: UInt16(value & 255) * 257)
  }
  // SwiftTerm 1.5 does not expose its default palette; keep this in sync when upgrading it.
  static var defaultPalette: [SwiftTerm.Color] { [0x000000,0x990001,0x00a603,0x999900,0x0300b2,0xb200b2,0x00a5b2,0xbfbfbf,0x8a898a,0xe50001,0x00d800,0xe5e500,0x0700fe,0xe500e5,0x00e5e5,0xe5e5e5].map(terminalColor) }
}

enum TerminalFontFamily: String, CaseIterable, Identifiable {
  case system, sfMono, menlo, monaco, courierNew
  var id: String { rawValue }
  var localizedTitle: String {
    switch self {
    case .system: AppLocalization.string("System default")
    case .sfMono: "SF Mono"
    case .menlo: "Menlo"
    case .monaco: "Monaco"
    case .courierNew: "Courier New"
    }
  }
  func nsFont(size: CGFloat) -> NSFont {
    let name: String
    switch self {
    case .system: name = ""
    case .sfMono: name = "SFMono-Regular"
    case .menlo: name = "Menlo-Regular"
    case .monaco: name = "Monaco"
    case .courierNew: name = "CourierNewPSMT"
    }
    return NSFont(name: name, size: size) ?? NSFont.monospacedSystemFont(ofSize: size, weight: .regular)
  }
  func swiftUIFont(size: CGFloat) -> Font { Font(nsFont(size: size)) }
}
