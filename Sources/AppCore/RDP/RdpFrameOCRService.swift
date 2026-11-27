import CoreGraphics
import Foundation
import Vision

public enum RdpFrameOCRError: Error, Equatable, Sendable {
  case noFrameAvailable
  case invalidFramebuffer
  case frameTooLarge
  case cancelled
  case recognitionFailed(String)
}

public struct RdpScreenCaptureOptions: Sendable, Equatable {
  public let regionOfInterest: CGRect?
  public let redactPII: Bool
  public let maxOutputCharacters: Int

  public init(regionOfInterest: CGRect? = nil, redactPII: Bool = false,
              maxOutputCharacters: Int = RdpFrameOCRService.maxOutputCharacters) {
    self.regionOfInterest = regionOfInterest
    self.redactPII = redactPII
    self.maxOutputCharacters = min(RdpFrameOCRService.maxOutputCharacters, max(0, maxOutputCharacters))
  }
}

public struct RdpFrameOCRResult: Sendable, Equatable {
  public let redactedText: String
  public let lineCount: Int
  public let wasTruncated: Bool
  public let hadRedactions: Bool
  public let document: RdpScreenDocument?

  public init(redactedText: String, lineCount: Int, wasTruncated: Bool, hadRedactions: Bool,
              document: RdpScreenDocument? = nil) {
    self.redactedText = redactedText
    self.lineCount = lineCount
    self.wasTruncated = wasTruncated
    self.hadRedactions = hadRedactions
    self.document = document
  }
}

public protocol RdpFrameOCRProviding: Sendable {
  func recognizeText(in framebuffer: RdpFramebuffer) async throws -> RdpFrameOCRResult
  func recognizeDocument(in framebuffer: RdpFramebuffer, options: RdpScreenCaptureOptions) async throws -> RdpScreenDocument
}

public extension RdpFrameOCRProviding {
  func recognizeDocument(in framebuffer: RdpFramebuffer,
                         options: RdpScreenCaptureOptions) async throws -> RdpScreenDocument {
    // A legacy provider cannot guarantee crop confinement.
    guard options.regionOfInterest == nil else { throw RdpFrameOCRError.invalidFramebuffer }
    let result = try await recognizeText(in: framebuffer)
    if let document = result.document {
      return RdpFrameOCRService.makeDocument(tables: document.tables, paragraphs: document.tables.isEmpty && document.paragraphs.isEmpty && !document.plainText.isEmpty
          ? [document.plainText] : document.paragraphs,
        options: options, lineCount: document.lineCount, alreadyTruncated: document.wasTruncated,
        alreadyRedacted: document.hadRedactions, alreadyMasked: document.hadPIIMasking)
    }
    return RdpFrameOCRService.makeDocument(tables: [],
      paragraphs: result.redactedText.isEmpty ? [] : [result.redactedText], options: options,
      lineCount: result.lineCount, alreadyTruncated: result.wasTruncated, alreadyRedacted: result.hadRedactions)
  }
}

public struct RdpFrameOCRService: RdpFrameOCRProviding, Sendable {
  public static let maxPixelDimension = 8192
  public static let maxByteCount = 64 * 1024 * 1024
  public static let maxOutputCharacters = 16_384
  private let outputLimit: Int

  public init(maxOutputCharacters: Int = Self.maxOutputCharacters) {
    outputLimit = max(0, min(maxOutputCharacters, Self.maxOutputCharacters))
  }

