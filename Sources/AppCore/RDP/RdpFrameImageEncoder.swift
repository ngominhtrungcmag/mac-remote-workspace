import CoreGraphics
import CryptoKit
import Foundation
import ImageIO
import UniformTypeIdentifiers

public struct RdpEncodedFrameImage: Sendable, Equatable {
  public let data: Data
  public let mimeType: String
  public let width: Int
  public let height: Int
  public let sha256Hex: String
  public var byteCount: Int { data.count }
}

public enum RdpFrameImageFormat: String, Sendable, Equatable {
  case jpeg, png
}

public enum RdpFrameImageEncoder {
  public static let maxDimension = 1600
  public static let maxEncodedBytes = 1_048_576

  public static func encode(_ framebuffer: RdpFramebuffer, regionOfInterest: CGRect? = nil,
                            format: RdpFrameImageFormat = .jpeg, maxDimension: Int = Self.maxDimension,
                            maxBytes: Int = Self.maxEncodedBytes) throws -> RdpEncodedFrameImage {
    guard maxDimension > 0, maxBytes > 0 else { throw RdpFrameOCRError.invalidFramebuffer }
    let source = try RdpFrameOCRService.makeCGImage(from: framebuffer, regionOfInterest: regionOfInterest)
    let type: UTType = format == .jpeg ? .jpeg : .png
    let colorSpace = CGColorSpace(name: CGColorSpace.sRGB) ?? CGColorSpaceCreateDeviceRGB()
    let sourceDimension = max(source.width, source.height)
    let byteLimit = min(maxBytes, maxEncodedBytes)
    var dimension = min(maxDimension, Self.maxDimension, sourceDimension)
    while true {
      let scale = Double(dimension) / Double(sourceDimension)
      let width = max(1, Int((Double(source.width) * scale).rounded()))
      let height = max(1, Int((Double(source.height) * scale).rounded()))
      guard let context = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8,
        bytesPerRow: 0, space: colorSpace, bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)
      else { throw RdpFrameOCRError.invalidFramebuffer }
      context.interpolationQuality = .high
      context.draw(source, in: CGRect(x: 0, y: 0, width: width, height: height))
      guard let image = context.makeImage() else { throw RdpFrameOCRError.invalidFramebuffer }
      for quality in format == .jpeg ? [0.85, 0.60, 0.35] : [1.0] {
        let buffer = NSMutableData()
        guard let destination = CGImageDestinationCreateWithData(buffer, type.identifier as CFString, 1, nil)
        else { throw RdpFrameOCRError.invalidFramebuffer }
        CGImageDestinationAddImage(destination, image, [kCGImageDestinationLossyCompressionQuality: quality] as CFDictionary)
        guard CGImageDestinationFinalize(destination) else { throw RdpFrameOCRError.invalidFramebuffer }
        if buffer.length <= byteLimit {
          let data = buffer as Data
          let digest = SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
          return .init(data: data, mimeType: format == .jpeg ? "image/jpeg" : "image/png",
            width: width, height: height, sha256Hex: digest)
        }
      }
      guard dimension > 1 else { throw RdpFrameOCRError.frameTooLarge }
      dimension = max(1, dimension * 3 / 4)
    }
  }
}
