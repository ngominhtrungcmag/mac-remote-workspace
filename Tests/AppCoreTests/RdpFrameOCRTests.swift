import XCTest
import CoreGraphics
import CoreText
import CryptoKit
import ImageIO
@testable import AppCore

final class RdpFrameOCRTests: XCTestCase, @unchecked Sendable {
  func testInvalidFrames() throws {
    for frame in [
      RdpFramebuffer(width: 0, height: 1, bytesPerRow: 4, data: Data()),
      RdpFramebuffer(width: 2, height: 1, bytesPerRow: 4, data: Data(count: 8)),
      RdpFramebuffer(width: 2, height: 2, bytesPerRow: 8, data: Data(count: 15)),
      RdpFramebuffer(width: 8193, height: 1, bytesPerRow: 32772, data: Data())
    ] {
      XCTAssertThrowsError(try RdpFrameOCRService.makeCGImage(from: frame))
    }
  }

  func testRecognitionRedactsAndTruncates() async throws {
    let frame = render([
      ("ERROR 0x80070005 Access Denied", 140), ("Authorization: Bearer sk-canary-secret-1234567890", 65)
    ])
    let result = try await RdpFrameOCRService().recognizeText(in: frame)
    XCTAssertTrue(result.redactedText.contains("ERROR"))
    XCTAssertFalse(result.redactedText.contains("sk-canary-secret-1234567890"))
    XCTAssertTrue(result.hadRedactions)
    let truncated = try await RdpFrameOCRService(maxOutputCharacters: 10).recognizeText(in: frame)
    XCTAssertTrue(truncated.wasTruncated)
    XCTAssertLessThanOrEqual(truncated.redactedText.count, 10)
  }

  func testCancellation() async throws {
    let task = Task {
      withUnsafeCurrentTask { $0?.cancel() }
      return try await RdpFrameOCRService().recognizeText(in: RdpFramebuffer(width: 0, height: 0, bytesPerRow: 0, data: Data()))
    }
    do {
      _ = try await task.value
      XCTFail("Cancelled OCR returned a result")
    } catch {
      XCTAssertTrue(error is CancellationError || (error as? RdpFrameOCRError) == .cancelled)
    }
  }

