import Foundation

/// Represents a negotiated remote desktop display configuration for RDPEDISP (FR-021).
public struct RdpDisplayResolution: Sendable, Equatable {
  public let width: UInt32
  public let height: UInt32
  /// DesktopScaleFactor: 100 for standard display (1.0x), 200 for Retina display (2.0x).
  public let scaleFactor: UInt32

  public static let minimumDimension: UInt32 = 200
  public static let maximumDimension: UInt32 = 8192

  public init(width: UInt32, height: UInt32, scaleFactor: UInt32 = 100) {
    // Dimensions must be even for video codecs and clamped within safe bounds
    let clampedWidth = min(max(width, Self.minimumDimension), Self.maximumDimension)
    let clampedHeight = min(max(height, Self.minimumDimension), Self.maximumDimension)

    self.width = clampedWidth % 2 == 0 ? clampedWidth : clampedWidth + 1
    self.height = clampedHeight % 2 == 0 ? clampedHeight : clampedHeight + 1
    self.scaleFactor = scaleFactor == 200 ? 200 : 100
  }

  /// Calculates resolution from view point size and window backing scale factor.
  public static func from(pointWidth: Double, pointHeight: Double, backingScaleFactor: Double) -> RdpDisplayResolution {
    let scale: UInt32 = backingScaleFactor >= 1.5 ? 200 : 100
    let pixelWidth = UInt32(max(1.0, (pointWidth * (scale == 200 ? 2.0 : 1.0)).rounded()))
    let pixelHeight = UInt32(max(1.0, (pointHeight * (scale == 200 ? 2.0 : 1.0)).rounded()))
    return RdpDisplayResolution(width: pixelWidth, height: pixelHeight, scaleFactor: scale)
  }
}

/// Dynamic resolution debouncer implementing the 150ms debounce requirement for RDPEDISP.
public final class RdpDisplayDebouncer: @unchecked Sendable {
  public static let debounceInterval: TimeInterval = 0.150 // 150ms

  private let lock = NSLock()
  private var pendingTask: Task<Void, Never>?
  private var lastRequestedResolution: RdpDisplayResolution?

  public init() {}

  deinit {
    cancel()
  }

  public func cancel() {
    lock.lock()
    pendingTask?.cancel()
    pendingTask = nil
    lock.unlock()
  }

  /// Schedules a display resolution update debounced by 150ms.
  public func scheduleUpdate(
    to resolution: RdpDisplayResolution,
    onSettled: @escaping @Sendable (RdpDisplayResolution) -> Void
  ) {
    lock.lock()
    defer { lock.unlock() }

    if lastRequestedResolution == resolution {
      return
    }
    lastRequestedResolution = resolution

    pendingTask?.cancel()
    pendingTask = Task { [resolution] in
      try? await Task.sleep(nanoseconds: UInt64(Self.debounceInterval * 1_000_000_000))
      guard !Task.isCancelled else { return }
      onSettled(resolution)
    }
  }
}
