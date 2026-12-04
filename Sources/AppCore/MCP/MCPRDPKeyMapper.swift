public enum MCPRDPKeyError: String, Error, Equatable, Sendable {
  case unsupportedKey = "UNSUPPORTED_KEY"
  case invalidRequest = "INVALID_REQUEST"
  case unavailable = "UNAVAILABLE"
}

public enum MCPRDPKeyMapper {
  public static let supportedModifiers = ["shift", "control", "alt", "meta"]
  public static let supportedKeyNames = keys.keys.sorted()

  private static let modifierCodes: [String: UInt16] = [
    "shift": 0x38, "control": 0x3B, "alt": 0x3A, "meta": 0x37,
  ]

  private static let keys: [String: UInt16] = [
    "a": 0x00, "b": 0x0B, "c": 0x08, "d": 0x02, "e": 0x0E, "f": 0x03, "g": 0x05,
    "h": 0x04, "i": 0x22, "j": 0x26, "k": 0x28, "l": 0x25, "m": 0x2E, "n": 0x2D,
    "o": 0x1F, "p": 0x23, "q": 0x0C, "r": 0x0F, "s": 0x01, "t": 0x11, "u": 0x20,
    "v": 0x09, "w": 0x0D, "x": 0x07, "y": 0x10, "z": 0x06,
    "0": 0x1D, "1": 0x12, "2": 0x13, "3": 0x14, "4": 0x15,
    "5": 0x17, "6": 0x16, "7": 0x1A, "8": 0x1C, "9": 0x19,
    "minus": 0x1B, "equal": 0x18, "left_bracket": 0x21, "right_bracket": 0x1E,
    "backslash": 0x2A, "semicolon": 0x29, "quote": 0x27, "grave": 0x32,
    "comma": 0x2B, "period": 0x2F, "slash": 0x2C,
    "enter": 0x24, "tab": 0x30, "space": 0x31, "backspace": 0x33, "escape": 0x35,
    "delete": 0x75, "left": 0x7B, "right": 0x7C, "up": 0x7E, "down": 0x7D,
    "home": 0x73, "end": 0x77, "page_up": 0x74, "page_down": 0x79, "caps_lock": 0x39,
    "f1": 0x7A, "f2": 0x78, "f3": 0x63, "f4": 0x76, "f5": 0x60, "f6": 0x61,
    "f7": 0x62, "f8": 0x64, "f9": 0x65, "f10": 0x6D, "f11": 0x67, "f12": 0x6F,
  ]

  public static func keyEvents(key: String, modifiers: [String]) throws -> [RdpKeyboardEvent] {
    guard modifiers.count <= supportedModifiers.count, Set(modifiers).count == modifiers.count else {
      throw MCPRDPKeyError.invalidRequest
    }
    let modifierEvents = try modifiers.map { modifier in
      guard let code = modifierCodes[modifier], let event = RdpScancodeMapper.mapMacKeyCode(code) else {
        throw MCPRDPKeyError.invalidRequest
      }
      return event
    }
    guard let code = keys[key], let event = RdpScancodeMapper.mapMacKeyCode(code) else {
      throw MCPRDPKeyError.unsupportedKey
    }
    let presses = modifierEvents + [event]
    return presses + presses.reversed().map {
      RdpKeyboardEvent(scancode: $0.scancode, isExtended: $0.isExtended, isKeyUp: true)
    }
  }

  public static func unicodeTypeUnits(for text: String) throws -> [UInt16] {
    guard (1...4096).contains(text.utf8.count) else { throw MCPRDPKeyError.invalidRequest }
    return try text.unicodeScalars.map { scalar in
      switch scalar.properties.generalCategory {
      case .control, .format, .lineSeparator, .paragraphSeparator, .surrogate, .privateUse, .unassigned:
        throw MCPRDPKeyError.invalidRequest
      default:
        guard let unit = UInt16(exactly: scalar.value) else { throw MCPRDPKeyError.unavailable }
        return unit
      }
    }
  }
}
