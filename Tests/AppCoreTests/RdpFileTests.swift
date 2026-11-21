import XCTest
@testable import AppCore

final class RdpFileTests: XCTestCase {
  private func parse(_ text: String) throws -> RdpFileParseResult {
    try RdpFile.parse(Data(text.utf8))
  }

  func testWindowsSampleAndRoundTrip() throws {
    let text = """
    full address:s:[::1]:3390
    username:s:alice
    domain:s:WORK
    desktopwidth:i:1920
    desktopheight:i:1080
    screen mode id:i:2
    use multimon:i:1
    smart sizing:i:1
    dynamic resolution:i:0
    session bpp:i:32
    audiomode:i:0
    redirectclipboard:i:1
    drivestoredirect:s:C:\\;D:\\
    gatewayhostname:s:gateway.example.com
    gatewayusagemethod:i:2
    administrative session:i:1
    autoreconnection enabled:i:1
    connection type:i:6
    networkautodetect:i:1
    """
    let result = try parse(text)
    XCTAssertEqual(result.file.host, "::1")
    XCTAssertEqual(result.file.port, 3390)
    XCTAssertEqual(result.file.username, "alice")
    XCTAssertEqual(result.file.requestsDriveRedirection, true)
    XCTAssertEqual(result.file.audioMode, .local)
    XCTAssertTrue(result.ignoredKeys.isEmpty)
    XCTAssertTrue(result.rejections.isEmpty)
    let expectedExport = try parse(text.components(separatedBy: "\n")
      .filter { !$0.hasPrefix("drivestoredirect:") }.joined(separator: "\n")).file
    XCTAssertEqual(try RdpFile.parse(result.file.export()).file, expectedExport)
    let exported = String(decoding: result.file.export(), as: UTF8.self)
    XCTAssertFalse(exported.contains("C:"))
    XCTAssertTrue(exported.contains("\r\n"))
    XCTAssertEqual(result.file.export(), result.file.export())
    let options = result.file.connectionOptions(base: .init(retina: false, networkProfile: .lan))
    XCTAssertEqual(options, .init(displayMode: .fullHD, retina: false, networkProfile: .lan))
    XCTAssertEqual(try parse("desktopwidth:i:1000\ndesktopheight:i:800").file
      .connectionOptions(base: .init(displayMode: .qhd)).displayMode, .window)
  }

  func testEncodingsAndLineEndings() throws {
    let text = "full address:s:server.example.com\r\nserver port:i:3391\r\n"
    let expected = try parse(text).file
    for (bom, encoding) in [(Data([0xff, 0xfe]), String.Encoding.utf16LittleEndian),
                            (Data([0xfe, 0xff]), String.Encoding.utf16BigEndian)] {
      let bytes = try XCTUnwrap(text.data(using: encoding))
      XCTAssertEqual(try RdpFile.parse(bom + bytes).file, expected)
    }
    XCTAssertEqual(expected.port, 3391)
    XCTAssertEqual(try RdpFile.parse(Data([0xef, 0xbb, 0xbf]) + Data(text.utf8)).file, expected)
  }

  func testSecretCanariesAndCommandOptionsAreNeverRetained() throws {
    let canary = "CANARY_PASSWORD_9x"
    for key in ["password", "password 51", "gatewaypassword", "gatewayaccesstoken", "customsecret", "mytoken"] {
      let result = try parse("\(key):s:\(canary)")
      XCTAssertFalse(result.rejections.isEmpty)
      XCTAssertFalse(String(describing: result).contains(canary))
      XCTAssertFalse(String(decoding: result.file.export(), as: UTF8.self).contains(canary))
    }
    for line in ["/p:\(canary)", "-password \(canary)", "  /v:host"] {
      let result = try parse(line)
      XCTAssertFalse(result.rejections.isEmpty)
      XCTAssertFalse(String(describing: result).contains(canary))
    }
    XCTAssertThrowsError(try parse("username:s:\(canary)\u{0}")) {
      XCTAssertFalse(String(describing: $0).contains(canary))
    }
  }

  func testUnsafeAndUnknownKeysAreIgnored() throws {
    let keys = ["remoteapplicationprogram", "remoteapplicationcmdline", "alternate shell", "shell working directory",
      "usbdevicestoredirect", "camerastoredirect", "devicestoredirect", "redirectprinters", "redirectsmartcards",
      "redirectcomports", "redirectwebauthn", "kdcproxyname", "loadbalanceinfo", "unknown"]
    for key in keys {
      let result = try parse("\(key):s:dangerous")
      XCTAssertEqual(result.ignoredKeys, [key])
      XCTAssertTrue(result.file.export().isEmpty)
    }
    XCTAssertEqual(try parse("blob:b:abcdef").ignoredKeys, ["blob"])
    for line in ["authentication level:i:0", "authentication level:i:2", "enablecredsspsupport:i:0"] {
      let result = try parse(line)
      XCTAssertFalse(result.rejections.isEmpty)
      XCTAssertTrue(result.file.export().isEmpty)
    }
  }