  public static func makeCGImage(from framebuffer: RdpFramebuffer) throws -> CGImage {
    let width = framebuffer.width, height = framebuffer.height, row = framebuffer.bytesPerRow
    guard width > 0, height > 0 else { throw RdpFrameOCRError.invalidFramebuffer }
    guard width <= maxPixelDimension, height <= maxPixelDimension, framebuffer.data.count <= maxByteCount else {
      throw RdpFrameOCRError.frameTooLarge
    }
    guard row >= width * 4, row <= Int.max / height, framebuffer.data.count >= row * height else {
      throw RdpFrameOCRError.invalidFramebuffer
    }
    let bitmapInfo: CGBitmapInfo
    switch framebuffer.pixelFormat {
    case .bgra8Unorm:
      bitmapInfo = CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedFirst.rawValue).union(.byteOrder32Little)
    case .rgba8Unorm:
      bitmapInfo = CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedLast.rawValue).union(.byteOrder32Big)
    }
    guard let provider = CGDataProvider(data: framebuffer.data as CFData),
      let image = CGImage(width: width, height: height, bitsPerComponent: 8, bitsPerPixel: 32,
        bytesPerRow: row, space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: bitmapInfo,
        provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent)
    else { throw RdpFrameOCRError.invalidFramebuffer }
    return image
  }

  static func makeCGImage(from framebuffer: RdpFramebuffer, regionOfInterest: CGRect?) throws -> CGImage {
    let image = try makeCGImage(from: framebuffer)
    guard let region = regionOfInterest else { return image }
    let x = region.origin.x, y = region.origin.y, width = region.size.width, height = region.size.height
    guard x >= 0, x < 1, y >= 0, y < 1, width > 0, height > 0,
          x + width <= 1.001, y + height <= 1.001 else { throw RdpFrameOCRError.invalidFramebuffer }
    let pixelWidth = CGFloat(image.width), pixelHeight = CGFloat(image.height)
    // Round inward so pixels outside the selected region cannot enter OCR or the encoded image.
    let left = ceil(x * pixelWidth), top = ceil(y * pixelHeight)
    let right = min(pixelWidth, floor((x + width) * pixelWidth))
    let bottom = min(pixelHeight, floor((y + height) * pixelHeight))
    guard right > left, bottom > top,
          let cropped = image.cropping(to: CGRect(x: left, y: top, width: right - left, height: bottom - top))
    else { throw RdpFrameOCRError.invalidFramebuffer }
    return cropped
  }

  public func recognizeText(in framebuffer: RdpFramebuffer) async throws -> RdpFrameOCRResult {
    let document = try await recognizeDocument(in: framebuffer, options: .init(maxOutputCharacters: outputLimit))
    return .init(redactedText: document.plainText, lineCount: document.lineCount,
      wasTruncated: document.wasTruncated, hadRedactions: document.hadRedactions, document: document)
  }

  public func recognizeDocument(in framebuffer: RdpFramebuffer,
                                options: RdpScreenCaptureOptions) async throws -> RdpScreenDocument {
    guard !Task.isCancelled else { throw RdpFrameOCRError.cancelled }
    let worker = Task.detached(priority: .userInitiated) {
      guard !Task.isCancelled else { throw RdpFrameOCRError.cancelled }
      let image = try Self.makeCGImage(from: framebuffer, regionOfInterest: options.regionOfInterest)
      if #available(macOS 26.0, *), let document = try? await Self.recognizeNative(image, options: options) {
        return document
      }
      guard !Task.isCancelled else { throw RdpFrameOCRError.cancelled }
      return try Self.recognizeLegacy(image, options: options)
    }
    return try await withTaskCancellationHandler {
      let result = try await worker.value
      guard !Task.isCancelled else { throw RdpFrameOCRError.cancelled }
      return result
    } onCancel: {
      worker.cancel()
    }
  }

  @available(macOS 26.0, *)
  private static func recognizeNative(_ image: CGImage, options: RdpScreenCaptureOptions) async throws -> RdpScreenDocument? {
    var request = RecognizeDocumentsRequest()
    let supported = request.supportedRecognitionLanguages
    let languages = ["vi", "en"].compactMap { code in
      let preferred = Locale.Language(identifier: code)
      return supported.first { $0.languageCode == preferred.languageCode }
    }
    if !languages.isEmpty { request.textRecognitionOptions.recognitionLanguages = languages }
    request.textRecognitionOptions.useLanguageCorrection = true
    request.barcodeDetectionOptions.enabled = false
    let documents = try await request.perform(on: image).map(\.document)
    var tables: [RdpScreenTable] = []
    var tableBounds: [CGRect] = []
    for table in documents.flatMap(\.tables) {
      let rows = table.rows
      let columns = table.columns.indices
      let grid = rows.indices.map { row in
        columns.map { column in
          guard let cell = table.cell(row: row, col: column),
                cell.rowRange.lowerBound == row, cell.columnRange.lowerBound == column else { return "" }
          return cell.content.text.transcript
        }
      }
      guard let headers = grid.first, !headers.isEmpty,
            grid.contains(where: { $0.contains(where: { !$0.isEmpty }) }) else { continue }
      tables.append(.init(id: tables.count, headers: headers, rows: Array(grid.dropFirst())))
      tableBounds.append(table.boundingRegion.normalizedPath.boundingBoxOfPath)
    }
    guard !tables.isEmpty else { return nil }
    let paragraphs = documents.flatMap(\.paragraphs).compactMap { paragraph -> String? in
      let bounds = paragraph.boundingRegion.normalizedPath.boundingBoxOfPath
      guard !paragraph.transcript.isEmpty, !tableBounds.contains(where: { $0.contains(bounds) }) else { return nil }
      return paragraph.transcript
    }
    return makeDocument(tables: tables, paragraphs: paragraphs, options: options)
  }

  private static func recognizeLegacy(_ image: CGImage, options: RdpScreenCaptureOptions) throws -> RdpScreenDocument {
    let request = VNRecognizeTextRequest()
    request.recognitionLevel = .accurate
    request.usesLanguageCorrection = true
    if let supported = try? request.supportedRecognitionLanguages() {
      let languages = ["vi-VN", "en-US"].filter { supported.contains($0) }
      if !languages.isEmpty { request.recognitionLanguages = languages }
    }
    do {
      try VNImageRequestHandler(cgImage: image).perform([request])
    } catch {
      throw RdpFrameOCRError.recognitionFailed(error.localizedDescription)
    }
    guard !Task.isCancelled else { throw RdpFrameOCRError.cancelled }
    let observations = (request.results ?? []).compactMap { observation -> RdpOCRTextObservation? in
      guard let candidate = observation.topCandidates(1).first else { return nil }
      let text = candidate.string.trimmingCharacters(in: .whitespacesAndNewlines)
      guard !text.isEmpty else { return nil }
      return .init(text: text, boundingBox: observation.boundingBox, confidence: candidate.confidence)
    }
    let layout = RdpScreenLayoutParser.parse(observations: observations)
    return makeDocument(tables: layout.tables, paragraphs: layout.paragraphs, options: options)
  }

  static func makeDocument(tables: [RdpScreenTable], paragraphs: [String], options: RdpScreenCaptureOptions,
                           lineCount: Int? = nil, alreadyTruncated: Bool = false,
                           alreadyRedacted: Bool = false, alreadyMasked: Bool = false) -> RdpScreenDocument {
    var hadRedactions = alreadyRedacted
    var hadPIIMasking = alreadyMasked
    var wasTruncated = alreadyTruncated
    let totalLines = lineCount ?? paragraphs.reduce(0) { $0 + $1.components(separatedBy: .newlines).count }
      + tables.reduce(0) { $0 + $1.rowCount + 1 }

    func redactSecrets(_ text: String) -> String {
      let safe = AIRedactionFilter.preview(text)
      hadRedactions = hadRedactions || safe != text
      return safe
    }

    func maskPII(_ safe: String) -> String {
      guard options.redactPII else { return safe }
      let masked = RdpScreenPIIRedactor.redact(safe)
      hadPIIMasking = hadPIIMasking || masked.didMask
      return masked.text
    }

    let safeParagraphs = paragraphs.map(redactSecrets)
    let safeTables = tables.map {
      RdpScreenTable(id: $0.id, headers: $0.headers.map(redactSecrets), rows: $0.rows.map { $0.map(redactSecrets) })
    }
    let rawCells = tables.flatMap { $0.headers + $0.rows.flatMap { $0 } }
    let safeCells = safeTables.flatMap { $0.headers + $0.rows.flatMap { $0 } }
    let raw = (paragraphs + rawCells).joined(separator: "\n")
    let safe = (safeParagraphs + safeCells).joined(separator: "\n")
    let splitCellSecret = zip(tables, safeTables).contains { rawTable, safeTable in
      zip([rawTable.headers] + rawTable.rows, [safeTable.headers] + safeTable.rows).contains { rawRow, safeRow in
        AIRedactionFilter.preview(rawRow.joined(separator: " ")) != safeRow.joined(separator: " ")
      }
    }
    func normalized(_ text: String) -> String {
      text.split(whereSeparator: \.isWhitespace).joined(separator: " ")
        .replacingOccurrences(of: #"\bapi +key(?= *[:=])"#, with: "api_key",
          options: [.regularExpression, .caseInsensitive])
    }

    func revealsSplitSecret(_ raw: String, _ safe: String) -> Bool {
      AIRedactionFilter.preview(normalized(raw)) != normalized(safe)
    }

    let lines = zip(paragraphs + rawCells, safeParagraphs + safeCells).flatMap { raw, safe in
      let lines = raw.components(separatedBy: .newlines)
      return lines.filter { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
        .map { ($0, lines.count == 1 ? safe : redactSecrets($0)) }
    }
    let splitAdjacentSecret = zip(lines, lines.dropFirst()).contains { first, second in
      let (rawA, safeA) = first
      let (rawB, safeB) = second
      let continuation = rawB.trimmingCharacters(in: .whitespacesAndNewlines)
      let joined = rawA + rawB
      let redactedJoin = AIRedactionFilter.preview(joined)
      var ending = safeA[...]
      while let last = ending.last, last.isWhitespace || "\"',;}])".contains(last) {
        if ending.hasSuffix("[REDACTED]") { break }
        ending = ending.dropLast()
      }
      return (safeA != rawA && ending.hasSuffix("[REDACTED]")
        && !continuation.isEmpty && !continuation.contains(where: \.isWhitespace))
        // Joining can also erase a credential label's leading word boundary.
        || (redactedJoin != joined && redactedJoin != safeA + safeB)
        || AIRedactionFilter.preview(rawA + " " + rawB) != safeA + " " + safeB
        || revealsSplitSecret(rawA + " " + rawB, safeA + " " + safeB)
    }
    if splitCellSecret || AIRedactionFilter.preview(raw) != safe
      || splitAdjacentSecret || revealsSplitSecret(raw, safe) {
      // A credential spans OCR fragments. Withhold the fragments across all representations.
      let placeholder = "[REDACTED]"
      return .init(tables: [], paragraphs: [placeholder], plainText: String(placeholder.prefix(options.maxOutputCharacters)),
        regionOfInterest: options.regionOfInterest, wasTruncated: wasTruncated || placeholder.count > options.maxOutputCharacters,
        hadRedactions: true, hadPIIMasking: hadPIIMasking, lineCount: totalLines)
    }

    let maskedParagraphs = safeParagraphs.map(maskPII)
    let maskedTables = safeTables.map {
      RdpScreenTable(id: $0.id, headers: $0.headers.map(maskPII), rows: $0.rows.map { $0.map(maskPII) })
    }
    let structured = (maskedParagraphs + maskedTables.map { $0.toMarkdown() }).joined(separator: "\n\n")
    let text = maskPII(redactSecrets(structured))
    wasTruncated = wasTruncated || text.count > options.maxOutputCharacters
    return .init(tables: maskedTables, paragraphs: maskedParagraphs, plainText: String(text.prefix(options.maxOutputCharacters)),
      regionOfInterest: options.regionOfInterest, wasTruncated: wasTruncated,
      hadRedactions: hadRedactions, hadPIIMasking: hadPIIMasking, lineCount: totalLines)
  }
}
