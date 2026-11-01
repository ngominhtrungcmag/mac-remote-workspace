import AppCore
import Metal
import QuartzCore
import SwiftUI

/// NSViewRepresentable wrapping CAMetalLayer for 60 FPS remote desktop rendering (ADR-011, US-021).
public struct RdpMetalView: NSViewRepresentable {
  let renderer: RdpMetalRenderer
  let onResize: (RdpDisplayResolution) -> Void
  let onKeyEvent: (RdpKeyboardEvent) -> Void
  let onPointerEvent: (UInt16, UInt16, UInt16) -> Void

  public init(
    renderer: RdpMetalRenderer,
    onResize: @escaping (RdpDisplayResolution) -> Void,
    onKeyEvent: @escaping (RdpKeyboardEvent) -> Void,
    onPointerEvent: @escaping (UInt16, UInt16, UInt16) -> Void
  ) {
    self.renderer = renderer
    self.onResize = onResize
    self.onKeyEvent = onKeyEvent
    self.onPointerEvent = onPointerEvent
  }

  public func makeNSView(context: Context) -> RdpMetalHostingView {
    let view = RdpMetalHostingView(renderer: renderer)
    view.onResize = onResize
    view.onKeyEvent = onKeyEvent
    view.onPointerEvent = onPointerEvent
    return view
  }

  public func updateNSView(_ nsView: RdpMetalHostingView, context: Context) {
    nsView.renderFrame()
  }
}

/// AppKit hosting view owning the CAMetalLayer and input event responders.
public final class RdpMetalHostingView: NSView {
  private let renderer: RdpMetalRenderer
  private var metalLayer: CAMetalLayer?
  private let debouncer = RdpDisplayDebouncer()

  var onResize: ((RdpDisplayResolution) -> Void)?
  var onKeyEvent: ((RdpKeyboardEvent) -> Void)?
  var onPointerEvent: ((UInt16, UInt16, UInt16) -> Void)?

  public init(renderer: RdpMetalRenderer) {
    self.renderer = renderer
    super.init(frame: .zero)
    wantsLayer = true
  }

  @available(*, unavailable)
  required init?(coder: NSCoder) {
    fatalError("init(coder:) has not been implemented")
  }

  public override func makeBackingLayer() -> CALayer {
    let layer = CAMetalLayer()
    layer.device = renderer.device
    layer.pixelFormat = .bgra8Unorm
    layer.framebufferOnly = false
    layer.displaySyncEnabled = true // V-Sync lock at 60 FPS
    self.metalLayer = layer
    return layer
  }

  public override var acceptsFirstResponder: Bool {
    true
  }

  public override func viewDidMoveToWindow() {
    super.viewDidMoveToWindow()
    window?.makeFirstResponder(self)
    triggerResize()
  }

  public override func setFrameSize(_ newSize: NSSize) {
    super.setFrameSize(newSize)
    triggerResize()
  }

  private func triggerResize() {
    guard bounds.width > 0, bounds.height > 0 else { return }
    let scale = window?.backingScaleFactor ?? 2.0
    let resolution = RdpDisplayResolution.from(
      pointWidth: bounds.width,
      pointHeight: bounds.height,
      backingScaleFactor: scale
    )
    debouncer.scheduleUpdate(to: resolution) { [weak self] settled in
      Task { @MainActor in
        self?.onResize?(settled)
      }
    }
  }

  public func renderFrame() {
    guard let metalLayer else { return }
    _ = renderer.render(to: metalLayer)
  }

  // MARK: - Keyboard Input

  public override func keyDown(with event: NSEvent) {
    if let rdpEvent = RdpScancodeMapper.mapMacKeyCode(event.keyCode, isKeyUp: false) {
      onKeyEvent?(rdpEvent)
    } else {
      super.keyDown(with: event)
    }
  }

  public override func keyUp(with event: NSEvent) {
    if let rdpEvent = RdpScancodeMapper.mapMacKeyCode(event.keyCode, isKeyUp: true) {
      onKeyEvent?(rdpEvent)
    } else {
      super.keyUp(with: event)
    }
  }

  // MARK: - Mouse Input

  public override func mouseDown(with event: NSEvent) {
    forwardPointer(event: event, buttonFlag: 0x01) // Left down
  }

  public override func mouseUp(with event: NSEvent) {
    forwardPointer(event: event, buttonFlag: 0x02) // Left up
  }

  public override func rightMouseDown(with event: NSEvent) {
    forwardPointer(event: event, buttonFlag: 0x04) // Right down
  }

  public override func rightMouseUp(with event: NSEvent) {
    forwardPointer(event: event, buttonFlag: 0x08) // Right up
  }

  public override func mouseMoved(with event: NSEvent) {
    forwardPointer(event: event, buttonFlag: 0x00) // Move
  }

  private func forwardPointer(event: NSEvent, buttonFlag: UInt16) {
    let location = convert(event.locationInWindow, from: nil)
    guard bounds.width > 0, bounds.height > 0 else { return }
    let x = UInt16(max(0, min(bounds.width, location.x)))
    let y = UInt16(max(0, min(bounds.height, bounds.height - location.y))) // Invert macOS Y-axis
    onPointerEvent?(x, y, buttonFlag)
  }
}
