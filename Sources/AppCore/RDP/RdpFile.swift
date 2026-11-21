import Foundation

/// A validated subset of Microsoft connection files (FR-014, SEC-T01, SEC-T06).
/// Username and domain are user-supplied identity text; never log the whole value.
/// Unsupported capabilities remain metadata; importing never grants access to local resources.
public struct RdpFile: Sendable, Equatable {
  public enum ScreenMode: Int, Sendable { case windowed = 1, fullscreen = 2 }
  public enum AudioMode: Int, Sendable { case local = 0, remote = 1, none = 2 }

  public private(set) var host: String?
  public private(set) var port: Int?
  public private(set) var username: String?
  public private(set) var domain: String?
  public private(set) var desktopWidth: Int?
  public private(set) var desktopHeight: Int?
  public private(set) var screenMode: ScreenMode?
  public private(set) var useMultimon: Bool?
  public private(set) var smartSizing: Bool?
  public private(set) var dynamicResolution: Bool?
  public private(set) var sessionBpp: Int?
  public private(set) var audioMode: AudioMode?
  public private(set) var redirectClipboard: Bool?
  public private(set) var requestsDriveRedirection: Bool?
  public private(set) var gatewayHostname: String?
  public private(set) var gatewayUsageMethod: Int?
  public private(set) var administrativeSession: Bool?
  public private(set) var autoreconnectionEnabled: Bool?
  public private(set) var connectionType: Int?
  public private(set) var networkAutodetect: Bool?

  public init() {}