  func testHostAndGatewayValidation() throws {
    for host in ["-option", "user@host", "host/path", "host?query", "host name", " host", "host\t", "rdp://host", "host:0", "host:65536"] {
      for key in ["full address", "gatewayhostname"] {
        XCTAssertThrowsError(try parse("\(key):s:\(host)"), host)
      }
    }
    XCTAssertEqual(try parse("gatewayhostname:s:gateway:443").file.gatewayHostname, "gateway:443")
  }

  func testRangesTypesAndIdentityValidation() throws {
    for line in ["desktopwidth:i:199", "desktopheight:i:8193", "session bpp:i:8", "server port:i:0",
      "server port:i:65536", "screen mode id:i:0", "audiomode:i:3", "use multimon:i:2",
      "connection type:i:8", "gatewayusagemethod:i:5", "desktopwidth:s:1920", "username:i:1",
      "desktopwidth:i:99999999999999999999999", "domain:s:bad\u{0}", "username:s:" + String(repeating: "a", count: 257)] {
      XCTAssertThrowsError(try parse(line), line)
    }
    for bpp in [15, 16, 24, 32] { XCTAssertEqual(try parse("session bpp:i:\(bpp)").file.sessionBpp, bpp) }
  }

  func testDuplicatesLastWinsAndConsoleAlias() throws {
    let result = try parse("USERNAME:s:first\nusername:s:last\nadministrative session:i:0\nconnect to console:i:1")
    XCTAssertEqual(result.file.username, "last")
    XCTAssertEqual(result.file.administrativeSession, true)
    XCTAssertTrue(result.rejections.contains(.duplicateKey("username")))
    XCTAssertEqual(try RdpFile.parse(result.file.export()).file, result.file)
  }

  func testAddressPortPrecedenceIndependentOfOrder() throws {
    for lines in [["full address:s:host:3390", "server port:i:3391"],
                  ["server port:i:3391", "full address:s:host:3390"]] {
      let result = try parse(lines.joined(separator: "\n"))
      XCTAssertEqual(result.file.port, 3390)
      XCTAssertTrue(result.rejections.contains(.conflictingPortKeys))
      XCTAssertEqual(result.ignoredKeys, ["server port"])
    }
    for lines in [["full address:s:host", "server port:i:3391"],
                  ["server port:i:3391", "full address:s:host"]] {
      XCTAssertEqual(try parse(lines.joined(separator: "\n")).file.port, 3391)
    }
    XCTAssertNil(try parse("full address:s:old:3390\nfull address:s:new").file.port)
    XCTAssertTrue(try parse("full address:s:host:3390\nserver port:i:3390").rejections.isEmpty)
  }

  func testExportOmitsDriveRedirection() throws {
    let result = try parse("drivestoredirect:s:D:\\")
    XCTAssertEqual(result.file.requestsDriveRedirection, true)
    XCTAssertFalse(String(decoding: result.file.export(), as: UTF8.self).contains("drivestoredirect"))
    XCTAssertNil(try RdpFile.parse(result.file.export()).file.requestsDriveRedirection)
  }

  func testLimitsAndMalformedBytes() throws {
    XCTAssertThrowsError(try RdpFile.parse(Data(repeating: 65, count: 65_537)))
    XCTAssertThrowsError(try parse(String(repeating: "a", count: 4097)))
    XCTAssertThrowsError(try parse(String(repeating: "\n", count: 10_000)))
    XCTAssertNoThrow(try parse(String(repeating: "\n", count: 511)))
    XCTAssertThrowsError(try parse(String(repeating: "\n", count: 513)))
    for bytes: [UInt8] in [[0xff], [0xff, 0xfe, 0x00], [0xfe, 0xff, 0xd8, 0x00], [0xc0, 0xaf]] {
      XCTAssertThrowsError(try RdpFile.parse(Data(bytes)), "\(bytes)")
    }
    var seed: UInt64 = 12345
    for length in 0..<256 {
      let bytes = (0..<length).map { _ -> UInt8 in
        seed = seed &* 6364136223846793005 &+ 1
        return UInt8(truncatingIfNeeded: seed >> 32)
      }
      _ = try? RdpFile.parse(Data(bytes))
    }
  }
}
