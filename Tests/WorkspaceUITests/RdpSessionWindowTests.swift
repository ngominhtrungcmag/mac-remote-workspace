import AppKit
import XCTest
@testable import MacRemoteWorkspace

final class RdpSessionWindowTests: XCTestCase {
  @MainActor
  func testEntryWaitsForVisibilityAndOnlyHappensOncePerWindow() {
    let window = FullscreenTestWindow()
    let view = RdpDefaultFullscreen.HostingView()
    window.contentView = view
    view.enterIfReady()
    XCTAssertEqual(window.toggles, 0)
    window.visibleForTest = true
    view.enterIfReady()
    view.enterIfReady()
    XCTAssertEqual(window.toggles, 1)

    let replacement = RdpDefaultFullscreen.HostingView()
    window.contentView = replacement
    replacement.enterIfReady()
    XCTAssertEqual(window.toggles, 1)
  }

  @MainActor
  func testAlreadyFullscreenIsNotToggled() {
    let window = FullscreenTestWindow()
    window.visibleForTest = true
    window.styleMask.insert(.fullScreen)
    let view = RdpDefaultFullscreen.HostingView()
    window.contentView = view
    view.enterIfReady()
    window.styleMask.remove(.fullScreen)
    view.enterIfReady()
    XCTAssertEqual(window.toggles, 0)
  }
}

private final class FullscreenTestWindow: NSWindow {
  var visibleForTest = false
  var toggles = 0
  override var styleMask: NSWindow.StyleMask {
    get { testStyleMask }
    set { testStyleMask = newValue }
  }
  private var testStyleMask: NSWindow.StyleMask = []
  override var isVisible: Bool { visibleForTest }
  override func toggleFullScreen(_ sender: Any?) { toggles += 1 }
}