  func testSpatialTableAndQuery() throws {
    let headers = ["Mã phiếu", "Họ tên", "CCCD", "Điện thoại", "Tên khoa", "Bác sĩ"]
    let rows = [
      ["01", "An | Bình", "012345678901", "0939906123", "Khoa Nội", "A"],
      ["02", "Bình, An", "", "", "Khoa Ngoại", "B"],
      ["03", "Chi", "", "", "Khoa Ngoại", ""],
    ]
    let lines = [["Hồ sơ bệnh án"], headers] + rows + [["Tổng số: 3"]]
    let observations = lines.enumerated().flatMap { row, cells in
      cells.enumerated().compactMap { column, text in
        text.isEmpty ? nil : RdpOCRTextObservation(text: text,
          boundingBox: CGRect(x: 0.05 + Double(column) * 0.15, y: 0.9 - Double(row) * 0.04,
            width: 0.12, height: 0.025), confidence: 1)
      }
    }
    let parsed = RdpScreenLayoutParser.parse(observations: Array(observations.reversed()))
    XCTAssertEqual(parsed.paragraphs, ["Hồ sơ bệnh án", "Tổng số: 3"])
    XCTAssertEqual(parsed.tables.count, 1)
    let table = try XCTUnwrap(parsed.tables.first)
    XCTAssertEqual(table.headers, headers)
    XCTAssertEqual(table.rows, rows)
    XCTAssertTrue(table.toMarkdown().contains(#"An \| Bình"#))
    XCTAssertEqual(table.toCSV(), [
      headers.joined(separator: ","), "01,An | Bình,012345678901,0939906123,Khoa Nội,A",
      #"02,"Bình, An",,,Khoa Ngoại,B"#, "03,Chi,,,Khoa Ngoại,"
    ].joined(separator: "\r\n"))
    let results = RdpScreenLayoutParser.query(tables: parsed.tables,
      query: .init(column: "TEN KHOA", equals: "khoa ngoại", limit: 1))
    XCTAssertEqual(results.first?.matchCount, 2)
    XCTAssertEqual(results.first?.matchedRows, [rows[1]])
    XCTAssertEqual(results.first?.wasCapped, true)
    XCTAssertEqual(RdpScreenLayoutParser.query(tables: parsed.tables,
      query: .init(contains: "KHOA NỘI")).first?.matchCount, 1)
    let similarHeaders = [RdpScreenTable(id: 0, headers: ["Khoa Nội", "Khoa Ngoại"], rows: [["1", "2"]])]
    XCTAssertTrue(RdpScreenLayoutParser.query(tables: similarHeaders,
      query: .init(column: "Khoa Ngoại", equals: "1")).first?.matchedRows.isEmpty == true)
  }

  func testVietnameseRecognitionAndCrop() async throws {
    let frame = render([("Hồ sơ bệnh án", 310), ("Khoa Ngoại", 215), ("Khoa Nội", 65)], height: 390)
    let service = RdpFrameOCRService()
    let full = try await service.recognizeDocument(in: frame, options: .init())
    XCTAssertTrue(full.plainText.contains("Hồ sơ bệnh án"), full.plainText)
    XCTAssertTrue(full.plainText.contains("Khoa Ngoại"), full.plainText)
    XCTAssertTrue(full.plainText.contains("Khoa Nội"), full.plainText)
    let region = CGRect(x: 0, y: 0, width: 0.5, height: 0.6)
    let cropped = try await service.recognizeDocument(in: frame, options: .init(regionOfInterest: region))
    XCTAssertTrue(cropped.plainText.contains("Khoa Ngoại"), cropped.plainText)
    XCTAssertFalse(cropped.plainText.contains("Khoa Nội"))
    XCTAssertEqual(cropped.regionOfInterest, region)
    for invalid in [CGRect(x: 0.8, y: 0, width: 0.3, height: 1),
                    CGRect(x: 0.5, y: 0, width: -0.1, height: 1), .zero, .infinite] {
      do {
        _ = try await service.recognizeDocument(in: frame, options: .init(regionOfInterest: invalid))
        XCTFail("Accepted invalid crop")
      } catch {
        XCTAssertEqual(error as? RdpFrameOCRError, .invalidFramebuffer)
      }
    }
  }

  func testPIIMasking() {
    let text = "CCCD: 012345678901 | CMND 123 456 789 | 0939906123 | +84 93-990.6123 | 123456789@example.com | 123456789"
    let masked = RdpScreenPIIRedactor.redact(text)
    XCTAssertTrue(masked.didMask)
    XCTAssertEqual(masked.text, "CCCD: [REDACTED_ID] | CMND [REDACTED_ID] | [REDACTED_PHONE] | [REDACTED_PHONE] | [REDACTED_EMAIL] | [REDACTED_ID]")
    let ordinary = (1...36).map { String(format: "%02d", $0) }.joined(separator: " | ") +
      " | 01/01/2026 | Khoa Ngoại: 2 | Khoa Nội: 1 | 1234 5678 9012"
    XCTAssertFalse(RdpScreenPIIRedactor.redact(ordinary).didMask)
    XCTAssertEqual(RdpScreenPIIRedactor.redact(ordinary).text, ordinary)
  }

  func testDocumentRedactionAcrossRepresentations() throws {
    let table = RdpScreenTable(id: 0, headers: ["CCCD", "Contact", "Credentials"],
      rows: [["012345678901", "user@example.com", "password: fixture-value"]])
    let unmasked = RdpFrameOCRService.makeDocument(tables: [table], paragraphs: [], options: .init())
    XCTAssertTrue(unmasked.hadRedactions)
    XCTAssertFalse(unmasked.hadPIIMasking)
    XCTAssertEqual(unmasked.tables.first?.rows.first, ["012345678901", "user@example.com", "password: [REDACTED]"])

    let masked = RdpFrameOCRService.makeDocument(tables: [table], paragraphs: ["Call 0939906123"],
      options: .init(redactPII: true))
    XCTAssertTrue(masked.hadRedactions)
    XCTAssertTrue(masked.hadPIIMasking)
    XCTAssertEqual(masked.tables.first?.rows.first,
      ["[REDACTED_ID]", "[REDACTED_EMAIL]", "password: [REDACTED]"])
    XCTAssertEqual(masked.paragraphs, ["Call [REDACTED_PHONE]"])
    XCTAssertTrue(masked.plainText.contains("| [REDACTED_ID] | [REDACTED_EMAIL] | password: [REDACTED] |"))
    XCTAssertEqual(masked.compactSummary(maxCharacters: 5).count, 5)

    let splitKey = RdpFrameOCRService.makeDocument(tables: [],
      paragraphs: ["-----BEGIN PRIVATE KEY-----", "fixture-key-body", "-----END PRIVATE KEY-----"],
      options: .init())
    XCTAssertTrue(splitKey.hadRedactions)
    XCTAssertFalse(splitKey.plainText.contains("fixture-key-body"))
    XCTAssertFalse(splitKey.paragraphs.joined().contains("fixture-key-body"))

    let splitCredentials = RdpScreenTable(id: 0, headers: ["Label", "Value"], rows: [["Password:", "fixture-password"]])
    let splitCell = RdpFrameOCRService.makeDocument(tables: [splitCredentials], paragraphs: [], options: .init())
    XCTAssertTrue(splitCell.hadRedactions)
    XCTAssertFalse(splitCell.plainText.contains("fixture-password"))
    XCTAssertTrue(splitCell.tables.isEmpty)
  }

  func testSplitSecretsAcrossUnindentedFragments() {
    let fixtures: [(paragraphs: [String], tables: [RdpScreenTable])] = [
      (["Password:", "fixture-secret-value"], []),
      (["API Key:", "fixture-key-value"], []),
      (["Authorization: Bearer", "fixture-bearer-value"], []),
      (["Password:"], [.init(id: 0, headers: ["fixture-secret-value"], rows: [])]),
      (["Authorization: Bearer sk-abc123456", "wrappedSecretTail789"], []),
      (["Authorization: Bearer sk-abc123456\nwrappedTailInsideParagraph"], []),
      (["Authorization: Bearer sk-abc123456\n   \nwrappedAfterSpaces"], []),
      (["Authorization: Bearer sk-abc123456", "   ", "wrappedAfterSpaceCell"], []),
      (["Authorization: Bearer sk-abc123456"],
        [.init(id: 0, headers: ["   ", "wrappedAfterSpaceCell"], rows: [])]),
      (["\"api_key\": \"sk-abc123456\"", "wrappedJsonTail789"], []),
      (["\"api_key\": \"sk-abc123456\"\nwrappedJsonTail789"], []),
      (["{\"api_key\": \"sk-abc123456\"}]\nwrappedJsonTail789"], []),
      ([], [.init(id: 0, headers: ["Value"], rows: [["token=abc123\nwrappedCellTail"]])]),
      ([], [.init(id: 0, headers: ["Label", "Value"], rows: [["token=abc123", "tail456"]])]),
      (["password=fixture-value!"], [.init(id: 0, headers: ["tail456"], rows: [])])
    ]
    for fixture in fixtures {
      let document = RdpFrameOCRService.makeDocument(tables: fixture.tables,
        paragraphs: fixture.paragraphs, options: .init())
      XCTAssertTrue(document.hadRedactions)
      XCTAssertEqual(document.plainText, "[REDACTED]")
      XCTAssertEqual(document.paragraphs, ["[REDACTED]"])
      XCTAssertTrue(document.tables.isEmpty)
    }
  }

  func testCSVNeutralizesFormulaPrefixesInHeadersAndRows() {
    let cells = ["=SUM(A1:A2)", "  +fixture", "-2+3", "@SUM(1,2)", "\t=1+1", " \rvalue",
      "-42", "2026-11-27", "Khoa Ngoại"]
    let table = RdpScreenTable(id: 0, headers: cells, rows: [cells])
    let expected = "'=SUM(A1:A2),'  +fixture,'-2+3,\"'@SUM(1,2)\",'\t=1+1,\"' \rvalue\",'-42,2026-11-27,Khoa Ngoại"
    XCTAssertEqual(table.toCSV(), expected + "\r\n" + expected)
  }

  func testCSVNeutralizesUnicodeAndControlFormulaPrefixesInHeadersAndRows() {
    let cells = ["\n=SUM(A1)", "\t+1", "  ＝1+1", "＋cmd", "－2+3", "＠SUM(1,2)",
      "\u{00A0}\u{0001}=2"]
    let table = RdpScreenTable(id: 0, headers: cells, rows: [cells])
    let expected = "\"'\n=SUM(A1)\",'\t+1,'  ＝1+1,'＋cmd,'－2+3,\"'＠SUM(1,2)\",'\u{00A0}\u{0001}=2"
    XCTAssertEqual(table.toCSV(), expected + "\r\n" + expected)
  }

  func testImageEncoding() throws {
    let frame = render([("Khoa Ngoại", 140)], width: 2000)
    let jpeg = try RdpFrameImageEncoder.encode(frame)
    XCTAssertEqual(jpeg.mimeType, "image/jpeg")
    XCTAssertEqual(jpeg.width, 1600)
    XCTAssertEqual(jpeg.height, 176)
    XCTAssertEqual(Array(jpeg.data.prefix(2)), [0xff, 0xd8])
    XCTAssertEqual(jpeg.sha256Hex, SHA256.hash(data: jpeg.data).map { String(format: "%02x", $0) }.joined())
    XCTAssertEqual(jpeg.sha256Hex, try RdpFrameImageEncoder.encode(frame).sha256Hex)

    let png = try RdpFrameImageEncoder.encode(frame, regionOfInterest: CGRect(x: 0, y: 0, width: 0.5, height: 0.5),
      format: .png)
    XCTAssertEqual(png.mimeType, "image/png")
    let source = try XCTUnwrap(CGImageSourceCreateWithData(png.data as CFData, nil))
    let image = try XCTUnwrap(CGImageSourceCreateImageAtIndex(source, 0, nil))
    XCTAssertEqual(image.width, 1000)
    XCTAssertEqual(image.height, 110)
    let fractional = try RdpFrameImageEncoder.encode(frame,
      regionOfInterest: CGRect(x: 0.00025, y: 0, width: 0.1, height: 0.5), format: .png)
    XCTAssertEqual(fractional.width, 199)
    let capped = try RdpFrameImageEncoder.encode(frame, format: .png, maxBytes: 512)
    XCTAssertLessThanOrEqual(capped.byteCount, 512)
    XCTAssertLessThan(capped.width, 1600)
    XCTAssertThrowsError(try RdpFrameImageEncoder.encode(frame, maxBytes: 1))
    XCTAssertThrowsError(try RdpFrameImageEncoder.encode(.init(width: 8193, height: 1,
      bytesPerRow: 32772, data: Data()))) { error in
      XCTAssertEqual(error as? RdpFrameOCRError, .frameTooLarge)
    }
    XCTAssertThrowsError(try RdpFrameImageEncoder.encode(.init(width: 2, height: 2,
      bytesPerRow: Int.max, data: Data()))) { error in
      XCTAssertEqual(error as? RdpFrameOCRError, .invalidFramebuffer)
    }
  }

  private func render(_ lines: [(String, Int)], width: Int = 1600, height: Int = 220) -> RdpFramebuffer {
    let row = width * 4
    var data = Data(count: row * height)
    data.withUnsafeMutableBytes { buffer in
      let context = CGContext(data: buffer.baseAddress, width: width, height: height, bitsPerComponent: 8,
        bytesPerRow: row, space: CGColorSpaceCreateDeviceRGB(),
        bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue)!
      context.setFillColor(CGColor.white)
      context.fill(CGRect(x: 0, y: 0, width: width, height: height))
      let font = CTFontCreateWithName("Helvetica" as CFString, 42, nil)
      for (text, y) in lines {
        let attributed = NSAttributedString(string: text, attributes: [NSAttributedString.Key(kCTFontAttributeName as String): font, NSAttributedString.Key(kCTForegroundColorAttributeName as String): CGColor.black])
        context.textPosition = CGPoint(x: 30, y: y)
        CTLineDraw(CTLineCreateWithAttributedString(attributed), context)
      }
    }
    return RdpFramebuffer(width: width, height: height, bytesPerRow: row, data: data)
  }
}