  public static func parse(_ data: Data) throws -> RdpFileParseResult {
    guard data.count <= 65_536 else { throw RdpFileError.fileTooLarge }
    let text: String?
    if data.starts(with: [0xff, 0xfe]) || data.starts(with: [0xfe, 0xff]) {
      guard data.count.isMultiple(of: 2) else { throw RdpFileError.invalidEncoding }
    }
    if data.starts(with: [0xff, 0xfe]) {
      text = String(data: data.dropFirst(2), encoding: .utf16LittleEndian)
    } else if data.starts(with: [0xfe, 0xff]) {
      text = String(data: data.dropFirst(2), encoding: .utf16BigEndian)
    } else {
      let bytes = data.starts(with: [0xef, 0xbb, 0xbf]) ? data.dropFirst(3) : data[...]
      text = String(data: bytes, encoding: .utf8)
    }
    guard let text else { throw RdpFileError.invalidEncoding }
    let lines = text.components(separatedBy: "\n")
    // A final line terminator does not add a physical line.
    let lineCount = lines.count - (text.hasSuffix("\n") ? 1 : 0)
    guard lineCount <= 512 else { throw RdpFileError.tooManyLines }
    var file = RdpFile()
    var addressPort: Int?
    var serverPort: Int?
    var ignored: [String] = []
    var rejections: [RdpFileRejection] = []
    var seen: Set<String> = []
    for rawLine in lines {
      let line = rawLine.hasSuffix("\r") ? String(rawLine.dropLast()) : rawLine
      guard line.utf8.count <= 4096 else { throw RdpFileError.lineTooLong }
      if line.isEmpty { continue }
      let directive = line.trimmingCharacters(in: .whitespaces)
      if directive.hasPrefix("/") || directive.hasPrefix("-") {
        rejections.append(.commandLineOption)
        continue
      }
      let parts = line.split(separator: ":", maxSplits: 2, omittingEmptySubsequences: false)
      guard let first = parts.first else { throw RdpFileError.invalidField }
      let key = first.trimmingCharacters(in: .whitespaces).lowercased()
      // Only syntactic key names can enter diagnostics, never arbitrary file lines.
      guard !key.isEmpty, key.utf8.count <= 128,
            key.unicodeScalars.allSatisfy({ (97...122).contains($0.value) || (48...57).contains($0.value) || $0 == " " }) else {
        throw RdpFileError.invalidField
      }
      if !seen.insert(key).inserted { rejections.append(.duplicateKey(key)) }
      if ["password", "token", "secret"].contains(where: key.contains) {
        rejections.append(.secretField(key))
        continue
      }
      guard parts.count == 3 else { throw RdpFileError.invalidField }
      let type = String(parts[1])
      let value = String(parts[2])
      if key == "authentication level" || key == "enablecredsspsupport" {
        ignored.append(key)
        rejections.append(.securityOverride(key))
        continue
      }
      if type == "b" { ignored.append(key); continue }
      guard type == "s" || type == "i" else { throw RdpFileError.invalidField }
      switch key {
      case "full address":
        guard type == "s" else { throw RdpFileError.invalidField }
        let target = try endpoint(value)
        file.host = target.host
        // Keep an omitted port optional; never export an invented preference.
        addressPort = hasExplicitPort(value) ? target.port : nil
      case "server port":
        guard type == "i" else { throw RdpFileError.invalidField }
        serverPort = try integer(value, range: 1...65535)
      case "username":
        guard type == "s" else { throw RdpFileError.invalidField }
        file.username = try identity(value)
      case "domain":
        guard type == "s" else { throw RdpFileError.invalidField }
        file.domain = try identity(value)
      case "desktopwidth":
        guard type == "i" else { throw RdpFileError.invalidField }
        file.desktopWidth = try integer(value, range: 200...8192)
      case "desktopheight":
        guard type == "i" else { throw RdpFileError.invalidField }
        file.desktopHeight = try integer(value, range: 200...8192)
      case "screen mode id":
        guard type == "i" else { throw RdpFileError.invalidField }
        file.screenMode = ScreenMode(rawValue: try integer(value, range: 1...2))
      case "use multimon":
        guard type == "i" else { throw RdpFileError.invalidField }
        file.useMultimon = try integer(value, range: 0...1) == 1
      case "smart sizing":
        guard type == "i" else { throw RdpFileError.invalidField }
        file.smartSizing = try integer(value, range: 0...1) == 1
      case "dynamic resolution":
        guard type == "i" else { throw RdpFileError.invalidField }
        file.dynamicResolution = try integer(value, range: 0...1) == 1
      case "session bpp":
        guard type == "i" else { throw RdpFileError.invalidField }
        let bpp = try integer(value, range: 15...32)
        guard [15, 16, 24, 32].contains(bpp) else { throw RdpFileError.invalidField }
        file.sessionBpp = bpp
      case "audiomode":
        guard type == "i" else { throw RdpFileError.invalidField }
        file.audioMode = AudioMode(rawValue: try integer(value, range: 0...2))
      case "redirectclipboard":
        guard type == "i" else { throw RdpFileError.invalidField }
        file.redirectClipboard = try integer(value, range: 0...1) == 1
      case "drivestoredirect":
        guard type == "s" else { throw RdpFileError.invalidField }
        file.requestsDriveRedirection = !value.isEmpty
      case "gatewayhostname":
        guard type == "s" else { throw RdpFileError.invalidField }
        let target = try endpoint(value)
        let hostname = target.host.contains(":") ? "[\(target.host)]" : target.host
        file.gatewayHostname = hasExplicitPort(value) ? target.endpointString : hostname
      case "gatewayusagemethod":
        guard type == "i" else { throw RdpFileError.invalidField }
        file.gatewayUsageMethod = try integer(value, range: 0...4)
      case "administrative session", "connect to console":
        guard type == "i" else { throw RdpFileError.invalidField }
        file.administrativeSession = try integer(value, range: 0...1) == 1
      case "autoreconnection enabled":
        guard type == "i" else { throw RdpFileError.invalidField }
        file.autoreconnectionEnabled = try integer(value, range: 0...1) == 1
      case "connection type":
        guard type == "i" else { throw RdpFileError.invalidField }
        file.connectionType = try integer(value, range: 1...7)
      case "networkautodetect":
        guard type == "i" else { throw RdpFileError.invalidField }
        file.networkAutodetect = try integer(value, range: 0...1) == 1
      default:
        ignored.append(key)
      }
    }
    file.port = addressPort ?? serverPort
    if let addressPort, let serverPort, addressPort != serverPort {
      ignored.append("server port")
      rejections.append(.conflictingPortKeys)
    }
    return RdpFileParseResult(file: file, ignoredKeys: ignored, rejections: rejections)
  }

