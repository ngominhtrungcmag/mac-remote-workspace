import Foundation
import Metal
import QuartzCore

/// Supported pixel formats for RDP decoded framebuffers.
public enum RdpPixelFormat: Sendable, Equatable {
  case bgra8Unorm
  case rgba8Unorm

  public var metalFormat: MTLPixelFormat {
    switch self {
    case .bgra8Unorm:
      return .bgra8Unorm
    case .rgba8Unorm:
      return .rgba8Unorm
    }
  }

  public var bytesPerPixel: Int { 4 }
}

/// A decoded video/framebuffer buffer ready for upload to Metal texture.
public struct RdpFramebuffer: Sendable {
  public let width: Int
  public let height: Int
  public let bytesPerRow: Int
  public let pixelFormat: RdpPixelFormat
  public let data: Data

  public init(
    width: Int,
    height: Int,
    bytesPerRow: Int,
    pixelFormat: RdpPixelFormat = .bgra8Unorm,
    data: Data
  ) {
    self.width = width
    self.height = height
    self.bytesPerRow = bytesPerRow
    self.pixelFormat = pixelFormat
    self.data = data
  }
}

/// Errors raised by the Metal rendering pipeline.
public enum RdpMetalError: Error, Equatable, LocalizedError {
  case metalDeviceUnavailable
  case invalidFramebufferGeometry(String)
  case textureAllocationFailed
  case commandQueueUnavailable

  public var errorDescription: String? {
    switch self {
    case .metalDeviceUnavailable:
      return "Metal graphics device is unavailable on this hardware."
    case .invalidFramebufferGeometry(let reason):
      return "Invalid RDP framebuffer geometry: \(reason)"
    case .textureAllocationFailed:
      return "Failed to allocate Metal texture for RDP display."
    case .commandQueueUnavailable:
      return "Failed to create Metal command queue."
    }
  }
}

/// Hardware-accelerated Metal renderer blitting decoded RDP framebuffers
/// at 60 FPS V-Sync using CAMetalLayer (ADR-011, US-021).
public final class RdpMetalRenderer: @unchecked Sendable {
  public let device: MTLDevice?
  private let commandQueue: MTLCommandQueue?
  private let lock = NSLock()
  private var currentTexture: MTLTexture?
  private var textureWidth: Int = 0
  private var textureHeight: Int = 0

  public var isHardwareAvailable: Bool {
    device != nil && commandQueue != nil
  }

  public init(device: MTLDevice? = MTLCreateSystemDefaultDevice()) {
    self.device = device
    self.commandQueue = device?.makeCommandQueue()
  }

  // MARK: - Validation

  public static func validateGeometry(
    width: Int,
    height: Int,
    bytesPerRow: Int,
    dataByteCount: Int,
    pixelFormat: RdpPixelFormat = .bgra8Unorm
  ) throws {
    guard width > 0, height > 0 else {
      throw RdpMetalError.invalidFramebufferGeometry("Dimensions must be positive (got \(width)x\(height)).")
    }
    let minimumBytesPerRow = width * pixelFormat.bytesPerPixel
    guard bytesPerRow >= minimumBytesPerRow else {
      throw RdpMetalError.invalidFramebufferGeometry("bytesPerRow \(bytesPerRow) is smaller than row data \(minimumBytesPerRow).")
    }
    let minimumTotalBytes = bytesPerRow * height
    guard dataByteCount >= minimumTotalBytes else {
      throw RdpMetalError.invalidFramebufferGeometry("Buffer size \(dataByteCount) is less than required \(minimumTotalBytes).")
    }
  }

  // MARK: - Texture Management & Frame Upload

  /// Uploads a decoded framebuffer into a Metal texture.
  public func uploadFrame(_ frame: RdpFramebuffer) throws {
    try Self.validateGeometry(
      width: frame.width,
      height: frame.height,
      bytesPerRow: frame.bytesPerRow,
      dataByteCount: frame.data.count,
      pixelFormat: frame.pixelFormat
    )

    guard let device else {
      throw RdpMetalError.metalDeviceUnavailable
    }

    lock.lock()
    defer { lock.unlock() }

    // Recreate texture if dimensions or format changed
    if currentTexture == nil || textureWidth != frame.width || textureHeight != frame.height {
      let descriptor = MTLTextureDescriptor.texture2DDescriptor(
        pixelFormat: frame.pixelFormat.metalFormat,
        width: frame.width,
        height: frame.height,
        mipmapped: false
      )
      descriptor.usage = [.shaderRead, .shaderWrite]
      guard let newTexture = device.makeTexture(descriptor: descriptor) else {
        throw RdpMetalError.textureAllocationFailed
      }
      currentTexture = newTexture
      textureWidth = frame.width
      textureHeight = frame.height
    }

    guard let texture = currentTexture else {
      throw RdpMetalError.textureAllocationFailed
    }

    let region = MTLRegionMake2D(0, 0, frame.width, frame.height)
    frame.data.withUnsafeBytes { rawBuffer in
      guard let baseAddress = rawBuffer.baseAddress else { return }
      texture.replace(
        region: region,
        mipmapLevel: 0,
        withBytes: baseAddress,
        bytesPerRow: frame.bytesPerRow
      )
    }
  }

  // MARK: - Drawing

  /// Blits the latest uploaded texture to a CAMetalLayer at V-Sync.
  public func render(to layer: CAMetalLayer) -> Bool {
    guard let commandQueue else { return false }

    lock.lock()
    guard let sourceTexture = currentTexture else {
      lock.unlock()
      return false
    }
    lock.unlock()

    layer.device = device
    layer.pixelFormat = .bgra8Unorm
    layer.framebufferOnly = false
    layer.displaySyncEnabled = true // Lock to V-Sync (60 FPS)

    guard let drawable = layer.nextDrawable() else {
      return false
    }

    guard let commandBuffer = commandQueue.makeCommandBuffer(),
          let blitEncoder = commandBuffer.makeBlitCommandEncoder() else {
      return false
    }

    let minWidth = min(sourceTexture.width, drawable.texture.width)
    let minHeight = min(sourceTexture.height, drawable.texture.height)

    if minWidth > 0 && minHeight > 0 {
      blitEncoder.copy(
        from: sourceTexture,
        sourceSlice: 0,
        sourceLevel: 0,
        sourceOrigin: MTLOrigin(x: 0, y: 0, z: 0),
        sourceSize: MTLSize(width: minWidth, height: minHeight, depth: 1),
        to: drawable.texture,
        destinationSlice: 0,
        destinationLevel: 0,
        destinationOrigin: MTLOrigin(x: 0, y: 0, z: 0)
      )
    }

    blitEncoder.endEncoding()
    commandBuffer.present(drawable)
    commandBuffer.commit()
    return true
  }
}
