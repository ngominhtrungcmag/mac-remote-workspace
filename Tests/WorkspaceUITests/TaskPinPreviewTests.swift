@testable import AppCore
import AppKit
import SwiftUI
import XCTest
@testable import MacRemoteWorkspace

final class TaskPinPreviewTests: XCTestCase {
  @MainActor
  func testPinPreviewRestoresSelectionWithoutConnecting() throws {
    let host = HostRecord(id: "demo", workspaceID: "demo", displayName: "Demo server",
      address: "127.0.0.1", environment: .development, version: 1, protocols: ["ssh"])
    let pin = WorkspaceTaskPin(id: UUID().uuidString, name: "Maintain blog",
      hostID: host.id, remoteDirectory: "/srv/blog")
    let destination = ShellDestination.taskPin(pin.id)
    XCTAssertEqual(ShellDestination(storedID: destination.id), destination)

    let replacement = HostRecord(id: "replacement", workspaceID: "demo", displayName: "Backup server",
      address: "localhost", environment: .development, version: 1, protocols: ["ssh"])
    let evidenceDirectory = ProcessInfo.processInfo.environment["MRW_PIN_EVIDENCE_DIR"]
    let defaults = UserDefaults.standard
    let previousLanguage = defaults.object(forKey: AppLanguage.preferenceKey)
    defer { defaults.set(previousLanguage, forKey: AppLanguage.preferenceKey) }
    for (language, availableHosts) in [(AppLanguage.english, [host]), (.vietnamese, [replacement])] {
      defaults.set(language.rawValue, forKey: AppLanguage.preferenceKey)
      let view = NSHostingView(rootView: TaskPinPreview(
        pin: pin, hosts: availableHosts,
        connect: { _, _ in XCTFail("Preview started a connection") },
        removed: { XCTFail("Preview removed the pin") }
      )
      .frame(width: 600, height: 360)
      .background(Color(nsColor: .windowBackgroundColor)))
      view.frame = NSRect(x: 0, y: 0, width: 600, height: 360)
      let window = NSWindow(contentRect: view.frame, styleMask: [.titled], backing: .buffered, defer: false)
      window.contentView = view
      window.orderFrontRegardless()
      defer { window.orderOut(nil) }
      RunLoop.main.run(until: Date().addingTimeInterval(0.2))
      view.layoutSubtreeIfNeeded()

      if let evidenceDirectory {
        let bitmap = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
        view.cacheDisplay(in: view.bounds, to: bitmap)
        let data = try XCTUnwrap(bitmap.representation(using: .png, properties: [:]))
        try data.write(to: URL(fileURLWithPath: evidenceDirectory).appendingPathComponent("pin-\(language.rawValue).png"))
      }
    }
  }
}
