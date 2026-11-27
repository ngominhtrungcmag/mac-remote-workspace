import XCTest
@testable import MacRemoteWorkspace

final class SSHPaneLayoutTests: XCTestCase {
  func testSplitCloseAndFocus() throws {
    var layout = SSHPaneLayout()
    let first = try XCTUnwrap(layout.paneIDs.first)
    let second = try XCTUnwrap(layout.split(first, orientation: .horizontal))
    let third = try XCTUnwrap(layout.split(second, orientation: .vertical))
    _ = try XCTUnwrap(layout.split(third, orientation: .horizontal))
    XCTAssertNil(layout.split(first, orientation: .horizontal))
    XCTAssertEqual(layout.adjacent(to: first, offset: -1), layout.paneIDs.last)
    XCTAssertEqual(layout.close(second), third)
    XCTAssertEqual(try JSONDecoder().decode(SSHPaneLayout.self, from: JSONEncoder().encode(layout)), layout)
    _ = layout.close(first)
    _ = layout.close(third)
    XCTAssertNil(layout.close(try XCTUnwrap(layout.paneIDs.first)))
  }
  func testMalformedLayoutFallsBackToOnePane() throws {
    for json in ["{}", "null", "[]", #"{"split":{"_0":"invalid"}}"#] {
      XCTAssertEqual(try JSONDecoder().decode(SSHPaneLayout.self, from: Data(json.utf8)).paneCount, 1)
    }
  }
  func testOrientationsAndNeighbourSelection() throws {
    var layout = SSHPaneLayout()
    let first = layout.paneIDs[0]
    let second = try XCTUnwrap(layout.split(first, orientation: .horizontal))
    let third = try XCTUnwrap(layout.split(second, orientation: .vertical))
    guard case .split(.horizontal, .pane(first), .split(.vertical, .pane(second), .pane(third))) = layout.root else {
      return XCTFail("Expected right split containing a down split")
    }
    XCTAssertEqual(layout.adjacent(to: third, offset: 1), first)
    XCTAssertEqual(layout.adjacent(to: first, offset: -1), third)
    XCTAssertEqual(layout.close(third), second)
    XCTAssertEqual(layout.close(first), second)
    XCTAssertNil(layout.close(second))
    XCTAssertEqual(layout.paneIDs, [second])
    XCTAssertNil(layout.split(UUID(), orientation: .vertical))
  }

  func testOversizedAndDuplicateStreamsAreBounded() throws {
    let id = UUID().uuidString
    let stream = "[" + Array(repeating: #"{"split":"horizontal"}"#, count: 30).joined(separator: ",") + "]"
    let layout = try JSONDecoder().decode(SSHPaneLayout.self, from: Data(stream.utf8))
    XCTAssertTrue((1...4).contains(layout.paneCount))
    let duplicate = "[{\"split\":\"horizontal\"},{\"pane\":\"\(id)\"},{\"pane\":\"\(id)\"}]"
    let decoded = try JSONDecoder().decode(SSHPaneLayout.self, from: Data(duplicate.utf8))
    XCTAssertEqual(decoded.paneCount, 2)
    XCTAssertEqual(Set(decoded.paneIDs).count, decoded.paneCount)
  }
}

import AppKit
import SwiftUI

@MainActor
private final class PaneMountProbe: ObservableObject {
  @Published var layout = SSHPaneLayout()
  var mounted: [UUID: Int] = [:]
  var unmounted: Set<UUID> = []
}

@MainActor
private struct PaneMountHarness: View {
  @ObservedObject var probe: PaneMountProbe
  var body: some View {
    SSHPaneSplitView(layout: probe.layout) { id in
      VStack {
        Image(systemName: "terminal")
        Text("Disconnected pane")
      }
      .frame(maxWidth: .infinity, maxHeight: .infinity)
      .background(.background)
      .onAppear { probe.mounted[id, default: 0] += 1 }
      .onDisappear { probe.unmounted.insert(id) }
    }
  }
}

extension SSHPaneLayoutTests {
  @MainActor
  private func waitForMount(_ id: UUID, in probe: PaneMountProbe) async throws {
    for _ in 0..<200 {
      if probe.mounted[id] != nil { return }
      try await Task.sleep(for: .milliseconds(10))
    }
    XCTFail("Timed out waiting for pane to mount")
  }

  @MainActor
  func testSplitKeepsExistingPaneMounted() async throws {
    let probe = PaneMountProbe()
    let first = probe.layout.paneIDs[0]
    let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 900, height: 600),
      styleMask: [.titled], backing: .buffered, defer: false)
    window.isReleasedWhenClosed = false
    window.title = "SSH pane renderer QA"
    let view = NSHostingView(rootView: PaneMountHarness(probe: probe))
    window.contentView = view
    window.orderFront(nil)
    defer { window.close() }
    try await waitForMount(first, in: probe)
    let second = try XCTUnwrap(probe.layout.split(first, orientation: .horizontal))
    try await waitForMount(second, in: probe)
    let third = try XCTUnwrap(probe.layout.split(second, orientation: .vertical))
    try await waitForMount(third, in: probe)
    XCTAssertEqual(probe.mounted[first], 1)
    XCTAssertEqual(probe.mounted[second], 1)
    XCTAssertTrue(probe.unmounted.isEmpty, "Splitting must preserve the existing terminal views")
    if let bitmap = view.bitmapImageRepForCachingDisplay(in: view.bounds) {
      view.cacheDisplay(in: view.bounds, to: bitmap)
      try bitmap.representation(using: .png, properties: [:])?.write(to:
        FileManager.default.temporaryDirectory.appendingPathComponent("dev-split-pane-renderer.png"))
    }
  }
}
