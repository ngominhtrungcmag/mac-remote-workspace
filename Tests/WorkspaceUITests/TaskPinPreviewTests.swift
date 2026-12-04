@testable import AppCore
import AppKit
import SwiftUI
import XCTest
@testable import MacRemoteWorkspace

final class TaskPinPreviewTests: XCTestCase {
  @MainActor
  func testPreviewReadsSavedEndpointAndReportsRepositoryFailure() throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: directory) }
    let repository = try SQLiteHostRepository(databaseURL: directory.appendingPathComponent("metadata.sqlite"))
    defer { try? repository.close() }
    let host = try repository.createHost(HostDraft(displayName: "Host", address: "host.test", environment: .staging, protocols: ["ssh"]))
    let saved = SSHConnectionSettings(username: "deploy", port: 2222, auth: .sshAgent,
      proxyJump: "ops@jump.test:2200")
    try repository.upsertSSHConnectionSettings(hostID: host.id, settings: saved)
    let updated = try repository.updateHost(id: host.id, expectedVersion: host.version,
      draft: HostDraft(displayName: host.displayName, address: "new.test", environment: .staging, protocols: ["ssh"]))
    let endpoint = try XCTUnwrap(TaskPinEndpoint.load(hostID: host.id, repository: repository))
    XCTAssertEqual(endpoint.host, updated)
    XCTAssertEqual(endpoint.settings.username, "deploy")
    XCTAssertEqual(endpoint.settings.port, 2222)
    XCTAssertEqual(endpoint.settings.proxyJump, "ops@jump.test:2200")
    try repository.close()
    XCTAssertThrowsError(try TaskPinEndpoint.load(hostID: host.id, repository: repository))
  }

  @MainActor
  func testPinPreviewRestoresSelectionWithoutConnecting() throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: directory) }
    let services = AppServices(repositoryProvider: {
      try SQLiteHostRepository(databaseURL: directory.appendingPathComponent("metadata.sqlite"))
    })
    let repository = try services.openHostRepository()
    defer { try? repository.close() }
    let host = try repository.createHost(HostDraft(displayName: "Demo server",
      address: "127.0.0.1", environment: .development, protocols: ["ssh"]))
    try repository.upsertSSHConnectionSettings(hostID: host.id, settings: SSHConnectionSettings(
      username: "deploy", port: 2222, auth: .sshAgent, proxyJump: "ops@jump.test:2200"))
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
      .environment(\.appServices, services)
      .frame(width: 600, height: 420)
      .background(Color(nsColor: .windowBackgroundColor)))
      view.frame = NSRect(x: 0, y: 0, width: 600, height: 420)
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
