import AppCore
import AppKit
import Combine
import SwiftUI
import XCTest
@testable import MacRemoteWorkspace

final class RdpEmbeddedResponsivenessTests: XCTestCase {
  @MainActor
  func testBindingSameHostDoesNotPublishUnchangedInputPolicy() {
    let session = makeSession()
    let renderer = RdpMetalRenderer()
    let model = RdpEmbeddedSessionModel(session: session, renderer: renderer, onSessionState: { _ in })
    let view = RdpMetalHostingView(renderer: renderer)
    var publications = 0
    let observation = model.objectWillChange.sink { publications += 1 }
    defer { observation.cancel(); model.stop() }
    for _ in 0..<100 { model.bindHostView(view) }
    XCTAssertEqual(publications, 0)
    session.setViewOnly(true)
    XCTAssertTrue(view.isViewOnly)
    XCTAssertTrue(model.isViewOnly)
    let afterTransition = publications
    for _ in 0..<100 { model.bindHostView(view) }
    XCTAssertEqual(publications, afterTransition)
    session.setViewOnly(false)
    XCTAssertFalse(view.isViewOnly)
  }

  @MainActor
  func testHostedEmbeddedSessionSettlesAndMainActorRemainsResponsive() async throws {
    let session = makeSession()
    let renderer = RdpMetalRenderer()
    if let error = renderer.availabilityError { throw XCTSkip(error.localizedDescription) }
    let model = RdpEmbeddedSessionModel(session: session, renderer: renderer, onSessionState: { _ in })
    var publications = 0
    let observation = model.objectWillChange.sink { publications += 1 }
    _ = NSApplication.shared
    let hosting = NSHostingView(rootView: RdpEmbeddedSessionView(
      host: PreviewFixtures.host, session: session, renderer: renderer,
      autoReconnect: nil, model: model))
    let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1000, height: 700),
                          styleMask: [.titled, .resizable], backing: .buffered, defer: false)
    window.isReleasedWhenClosed = false
    window.contentView = hosting
    defer {
      observation.cancel()
      model.stop()
      window.contentView = nil
      window.close()
    }
    hosting.layoutSubtreeIfNeeded()
    try await Task.sleep(for: .milliseconds(200))
    let metalView = try XCTUnwrap(findMetalView(hosting))
    // The empty endpoint fails locally: this test never starts a helper or contacts a host.
    session.onStateChange?(.connected)
    session.onFrameReady?(RdpFramebuffer(width: 4, height: 4, bytesPerRow: 16,
      pixelFormat: .bgra8Unorm, data: Data(repeating: 0xFF, count: 64)))
    try await Task.sleep(for: .milliseconds(200))
    XCTAssertEqual(model.state, .connected)
    XCTAssertTrue(model.hasReceivedFrame)
    XCTAssertGreaterThan(model.frameRevision, 0)

    let key = try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero,
      modifierFlags: [], timestamp: 0, windowNumber: window.windowNumber, context: nil,
      characters: "a", charactersIgnoringModifiers: "a", isARepeat: false, keyCode: 0))
    var keys: [RdpKeyboardEvent] = []
    metalView.onKeyEvent = { keys.append($0) }
    metalView.keyDown(with: key)
    session.setViewOnly(true)
    XCTAssertTrue(metalView.isViewOnly)
    XCTAssertEqual(keys.map(\.isKeyUp), [false, true])
    metalView.keyDown(with: key)
    XCTAssertEqual(keys.count, 2)
    session.setViewOnly(false)
    XCTAssertFalse(metalView.isViewOnly)

    try await Task.sleep(for: .milliseconds(100))
    var resized: RdpDisplayResolution?
    metalView.onResize = { resized = $0 }
    hosting.setFrameSize(NSSize(width: 1100, height: 750))
    hosting.layoutSubtreeIfNeeded()
    try await Task.sleep(for: .milliseconds(300))
    XCTAssertNotNil(resized)
    XCTAssertEqual(renderer.currentFrameSize?.width, 4)
    let settled = publications
    // A queued main-actor heartbeat must run, and an idle hosted graph must stay idle.
    var heartbeat = false
    Task { @MainActor in heartbeat = true }
    try await Task.sleep(for: .milliseconds(200))
    XCTAssertTrue(heartbeat)
    XCTAssertEqual(publications, settled)
    XCTAssertLessThan(publications, 30)
    XCTAssertTrue(findMetalView(hosting) === metalView)
  }

  private func makeSession() -> NativeRdpSession {
    NativeRdpSession(configuration: .init(host: "", username: "fixture", credentialRefID: nil),
      certificateVerifier: NativeRdpCertificateTrustService(repository: InMemoryRdpHostTrustRepository()),
      credentialResolver: RdpCredentialResolver(credentialLookup: { _ in nil }))
  }

  @MainActor
  private func findMetalView(_ view: NSView) -> RdpMetalHostingView? {
    if let view = view as? RdpMetalHostingView { return view }
    return view.subviews.lazy.compactMap { self.findMetalView($0) }.first
  }
}
