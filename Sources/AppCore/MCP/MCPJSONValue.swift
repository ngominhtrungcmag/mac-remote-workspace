import Foundation

public struct MCPJSONMember: Equatable, Sendable {
  public var key: String
  public var value: MCPJSONValue

  public init(key: String, value: MCPJSONValue) {
    self.key = key
    self.value = value
  }
}

public indirect enum MCPJSONValue: Equatable, Sendable, ExpressibleByStringLiteral,
  ExpressibleByBooleanLiteral, ExpressibleByIntegerLiteral, ExpressibleByArrayLiteral,
  ExpressibleByDictionaryLiteral
{
  case null
  case bool(Bool)
  case number(String)
  case string(String)
  case array([MCPJSONValue])
  case object([MCPJSONMember])

  public init(stringLiteral value: String) { self = .string(value) }
  public init(booleanLiteral value: Bool) { self = .bool(value) }
  public init(integerLiteral value: Int) { self = .number(String(value)) }
  public init(arrayLiteral elements: MCPJSONValue...) { self = .array(elements) }
  public init(dictionaryLiteral elements: (String, MCPJSONValue)...) {
    self = .object(elements.map(MCPJSONMember.init))
  }

  public subscript(key: String) -> MCPJSONValue? {
    objectValue?.first { $0.key == key }?.value
  }

  public var stringValue: String? { if case .string(let value) = self { value } else { nil } }
  public var boolValue: Bool? { if case .bool(let value) = self { value } else { nil } }
  public var intValue: Int? { if case .number(let value) = self { Int(value) } else { nil } }
  public var doubleValue: Double? { if case .number(let value) = self { Double(value) } else { nil } }
  public var arrayValue: [MCPJSONValue]? { if case .array(let value) = self { value } else { nil } }
  public var objectValue: [MCPJSONMember]? { if case .object(let value) = self { value } else { nil } }

  public func setting(_ key: String, to value: MCPJSONValue) -> MCPJSONValue {
    var members = objectValue ?? []
    if let index = members.firstIndex(where: { $0.key == key }) {
      members[index].value = value
    } else {
      members.append(.init(key: key, value: value))
    }
    return .object(members)
  }

  public func removing(_ key: String) -> MCPJSONValue {
    guard let members = objectValue else { return self }
    return .object(members.filter { $0.key != key })
  }

  public typealias Parsed = (value: MCPJSONValue, usesJSONCExtensions: Bool)
  public enum ParseError: Error { case invalidJSON }

  public static func parse(
    _ data: Data, allowJSONC: Bool = false, rejectDuplicateKeys: Bool = true
  ) throws -> Parsed {
    guard String(data: data, encoding: .utf8) != nil else { throw ParseError.invalidJSON }
    var parser = Parser(bytes: Array(data), allowJSONC: allowJSONC, rejectDuplicateKeys: rejectDuplicateKeys)
    let value = try parser.value(depth: 0)
    try parser.skipTrivia()
    guard parser.index == data.count else { throw ParseError.invalidJSON }
    return (value, parser.usesJSONC)
  }

  public var compactText: String { render(depth: nil) }
  public var prettyText: String { render(depth: 0) + "\n" }

  private func render(depth: Int?) -> String {
    let childDepth = depth.map { $0 + 1 }
    switch self {
    case .null: return "null"
    case .bool(let value): return value ? "true" : "false"
    case .number(let value): return value
    case .string(let value): return Self.quote(value)
    case .array(let values):
      return Self.collection("[", "]", values.map { $0.render(depth: childDepth) }, depth: depth)
    case .object(let members):
      let separator = depth == nil ? ":" : ": "
      let entries = members.map { Self.quote($0.key) + separator + $0.value.render(depth: childDepth) }
      return Self.collection("{", "}", entries, depth: depth)
    }
  }

  private static func collection(_ open: String, _ close: String, _ entries: [String], depth: Int?) -> String {
    guard let depth, !entries.isEmpty else { return open + entries.joined(separator: ",") + close }
    let indent = String(repeating: "  ", count: depth)
    let next = "\n" + indent + "  "
    return open + next + entries.joined(separator: "," + next) + "\n" + indent + close
  }

  private static func quote(_ value: String) -> String {
    var result = "\""
    for scalar in value.unicodeScalars {
      switch scalar.value {
      case 0x22: result += "\\\""
      case 0x5C: result += "\\\\"
      case 0..<0x20, 0x85, 0x2028, 0x2029: result += String(format: "\\u%04x", scalar.value)
      default: result.unicodeScalars.append(scalar)
      }
    }
    return result + "\""
  }

  private struct Parser {
    let bytes: [UInt8]
    let allowJSONC: Bool
    let rejectDuplicateKeys: Bool
    var usesJSONC = false
    var index = 0

    var current: UInt8? { index < bytes.count ? bytes[index] : nil }

    mutating func take(_ byte: UInt8) -> Bool {
      guard current == byte else { return false }
      index += 1
      return true
    }

    mutating func skipTrivia() throws {
      while let byte = current {
        switch byte {
        case 9, 10, 13, 32:
          index += 1
        case 47 where allowJSONC:
          index += 1
          usesJSONC = true
          if take(47) {
            while let byte = current, byte != 10, byte != 13 { index += 1 }
          } else if take(42) {
            var closed = false
            while current != nil {
              if take(42) {
                if take(47) {
                  closed = true
                  break
                }
              } else {
                index += 1
              }
            }
            guard closed else { throw ParseError.invalidJSON }
          } else {
            throw ParseError.invalidJSON
          }
        default:
          return
        }
      }
    }

    mutating func value(depth: Int) throws -> MCPJSONValue {
      try skipTrivia()
      switch current ?? 0 {
      case 34: return .string(try string())
      case 91, 123:
        guard depth < 128 else { throw ParseError.invalidJSON }
        return try collection(depth: depth + 1)
      case 110: return try keyword("null", value: .null)
      case 116: return try keyword("true", value: .bool(true))
      case 102: return try keyword("false", value: .bool(false))
      case 45, 48...57: return try number()
      default: throw ParseError.invalidJSON
      }
    }

    mutating func keyword(_ text: String, value: MCPJSONValue) throws -> MCPJSONValue {
      for byte in text.utf8 {
        guard take(byte) else { throw ParseError.invalidJSON }
      }
      return value
    }

    mutating func collection(depth: Int) throws -> MCPJSONValue {
      let isObject = take(123)
      if !isObject { index += 1 }
      let end: UInt8 = isObject ? 125 : 93
      var values: [MCPJSONValue] = []
      var members: [MCPJSONMember] = []
      var keys: Set<String> = []
      try skipTrivia()
      if !take(end) {
        while true {
          if isObject {
            let key = try string()
            guard !rejectDuplicateKeys || keys.insert(key).inserted else { throw ParseError.invalidJSON }
            try skipTrivia()
            guard take(58) else { throw ParseError.invalidJSON }
            members.append(.init(key: key, value: try value(depth: depth)))
          } else {
            values.append(try value(depth: depth))
          }
          try skipTrivia()
          if take(end) { break }
          guard take(44) else { throw ParseError.invalidJSON }
          try skipTrivia()
          if allowJSONC && take(end) {
            usesJSONC = true
            break
          }
        }
      }
      return isObject ? .object(members) : .array(values)
    }

    mutating func string() throws -> String {
      let start = index
      guard take(34) else { throw ParseError.invalidJSON }
      while let byte = current, byte >= 0x20 {
        index += 1
        if byte == 34 {
          guard let value = try? JSONDecoder().decode(String.self, from: Data(bytes[start..<index])) else {
            throw ParseError.invalidJSON
          }
          return value
        }
        if byte == 92 {
          guard let escaped = current, escaped >= 0x20 else { throw ParseError.invalidJSON }
          index += 1
        }
      }
      throw ParseError.invalidJSON
    }

    mutating func digits() -> Bool {
      let start = index
      while let byte = current, (48...57).contains(byte) { index += 1 }
      return index > start
    }

    mutating func number() throws -> MCPJSONValue {
      let start = index
      _ = take(45)
      guard take(48) || digits() else { throw ParseError.invalidJSON }
      if take(46), !digits() { throw ParseError.invalidJSON }
      if take(101) || take(69) {
        _ = take(43) || take(45)
        guard digits() else { throw ParseError.invalidJSON }
      }
      let value = String(decoding: bytes[start..<index], as: UTF8.self)
      guard Double(value)?.isFinite == true else { throw ParseError.invalidJSON }
      return .number(value)
    }
  }
}
