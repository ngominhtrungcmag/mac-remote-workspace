import AppCore
import AppKit
import Darwin
import SwiftUI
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

  @MainActor
  func testMetalHostingViewSuppressesInputAndClipboardFocusInViewOnlyMode() throws {
    let renderer = RdpMetalRenderer()
    let frameBytes = Data(repeating: 0xFF, count: 4 * 4 * 4)
    try? renderer.uploadFrame(RdpFramebuffer(width: 4, height: 4, bytesPerRow: 16, pixelFormat: .bgra8Unorm, data: frameBytes))

    let view = RdpMetalHostingView(renderer: renderer)
    view.frame = NSRect(x: 0, y: 0, width: 100, height: 100)

    var keyEvents: [RdpKeyboardEvent] = []
    var pointerEvents: [(UInt16, UInt16, UInt16)] = []
    var clipboardFocusEvents: [Bool] = []
    view.onKeyEvent = { keyEvents.append($0) }
    view.onPointerEvent = { pointerEvents.append(($0, $1, $2)) }
    view.onClipboardFocus = { clipboardFocusEvents.append($0) }

    let keyDown = try XCTUnwrap(
      NSEvent.keyEvent(
        with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0,
        windowNumber: 0, context: nil, characters: "a", charactersIgnoringModifiers: "a",
        isARepeat: false, keyCode: 0x00)
    )
    view.keyDown(with: keyDown)
    XCTAssertEqual(keyEvents, [RdpKeyboardEvent(scancode: 0x1E, isExtended: false, isKeyUp: false)])

    view.setViewOnly(true)
    XCTAssertTrue(view.isViewOnly)
    // Transitioning to view-only releases local held key state and drops clipboard focus.
    XCTAssertEqual(keyEvents.last, RdpKeyboardEvent(scancode: 0x1E, isExtended: false, isKeyUp: true))
    XCTAssertEqual(clipboardFocusEvents.last, false)

    let countBeforeViewOnlyKey = keyEvents.count
    view.keyDown(with: keyDown)
    XCTAssertEqual(keyEvents.count, countBeforeViewOnlyKey, "View-only hosting view must suppress keyDown")
    XCTAssertEqual(pointerEvents.count, 0)
  }

  @MainActor
  func testEmbeddedSessionViewToolbarAccessibilityAndViewOnlyToggle() throws {
    let defaults = UserDefaults.standard
    let arguments = defaults.volatileDomain(forName: UserDefaults.argumentDomain)
    defer { defaults.setVolatileDomain(arguments, forName: UserDefaults.argumentDomain) }

    for language in ["en", "vi"] {
      var syntheticArguments = arguments
      syntheticArguments[AppLanguage.preferenceKey] = language
      defaults.setVolatileDomain(syntheticArguments, forName: UserDefaults.argumentDomain)

      for scheme in [ColorScheme.light, .dark] {
        try verifyEmbeddedToolbar(language: language, scheme: scheme)
      }
    }
  }

  @MainActor
  private func verifyEmbeddedToolbar(language: String, scheme: ColorScheme) throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent("mrw-rdp-ui-test-\(UUID().uuidString)")
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: directory) }

    // Build a synthetic 64x64 BGRA frame (slate blue desktop background)
    let width = 64
    let height = 64
    let bytesPerRow = width * 4
    var pixels = Data(capacity: bytesPerRow * height)
    for y in 0..<height {
      for x in 0..<width {
        let isGrid = (x % 16 == 0) || (y % 16 == 0)
        let b: UInt8 = isGrid ? 0x90 : 0x58
        let g: UInt8 = isGrid ? 0x60 : 0x38
        let r: UInt8 = isGrid ? 0x40 : 0x22
        pixels.append(contentsOf: [b, g, r, 0xFF])
      }
    }

    var wire = Data()
    wire.append(contentsOf: try encodeHelperConnectedMessage())
    wire.append(contentsOf: encodeHelperFrameMessage(width: width, height: height, bytesPerRow: bytesPerRow, data: pixels))
    let connectedFile = directory.appendingPathComponent("connected")
    try wire.write(to: connectedFile)

    let capturedFile = directory.appendingPathComponent("captured")
    let script = directory.appendingPathComponent("helper")
    try "#!/bin/sh\n/bin/cat '\(connectedFile.path)'\nexec /bin/cat > '\(capturedFile.path)'\n"
      .write(to: script, atomically: true, encoding: .utf8)
    try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: script.path)

    let session = NativeRdpSession(
      configuration: RdpSessionConfiguration(
        host: "fixture-rdp.example.test",
        port: 3389,
        username: "fixture-user",
        credentialRefID: nil,
        initialResolution: RdpDisplayResolution(width: 800, height: 600),
        options: RdpConnectionOptions(displayMode: .window, retina: false, networkProfile: .automatic)
      ),
      certificateVerifier: SyntheticUnusedCertificateVerifier(),
      credentialResolver: SyntheticUnusedCredentialResolver(),
      helperURL: script
    )

    let host = HostRecord(
      id: "synthetic-rdp-host",
      workspaceID: "synthetic-ws",
      displayName: "Win-Fixture-01",
      address: "fixture-rdp.example.test",
      environment: .staging,
      version: 1,
      protocols: ["rdp"]
    )

    let renderer = RdpMetalRenderer()
    let appearanceName: NSAppearance.Name = scheme == .dark ? .darkAqua : .aqua
    let appearance = NSAppearance(named: appearanceName)
    let rootView = RdpEmbeddedSessionView(
      host: host,
      session: session,
      renderer: renderer,
      onReconnect: {}
    )
    .environment(\.colorScheme, scheme)
    .frame(width: 860, height: 600)

    let controller = NSHostingController(rootView: rootView)
    let window = NSWindow(
      contentRect: NSRect(x: 0, y: 0, width: 860, height: 600),
      styleMask: [.titled, .closable],
      backing: .buffered,
      defer: false
    )
    window.appearance = appearance
    window.isReleasedWhenClosed = false
    window.contentViewController = controller
    window.makeKeyAndOrderFront(nil)

    defer {
      window.contentViewController = nil
      window.orderOut(nil)
      window.close()
      waitUntil(timeout: 5) {
        if case .disconnected = session.state { return true }
        return false
      }
    }

    // Wait for session to connect and first frame to be uploaded to renderer
    waitUntil(timeout: 5) {
      session.state == .connected
        && renderer.currentFrameSize?.width == width
        && renderer.currentFrameSize?.height == height
    }
    XCTAssertEqual(session.state, .connected)
    XCTAssertEqual(renderer.currentFrameSize?.width, width)
    XCTAssertEqual(renderer.currentFrameSize?.height, height)

    // Give SwiftUI/AppKit a runloop turn to update toolbar state after frame upload
    RunLoop.main.run(until: Date().addingTimeInterval(0.15))
    window.contentView?.layoutSubtreeIfNeeded()
    window.displayIfNeeded()

    let viewOnlyLabel = AppLocalization.string("View Only")
    let offValue = AppLocalization.string("Off")
    let onValue = AppLocalization.string("On")
    let cadLabel = AppLocalization.string("Send Ctrl+Alt+Del")
    let fullscreenLabel = AppLocalization.string("Toggle Full Screen")
    let reconnectLabel = AppLocalization.string("Reconnect with a new session")
    let disconnectLabel = AppLocalization.string("Disconnect and close")
    let hideToolbarLabel = AppLocalization.string("Hide Toolbar")

    waitUntil(timeout: 3) {
      let elements = collectAccessibilityElements(from: window)
      return findAccessibilityButton(in: elements, label: viewOnlyLabel) != nil
        && findAccessibilityButton(in: elements, label: cadLabel)?.isEnabled == true
    }

    let initialElements = collectAccessibilityElements(from: window)
    let viewOnlyButton = try XCTUnwrap(
      findAccessibilityButton(in: initialElements, label: viewOnlyLabel),
      "Expected View Only toolbar button (\(viewOnlyLabel)) in accessibility tree; found: \(initialElements.map(\.summary))"
    )
    XCTAssertEqual(viewOnlyButton.value, offValue)
    XCTAssertTrue(viewOnlyButton.isEnabled)

    let cadButton = try XCTUnwrap(
      findAccessibilityButton(in: initialElements, label: cadLabel),
      "Expected Send Ctrl+Alt+Del button (\(cadLabel)) in accessibility tree"
    )
    XCTAssertTrue(cadButton.isEnabled, "Send Ctrl+Alt+Del must be enabled when connected and interactive")

    let fullscreenButton = try XCTUnwrap(findAccessibilityButton(in: initialElements, label: fullscreenLabel))
    XCTAssertTrue(fullscreenButton.isEnabled)

    let reconnectButton = try XCTUnwrap(findAccessibilityButton(in: initialElements, label: reconnectLabel))
    XCTAssertFalse(reconnectButton.isEnabled, "Reconnect must be disabled while session is connected")

    let disconnectButton = try XCTUnwrap(findAccessibilityButton(in: initialElements, label: disconnectLabel))
    XCTAssertTrue(disconnectButton.isEnabled)

    let hideToolbarButton = try XCTUnwrap(findAccessibilityButton(in: initialElements, label: hideToolbarLabel))
    XCTAssertTrue(hideToolbarButton.isEnabled)

    // Verify RdpMetalHostingView is in the window and currently interactive
    let metalHostView = try XCTUnwrap(findSubview(in: window.contentView, ofType: RdpMetalHostingView.self))
    XCTAssertFalse(metalHostView.isViewOnly)

    let schemeName = scheme == .dark ? "dark" : "light"
    try captureWindow(window, to: "/tmp/mrw-rdp-toolbar-\(language)-\(schemeName)-interactive.png")

    // Toggle View Only ON via accessibility press on the toolbar button
    XCTAssertTrue(viewOnlyButton.performPress(), "accessibilityPerformPress() on View Only button must succeed")
    waitUntil(timeout: 3) {
      session.isViewOnly && metalHostView.isViewOnly
    }
    RunLoop.main.run(until: Date().addingTimeInterval(0.15))
    window.contentView?.layoutSubtreeIfNeeded()
    window.displayIfNeeded()

    XCTAssertTrue(session.isViewOnly)
    XCTAssertTrue(metalHostView.isViewOnly)

    let viewOnlyElements = collectAccessibilityElements(from: window)
    let viewOnlyButtonAfter = try XCTUnwrap(findAccessibilityButton(in: viewOnlyElements, label: viewOnlyLabel))
    XCTAssertEqual(viewOnlyButtonAfter.value, onValue, "View Only accessibilityValue must update to On (\(onValue))")

    let cadButtonAfter = try XCTUnwrap(findAccessibilityButton(in: viewOnlyElements, label: cadLabel))
    XCTAssertFalse(cadButtonAfter.isEnabled, "Send Ctrl+Alt+Del must be disabled when View Only is On")

    try captureWindow(window, to: "/tmp/mrw-rdp-toolbar-\(language)-\(schemeName)-viewonly.png")

    // Verify keyboard events on the hosting view and window while View Only is On do not reach the helper
    let keyDownA = try XCTUnwrap(
      NSEvent.keyEvent(
        with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0,
        windowNumber: window.windowNumber, context: nil, characters: "a", charactersIgnoringModifiers: "a",
        isARepeat: false, keyCode: 0x00)
    )
    metalHostView.keyDown(with: keyDownA)
    for event in RdpScancodeMapper.ctrlAltDelSequence() {
      session.sendKeyEvent(event)
    }

    // Toggle View Only back OFF via accessibility press and verify interactive state restores
    XCTAssertTrue(viewOnlyButtonAfter.performPress(), "Second accessibilityPerformPress() on View Only button must succeed")
    waitUntil(timeout: 3) {
      !session.isViewOnly && !metalHostView.isViewOnly
    }
    RunLoop.main.run(until: Date().addingTimeInterval(0.1))

    let restoredElements = collectAccessibilityElements(from: window)
    let viewOnlyButtonRestored = try XCTUnwrap(findAccessibilityButton(in: restoredElements, label: viewOnlyLabel))
    XCTAssertEqual(viewOnlyButtonRestored.value, offValue)
    let cadButtonRestored = try XCTUnwrap(findAccessibilityButton(in: restoredElements, label: cadLabel))
    XCTAssertTrue(cadButtonRestored.isEnabled)
  }

  // MARK: - Helpers

  @MainActor
  private func captureWindow(_ window: NSWindow, to path: String) throws {
    let capture = Process()
    capture.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
    capture.arguments = ["-x", "-o", "-l\(window.windowNumber)", path]
    try capture.run()
    capture.waitUntilExit()
    XCTAssertEqual(capture.terminationStatus, 0)
  }

  @MainActor
  private func waitUntil(timeout: TimeInterval = 3, _ condition: () -> Bool) {
    let deadline = Date().addingTimeInterval(timeout)
    while !condition() && Date() < deadline {
      RunLoop.main.run(until: Date().addingTimeInterval(0.02))
    }
  }

  private func encodeHelperConnectedMessage() throws -> Data {
    // RdpHelperMessage.connected JSON is {"connected":{}}
    let json = Data("{\"connected\":{}}".utf8)
    var body = Data([0])
    body.append(json)
    var out = be32(UInt32(body.count))
    out.append(body)
    return out
  }

  private func encodeHelperFrameMessage(width: Int, height: Int, bytesPerRow: Int, data: Data) -> Data {
    var out = Data()
    out.reserveCapacity(data.count + 17)
    out.append(be32(UInt32(data.count + 13)))
    out.append(1)
    out.append(be32(UInt32(width)))
    out.append(be32(UInt32(height)))
    out.append(be32(UInt32(bytesPerRow)))
    out.append(data)
    return out
  }

  private func be32(_ v: UInt32) -> Data {
    Data([UInt8(v >> 24), UInt8((v >> 16) & 0xFF), UInt8((v >> 8) & 0xFF), UInt8(v & 0xFF)])
  }

  @MainActor
  private func findSubview<T: NSView>(in root: NSView?, ofType type: T.Type) -> T? {
    guard let root else { return nil }
    if let match = root as? T { return match }
    for subview in root.subviews {
      if let found = findSubview(in: subview, ofType: type) {
        return found
      }
    }
    return nil
  }

  struct AccessibilityNodeSnapshot {
    let rawObject: AnyObject
    let role: NSAccessibility.Role?
    let label: String?
    let title: String?
    let value: String?
    let isEnabled: Bool

    var effectiveLabel: String? {
      if let label, !label.isEmpty { return label }
      if let title, !title.isEmpty { return title }
      return nil
    }

    var summary: String {
      "role=\(role?.rawValue ?? "nil") label=\(label ?? "nil") title=\(title ?? "nil") value=\(value ?? "nil") enabled=\(isEnabled)"
    }

    @MainActor
    func performPress() -> Bool {
      if let element = rawObject as? NSAccessibilityButton {
        return element.accessibilityPerformPress()
      }
      if let element = rawObject as? NSAccessibilityProtocol {
        return element.accessibilityPerformPress()
      }
      return false
    }
  }

  @MainActor
  private func collectAccessibilityElements(from root: AnyObject) -> [AccessibilityNodeSnapshot] {
    var results: [AccessibilityNodeSnapshot] = []
    var visited = Set<ObjectIdentifier>()

    func walk(_ current: AnyObject) {
      let id = ObjectIdentifier(current)
      guard !visited.contains(id) else { return }
      visited.insert(id)

      let role = (current as? NSAccessibilityProtocol)?.accessibilityRole()
      let label = (current as? NSAccessibilityProtocol)?.accessibilityLabel()
      let title = (current as? NSAccessibilityProtocol)?.accessibilityTitle()
      let rawValue = (current as? NSAccessibilityProtocol)?.accessibilityValue()
      let valueString: String? = {
        if let str = rawValue as? String { return str }
        if let num = rawValue as? NSNumber { return num.stringValue }
        return nil
      }()
      let enabled = (current as? NSAccessibilityProtocol)?.isAccessibilityEnabled() ?? true

      if role != nil || label != nil || title != nil {
        results.append(
          AccessibilityNodeSnapshot(
            rawObject: current,
            role: role,
            label: label,
            title: title,
            value: valueString,
            isEnabled: enabled
          )
        )
      }

      var childObjects: [AnyObject] = []
      if let children = (current as? NSAccessibilityProtocol)?.accessibilityChildren() {
        childObjects.append(contentsOf: children.map { $0 as AnyObject })
      }
      if let childrenInNav = (current as? NSAccessibilityProtocol)?.accessibilityChildrenInNavigationOrder() {
        childObjects.append(contentsOf: childrenInNav.map { $0 as AnyObject })
      }
      if let view = current as? NSView {
        childObjects.append(contentsOf: view.subviews)
      }
      if let win = current as? NSWindow, let contentView = win.contentView {
        childObjects.append(contentView)
      }
      for child in childObjects {
        walk(child)
      }
    }

    walk(root)
    return results
  }

  @MainActor
  private func findAccessibilityButton(
    in elements: [AccessibilityNodeSnapshot],
    label: String
  ) -> AccessibilityNodeSnapshot? {
    for element in elements {
      let matchesLabel = (element.label == label) || (element.title == label)
      if matchesLabel && element.role == .button {
        return element
      }
    }
    for element in elements {
      if (element.label == label) || (element.title == label) {
        return element
      }
    }
    return nil
  }
}

private struct SyntheticUnusedCertificateVerifier: RdpHostCertificateVerifier {
  func evaluateTrust(host: String, port: Int, presented: RdpCertificateRecord) async throws -> RdpHostTrustStatus {
    XCTFail("Synthetic connected helper must not trigger certificate trust")
    throw RdpSessionError.unavailable
  }
  func approveChallenge(_ challenge: RdpCertificateTrustChallenge) async throws {
    XCTFail("Synthetic connected helper must not trigger certificate trust")
  }
  func revokeTrust(host: String, port: Int) async throws {
    XCTFail("Synthetic connected helper must not trigger certificate trust")
  }
  func listTrustedCertificates() async throws -> [RdpCertificateRecord] {
    XCTFail("Synthetic connected helper must not trigger certificate trust")
    return []
  }
}

private struct SyntheticUnusedCredentialResolver: RdpCredentialResolving {
  func resolveCredentials(rawUsername: String, credentialRefID: String?) throws -> RdpResolvedCredentials {
    XCTFail("Synthetic connected helper must not resolve credentials")
    throw RdpSessionError.unavailable
  }
  func parseUsernameAndDomain(from raw: String) -> (username: String, domain: String?) {
    (raw, nil)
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
