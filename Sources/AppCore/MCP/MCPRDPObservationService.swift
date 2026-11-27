import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

struct MCPRDPObservationService {
  enum CaptureError: String, Error {
    case invalidRequest = "INVALID_REQUEST"
    case rateLimited = "RATE_LIMITED"
    case unavailable = "FRAME_UNAVAILABLE"
    case encodingFailed = "FRAME_ENCODING_FAILED"
  }

  struct Options: Sendable {
    let maxWidth: Int
    let format: UTType

    init(arguments: MCPJSONValue) throws {
      guard let members = arguments.objectValue,
            members.allSatisfy({ ["sessionId", "epoch", "max_width", "format"].contains($0.key) })
      else { throw CaptureError.invalidRequest }
      if let width = arguments["max_width"] {
        guard let value = width.intValue else { throw CaptureError.invalidRequest }
        maxWidth = min(1920, max(320, value))
      } else {
        maxWidth = 1280
      }
      switch arguments["format"] ?? "png" {
      case "png": format = .png
      case "jpeg": format = .jpeg
      default: throw CaptureError.invalidRequest
      }
    }
  }

  private var lastCapture: [UUID: UInt64] = [:]
  let clock: any MCPMonotonicClock

  mutating func reserve(sessionID: UUID) throws {
    let now = clock.nowNanoseconds()
    if let previous = lastCapture[sessionID], now < previous || now - previous < 1_000_000_000 {
      throw CaptureError.rateLimited
    }
    lastCapture = lastCapture.filter { now < $0.value || now - $0.value < 1_000_000_000 }
    lastCapture[sessionID] = now
  }

  static func encode(_ frame: RdpFramebuffer, options: Options) throws -> MCPToolResult {
    let (rowSize, rowOverflow) = frame.width.multipliedReportingOverflow(by: 4)
    let (byteCount, byteOverflow) = frame.bytesPerRow.multipliedReportingOverflow(by: frame.height)
    guard frame.width > 0, frame.height > 0, !rowOverflow, !byteOverflow,
          frame.bytesPerRow >= rowSize, frame.data.count >= byteCount,
          let provider = CGDataProvider(data: frame.data as CFData) else { throw CaptureError.encodingFailed }
    let colorSpace = CGColorSpaceCreateDeviceRGB()
    let layout: CGBitmapInfo = frame.pixelFormat == .bgra8Unorm
      ? [.byteOrder32Little, CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipFirst.rawValue)]
      : [.byteOrder32Big, CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipLast.rawValue)]
    guard let source = CGImage(
      width: frame.width, height: frame.height, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: frame.bytesPerRow,
      space: colorSpace, bitmapInfo: layout, provider: provider, decode: nil, shouldInterpolate: true, intent: .defaultIntent
    ) else { throw CaptureError.encodingFailed }

    var width = min(options.maxWidth, frame.width)
    while true {
      let height = max(1, Int((Double(frame.height) * Double(width) / Double(frame.width)).rounded()))
      guard height <= 8192, let context = CGContext(
        data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
        space: colorSpace, bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue
      ) else { throw CaptureError.encodingFailed }
      context.interpolationQuality = .high
      context.draw(source, in: CGRect(x: 0, y: 0, width: width, height: height))
      let data = NSMutableData()
      guard let image = context.makeImage(),
            let destination = CGImageDestinationCreateWithData(data as CFMutableData, options.format.identifier as CFString, 1, nil)
      else { throw CaptureError.encodingFailed }
      CGImageDestinationAddImage(destination, image, [kCGImageDestinationLossyCompressionQuality: 0.8] as CFDictionary)
      guard CGImageDestinationFinalize(destination) else { throw CaptureError.encodingFailed }
      // The socket and helper cap replies at 1 MiB. A 64 KiB request ID can triple in size when escaped.
      if data.length <= 630_000 {
        return .init(content: [
          ["type": "image", "data": .string((data as Data).base64EncodedString()),
           "mimeType": .string(options.format == .png ? "image/png" : "image/jpeg")],
        ])
      }
      guard width > 1 else { throw CaptureError.encodingFailed }
      width = max(1, width * 3 / 4)
    }
  }
}
