import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers
import os

public struct MCPRDPObservationRecord: Equatable, Sendable {
  public let observationID: UUID
  public let peerID: UUID
  public let grantID: UUID
  public let sessionID: UUID
  public let epoch: UUID
  public let geometryGeneration: UInt64
  public let contentGeneration: UInt64
  public let width: Int
  public let height: Int
  public let remoteWidth: Int
  public let remoteHeight: Int
  public let mimeType: String
  public let capturedAt: Date
  public let capturedAtMonotonic: UInt64

  var metadata: MCPJSONValue {
    [
      "observationId": .string(observationID.uuidString), "grantId": .string(grantID.uuidString),
      "sessionId": .string(sessionID.uuidString), "epoch": .string(epoch.uuidString),
      "capturedAt": .string(capturedAt.ISO8601Format()),
      "geometryGeneration": .number(String(geometryGeneration)), "contentGeneration": .number(String(contentGeneration)),
      "width": .number(String(width)), "height": .number(String(height)),
      "remoteWidth": .number(String(remoteWidth)), "remoteHeight": .number(String(remoteHeight)),
      "mimeType": .string(mimeType), "untrusted": true,
    ]
  }
}

struct MCPRDPObservationService {
  struct EncodedScreenshot: Sendable {
    let result: MCPToolResult
    let width: Int
    let height: Int
    let remoteWidth: Int
    let remoteHeight: Int
    let mimeType: String
  }

  private struct Key: Hashable {
    let peerID: UUID
    let sessionID: UUID
  }

  private var latest: [Key: MCPRDPObservationRecord] = [:]
  private var fences: [Key: OSAllocatedUnfairLock<Bool>] = [:]
  var grantIDs: Set<UUID> { Set(latest.values.map(\.grantID)) }

  #if DEBUG
  var countForTesting: Int { latest.count }
  #endif

  private func isFresh(_ record: MCPRDPObservationRecord, now: UInt64) -> Bool {
    now >= record.capturedAtMonotonic && now - record.capturedAtMonotonic <= 2_000_000_000
  }

  private mutating func dropEntry(for key: Key) {
    fences.removeValue(forKey: key)?.withLock { $0 = false }
    latest[key] = nil
  }

  @discardableResult
  mutating func store(_ record: MCPRDPObservationRecord) -> OSAllocatedUnfairLock<Bool>? {
    let now = clock.nowNanoseconds()
    for (key, observation) in latest where !isFresh(observation, now: now) {
      dropEntry(for: key)
    }
    let key = Key(peerID: record.peerID, sessionID: record.sessionID)
    guard isFresh(record, now: now),
          latest[key].map({ $0.capturedAtMonotonic <= record.capturedAtMonotonic }) ?? true else { return nil }
    fences[key]?.withLock { $0 = false }
    let fence = OSAllocatedUnfairLock(initialState: true)
    fences[key] = fence
    latest[key] = record
    return fence
  }

  mutating func validObservation(
    peerID: UUID, grantID: UUID, sessionID: UUID, epoch: UUID, observationID: UUID,
    geometryGeneration: UInt64, contentGeneration: UInt64
  ) -> MCPRDPObservationRecord? {
    let key = Key(peerID: peerID, sessionID: sessionID)
    guard let record = latest[key] else { return nil }
    guard isFresh(record, now: clock.nowNanoseconds()) else {
      dropEntry(for: key)
      return nil
    }
    guard record.grantID == grantID, record.epoch == epoch, record.observationID == observationID,
          record.geometryGeneration == geometryGeneration, record.contentGeneration == contentGeneration else { return nil }
    return record
  }

  mutating func validObservationWithFence(
    peerID: UUID, grantID: UUID, sessionID: UUID, epoch: UUID, observationID: UUID,
    geometryGeneration: UInt64, contentGeneration: UInt64
  ) -> (record: MCPRDPObservationRecord, fence: OSAllocatedUnfairLock<Bool>)? {
    guard let record = validObservation(
      peerID: peerID, grantID: grantID, sessionID: sessionID, epoch: epoch,
      observationID: observationID, geometryGeneration: geometryGeneration, contentGeneration: contentGeneration
    ), let fence = fences[Key(peerID: peerID, sessionID: sessionID)] else { return nil }
    return (record, fence)
  }

  mutating func invalidate(sessionID: UUID? = nil, peerID: UUID? = nil, grantID: UUID? = nil) {
    for (key, record) in latest where
      (sessionID == nil || record.sessionID == sessionID)
        && (peerID == nil || record.peerID == peerID)
        && (grantID == nil || record.grantID == grantID) {
      dropEntry(for: key)
    }
  }

  enum CaptureError: String, Error {
    case invalidRequest = "INVALID_REQUEST"
    case rateLimited = "RATE_LIMITED"
    case unavailable = "FRAME_UNAVAILABLE"
    case encodingFailed = "FRAME_ENCODING_FAILED"
    case staleObservation = "STALE_OBSERVATION"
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

  static let maxConcurrentEncodes = 2

  private var activeSessions: Set<UUID> = []
  private var lastCapture: [UUID: UInt64] = [:]
  let clock: any MCPMonotonicClock

  mutating func reserve(sessionID: UUID) throws {
    guard !activeSessions.contains(sessionID), activeSessions.count < Self.maxConcurrentEncodes else {
      throw CaptureError.rateLimited
    }
    let now = clock.nowNanoseconds()
    if let previous = lastCapture[sessionID], now < previous || now - previous < 1_000_000_000 {
      throw CaptureError.rateLimited
    }
    lastCapture = lastCapture.filter { now < $0.value || now - $0.value < 1_000_000_000 }
    lastCapture[sessionID] = now
    activeSessions.insert(sessionID)
  }

  mutating func finishCapture(sessionID: UUID) {
    activeSessions.remove(sessionID)
  }

  static func encode(_ frame: RdpFramebuffer, options: Options) throws -> EncodedScreenshot {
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
        let mimeType = options.format == .png ? "image/png" : "image/jpeg"
        return .init(
          result: .init(content: [
            ["type": "image", "data": .string((data as Data).base64EncodedString()), "mimeType": .string(mimeType)],
          ]),
          width: width, height: height, remoteWidth: frame.width, remoteHeight: frame.height, mimeType: mimeType
        )
      }
      guard width > 1 else { throw CaptureError.encodingFailed }
      width = max(1, width * 3 / 4)
    }
  }
}
