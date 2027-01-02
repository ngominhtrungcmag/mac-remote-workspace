// Debug visual QA only. No screen/desktop fallback and no permission request.
import Foundation
import CoreGraphics
import ScreenCaptureKit
import ImageIO
import UniformTypeIdentifiers

enum CaptureError: Error {
    case unavailable, arguments, window, geometry, blank, output
}

@available(macOS 14.0, *)
@main struct CaptureOwnedWindow {
    static func main() async {
        do {
            guard CGPreflightScreenCaptureAccess() else { throw CaptureError.unavailable }
            let args = Array(CommandLine.arguments.dropFirst())
            let windows = try await SCShareableContent.excludingDesktopWindows(true, onScreenWindowsOnly: true).windows
            if args == ["preflight"] { print("ready"); return }
            guard args.count == 5, let pid = Int32(args[0]), pid > 1,
                  let width = Double(args[1]), let height = Double(args[2]),
                  let scale = Double(args[3]), width > 0, height > 0,
                  scale >= 1, scale <= 3 else { throw CaptureError.arguments }
            // Read only window metadata; capture exactly one matching owned window.
            // Never print the list of other running applications or their titles.
            let matches = windows.filter {
                $0.owningApplication?.processID == pid &&
                $0.title == "Remote Workspace - Visual QA" &&
                $0.windowLayer == 0 && $0.isOnScreen
            }
            guard matches.count == 1, let window = matches.first else { throw CaptureError.window }
            guard abs(window.frame.width - width) < 2, abs(window.frame.height - height) < 2 else {
                throw CaptureError.geometry
            }
            let filter = SCContentFilter(desktopIndependentWindow: window)
            guard abs(Double(filter.pointPixelScale) - scale) < 0.01 else { throw CaptureError.geometry }
            let config = SCStreamConfiguration()
            config.width = Int((width * scale).rounded())
            config.height = Int((height * scale).rounded())
            config.showsCursor = false
            config.ignoreShadowsSingleWindow = true
            let image = try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: config)
            guard image.width == config.width, image.height == config.height else { throw CaptureError.geometry }
            guard nonblank(image) else { throw CaptureError.blank }
            let output = URL(fileURLWithPath: args[4])
            guard let target = CGImageDestinationCreateWithURL(output as CFURL, UTType.png.identifier as CFString, 1, nil) else {
                throw CaptureError.output
            }
            CGImageDestinationAddImage(target, image, nil)
            guard CGImageDestinationFinalize(target) else { throw CaptureError.output }
            print("\(image.width) \(image.height)")
        } catch {
            // Errors may otherwise embed platform paths or names. Do not emit them.
            if let expected = error as? CaptureError {
                print("capture-unavailable: \(expected)")
            } else {
                print("capture-unavailable: system")
            }
            exit(1)
        }
    }

    // Fully black/transparent permission or compositor failures are not screenshots.
    static func nonblank(_ image: CGImage) -> Bool {
        var pixels = [UInt8](repeating: 0, count: 64 * 64 * 4)
        return pixels.withUnsafeMutableBytes { (buffer: UnsafeMutableRawBufferPointer) -> Bool in
            guard let context = CGContext(data: buffer.baseAddress, width: 64, height: 64,
                bitsPerComponent: 8, bytesPerRow: 64 * 4, space: CGColorSpaceCreateDeviceRGB(),
                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue)
            else { return false }
            context.draw(image, in: CGRect(x: 0, y: 0, width: 64, height: 64))
            var colors = Set<UInt32>()
            var opaque = 0
            for i in stride(from: 0, to: buffer.count, by: 4) {
                if buffer[i + 3] > 240 {
                    opaque += 1
                    colors.insert(UInt32(buffer[i]) << 16 | UInt32(buffer[i+1]) << 8 | UInt32(buffer[i+2]))
                }
            }
            return opaque > 3000 && colors.count > 12
        }
    }
}