  /// Emits only validated allowlisted fields. Redirection requests other than clipboard and security overrides cannot be exported.
  public func export() -> Data {
    var lines: [String] = []
    if let host {
      let address = host.contains(":") ? "[\(host)]" : host
      lines.append("full address:s:\(address)")
    }
    if let port { lines.append("server port:i:\(port)") }
    if let username { lines.append("username:s:\(username)") }
    if let domain { lines.append("domain:s:\(domain)") }
    if let desktopWidth { lines.append("desktopwidth:i:\(desktopWidth)") }
    if let desktopHeight { lines.append("desktopheight:i:\(desktopHeight)") }
    if let screenMode { lines.append("screen mode id:i:\(screenMode.rawValue)") }
    if let useMultimon { lines.append("use multimon:i:\(useMultimon ? "1" : "0")") }
    if let smartSizing { lines.append("smart sizing:i:\(smartSizing ? "1" : "0")") }
    if let dynamicResolution { lines.append("dynamic resolution:i:\(dynamicResolution ? "1" : "0")") }
    if let sessionBpp { lines.append("session bpp:i:\(sessionBpp)") }
    if let audioMode { lines.append("audiomode:i:\(audioMode.rawValue)") }
    if let redirectClipboard { lines.append("redirectclipboard:i:\(redirectClipboard ? "1" : "0")") }
    if let gatewayHostname { lines.append("gatewayhostname:s:\(gatewayHostname)") }
    if let gatewayUsageMethod { lines.append("gatewayusagemethod:i:\(gatewayUsageMethod)") }
    if let administrativeSession { lines.append("administrative session:i:\(administrativeSession ? "1" : "0")") }
    if let autoreconnectionEnabled { lines.append("autoreconnection enabled:i:\(autoreconnectionEnabled ? "1" : "0")") }
    if let connectionType { lines.append("connection type:i:\(connectionType)") }
    if let networkAutodetect { lines.append("networkautodetect:i:\(networkAutodetect ? "1" : "0")") }
    return Data((lines.isEmpty ? "" : lines.joined(separator: "\r\n") + "\r\n").utf8)
  }

  public func connectionOptions(base: RdpConnectionOptions) -> RdpConnectionOptions {
    var options = base
    options.displayMode = RdpConnectionOptions.DisplayMode.allCases.first {
      guard let resolution = $0.fixedResolution else { return false }
      return Int(resolution.width) == desktopWidth && Int(resolution.height) == desktopHeight
    } ?? .window
    return options
  }

  private static func hasExplicitPort(_ value: String) -> Bool {
    value.hasPrefix("[") ? value.contains("]:") : value.contains(":")
  }

  private static func endpoint(_ value: String) throws -> QuickConnectTarget {
    guard !value.contains("://"),
          !value.unicodeScalars.contains(where: CharacterSet.whitespacesAndNewlines.contains) else {
      throw RdpFileError.invalidField
    }
    do { return try QuickConnectTarget.parse(value, explicitProtocol: .rdp) }
    catch { throw RdpFileError.invalidField }
  }

  private static func integer(_ value: String, range: ClosedRange<Int>) throws -> Int {
    guard !value.isEmpty, value.utf8.allSatisfy({ (48...57).contains($0) }),
          let number = Int(value), range.contains(number) else { throw RdpFileError.invalidField }
    return number
  }

  private static func identity(_ value: String) throws -> String {
    guard value.utf8.count <= 256,
          !value.unicodeScalars.contains(where: CharacterSet.controlCharacters.contains) else {
      throw RdpFileError.invalidField
    }
    return value
  }
}

public struct RdpFileParseResult: Sendable, Equatable {
  public let file: RdpFile
  /// Key names only; values and malformed lines are never retained.
  public let ignoredKeys: [String]
  public let rejections: [RdpFileRejection]
}

public enum RdpFileRejection: Sendable, Equatable {
  case conflictingPortKeys
  case commandLineOption
  case secretField(String)
  case securityOverride(String)
  case duplicateKey(String)
}

public enum RdpFileError: Error, Sendable, Equatable, AppCoreLocalizedError {
  case fileTooLarge, tooManyLines, lineTooLong, invalidEncoding, invalidField

  public func displayDescription(locale: Locale?) -> String? {
    switch self {
    case .fileTooLarge:
      AppCoreLocalization.string("The RDP file exceeds 64 KB.", locale: locale)
    case .tooManyLines:
      AppCoreLocalization.string("The RDP file exceeds 512 lines.", locale: locale)
    case .lineTooLong:
      AppCoreLocalization.string("An RDP file line exceeds 4096 bytes.", locale: locale)
    case .invalidEncoding:
      AppCoreLocalization.string("The RDP file must use UTF-8 or UTF-16 with a byte order mark.", locale: locale)
    case .invalidField:
      AppCoreLocalization.string("The RDP file contains an invalid field.", locale: locale)
    }
  }
}
