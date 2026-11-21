import AppCore
import AppKit
import SwiftUI
import XCTest
@testable import MacRemoteWorkspace

@MainActor
final class SSHTunnelPresentationTests: XCTestCase {
  func testDynamicConfigurationAndPortValidation() throws {
    XCTAssertEqual(try SSHSessionViewModel.dynamicTunnelConfiguration(localPort: "1080"), .dynamic(localPort: 1080))
    for value in ["0", "1023", "65536", "abc", ""] {
      XCTAssertThrowsError(try SSHSessionViewModel.dynamicTunnelConfiguration(localPort: value)) { error in
        XCTAssertEqual(error.localizedDescription, AppLocalization.string("SOCKS port must be between 1024 and 65535."))
      }
    }
    for value in ["1024", "65535"] {
      XCTAssertNoThrow(try SSHSessionViewModel.dynamicTunnelConfiguration(localPort: value))
    }
  }

  func testInvalidDynamicStartPublishesLocalizedErrorWithoutSession() {
    let host = HostRecord(id: "test", workspaceID: "workspace", displayName: "Host",
      address: "example.com", environment: .development, version: 1, protocols: ["ssh"])
    let model = SSHSessionViewModel(host: host)
    for value in ["0", "1023", "65536", "abc"] {
      model.startDynamicTunnel(localPort: value)
      XCTAssertEqual(model.tunnelError, AppLocalization.string("SOCKS port must be between 1024 and 65535."))
      XCTAssertTrue(model.localTunnels.isEmpty)
    }
    model.startDynamicTunnel(localPort: "1080")
    XCTAssertEqual(model.tunnelError, AppLocalization.string("Connect to the SSH host before starting a tunnel."))
  }

  func testVietnamesePortMessages() {
    XCTAssertEqual(AppLocalization.string("SOCKS port must be between 1024 and 65535.", locale: Locale(identifier: "vi")),
      "Cổng SOCKS phải nằm trong khoảng 1024 đến 65535.")
    XCTAssertEqual(NativeSSHError.invalidDynamicTunnelPort(1023).displayDescription(locale: Locale(identifier: "vi")),
      "Cổng SOCKS '1023' không hợp lệ. Cổng phải nằm trong khoảng 1024 đến 65535.")
  }

  func testTunnelPanelScreenshots() throws {
    let host = HostRecord(id: "test", workspaceID: "workspace", displayName: "Host",
      address: "example.com", environment: .development, version: 1, protocols: ["ssh"])
    let model = SSHSessionViewModel(host: host)
    let panel = TunnelPanelView(viewModel: model, isRunning: true,
      localPortString: .constant("8080"), tunnelRemoteHost: .constant("host"),
      tunnelRemotePortString: .constant("80"), tunnelValidationError: .constant(nil))
    let view = NSHostingView(rootView: panel.frame(width: 640).padding())
    view.frame = NSRect(x: 0, y: 0, width: 680, height: 300)
    let window = NSWindow(contentRect: view.frame, styleMask: [.borderless], backing: .buffered, defer: false)
    window.contentView = view
    window.orderFrontRegardless()
    defer { window.orderOut(nil) }
    RunLoop.main.run(until: Date().addingTimeInterval(0.3))

    func capture(_ name: String) throws {
      view.layoutSubtreeIfNeeded()
      view.displayIfNeeded()
      let bitmap = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
      view.cacheDisplay(in: view.bounds, to: bitmap)
      try XCTUnwrap(bitmap.representation(using: .png, properties: [:]))
        .write(to: URL(fileURLWithPath: "/tmp/mrw-tunnel-\(name).png"))
    }
    try capture("local")
    func segmentedControl(in parent: NSView) -> NSSegmentedControl? {
      if let control = parent as? NSSegmentedControl { return control }
      return parent.subviews.lazy.compactMap { segmentedControl(in: $0) }.first
    }
    let picker = try XCTUnwrap(segmentedControl(in: view))
    picker.selectedSegment = 1
    picker.sendAction(picker.action, to: picker.target)
    RunLoop.main.run(until: Date().addingTimeInterval(0.3))
    try capture("socks")
  }

  func testTunnelSummaryForBothKinds() {
    XCTAssertEqual(SSHSessionViewModel.tunnelSummary(.dynamic(localPort: 1080)), "SOCKS 127.0.0.1:1080")
    XCTAssertEqual(SSHSessionViewModel.tunnelSummary(.init(localPort: 8080, remoteHost: "host", remotePort: 80)), "127.0.0.1:8080 → host:80")
  }
}
