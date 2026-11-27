import AppCore
import Darwin
import Foundation
import XCTest

final class MCPClientConfigEditorTests: XCTestCase {
  private typealias Editor = MCPClientConfigEditor
  private let command = "/Applications/Mac Remote Workspace.app/Contents/MacOS/mrw-mcp"

  private func fixture(
    _ id: String = "claude-code",
    _ body: (MCPAgentClient, URL, String) throws -> Void
  ) throws {
    let client = try XCTUnwrap(MCPAgentClient.all.first { $0.id == id })
    let canonical = try XCTUnwrap(realpath(FileManager.default.temporaryDirectory.path, nil))
    defer { free(canonical) }
    let home = URL(fileURLWithPath: String(cString: canonical)).appendingPathComponent(
      UUID().uuidString)
    try FileManager.default.createDirectory(at: home, withIntermediateDirectories: false)
    defer { try? FileManager.default.removeItem(at: home) }
    let path = client.configPath(homeDirectory: home.path) ?? home.path
    try body(client, URL(fileURLWithPath: path), home.path)
  }

  func testJSONRoundTripPreservesOrderNumbersAndOtherServers() throws {
    try fixture { client, file, home in
      let input = #"{"z":1.00e+02,"mcpServers":{"another":{"command":"other"}},"a":-0}"#
      try Data(input.utf8).write(to: file)
      let snapshot = try Editor.captureSnapshot(for: client, homeDirectory: home)
      try Editor.install(client, command: command, expectedSnapshot: snapshot, homeDirectory: home)
      let installed = try String(contentsOf: file, encoding: .utf8)
      XCTAssertTrue(installed.contains("mac-remote-workspace"))
      XCTAssertTrue(installed.contains("1.00e+02"))
      XCTAssertTrue(installed.contains("\"a\": -0"))
      try Editor.uninstall(
        client, expectedSnapshot: Editor.captureSnapshot(for: client, homeDirectory: home),
        homeDirectory: home)
      let parsed = try MCPJSONValue.parse(Data(contentsOf: file)).value
      XCTAssertEqual(parsed, try MCPJSONValue.parse(Data(input.utf8)).value)
    }
  }

  func testTOMLOnlyEditsOwnedSection() throws {
    try fixture("codex") { client, file, home in
      try FileManager.default.createDirectory(
        at: file.deletingLastPathComponent(),
        withIntermediateDirectories: true)
      let prefix =
        "# Global comment\nmodel = \"local\"\nnotes = \"\"\"\n[mcp_servers.mac-remote-workspace]\n\"\"\"\n"
      let suffix = "# Other server\n[mcp_servers.other]\ncommand = \"other\"\n"
      let owned = "[mcp_servers.\"mac-remote-workspace\"]\ncommand = '/old helper'\n"
      try Data((prefix + owned + suffix).utf8).write(to: file)
      XCTAssertEqual(
        Editor.status(of: client, command: command, homeDirectory: home),
        .outdated(path: "/old helper"))
      try Editor.install(
        client, command: command,
        expectedSnapshot: Editor.captureSnapshot(for: client, homeDirectory: home),
        homeDirectory: home)
      try Editor.uninstall(
        client, expectedSnapshot: Editor.captureSnapshot(for: client, homeDirectory: home),
        homeDirectory: home)
      XCTAssertEqual(try String(contentsOf: file, encoding: .utf8), prefix + suffix)
    }
  }

  func testTOMLRemovesNestedTablesAndPreservesSiblings() throws {
    let owned = """
      [mcp_servers.mac-remote-workspace]
      command = "/old/path"
      [mcp_servers."mac-remote-workspace".env]
      FOO = "remove"
      [mcp_servers.'mac-remote-workspace'.env.extra]
      BAR = "remove"

      """
    let siblings = """
      # Other server
      [mcp_servers.other]
      command = "/keep/path"
      [mcp_servers.other.env]
      FOO = "keep"

      """
    try assertTOMLCleanup(owned + siblings, preserving: siblings)
  }

  func testTOMLRemovesRootAndServerTableAssignments() throws {
    let input = """
      mcp_servers.mac-remote-workspace.args = [
        "[mcp_servers.other]",
      ]
      mcp_servers."mac-remote-workspace".env.FOO = "remove"
      mcp_servers.'mac-remote-workspace'.env.extra = { FOO = "remove" }
      mcp_servers.other.args = []
      mcp_servers."mac-remote-workspace.env".command = "/keep/path"
      [mcp_servers]
      # Preserve this comment
      "mac-remote-workspace" . command = "/old/path"
      mac-remote-workspace.args = []
      mac-remote-workspace.env.FOO = "remove"
      other.command = "/keep/path"
      other.notes = '''
      mac-remote-workspace.command = "/keep inside string"
      [mcp_servers.mac-remote-workspace.env]
      '''
      [unrelated]
      mac-remote-workspace.command = "/keep/path"

      """
    let preserved = """
      mcp_servers.other.args = []
      mcp_servers."mac-remote-workspace.env".command = "/keep/path"
      [mcp_servers]
      # Preserve this comment
      other.command = "/keep/path"
      other.notes = '''
      mac-remote-workspace.command = "/keep inside string"
      [mcp_servers.mac-remote-workspace.env]
      '''
      [unrelated]
      mac-remote-workspace.command = "/keep/path"

      """
    try assertTOMLCleanup(input, preserving: preserved)
    try assertTOMLCleanup(
      input.replacingOccurrences(of: "\n", with: "\r\n"),
      preserving: preserved.replacingOccurrences(of: "\n", with: "\r\n"))
    try assertTOMLCleanup(
      "mcp_servers.'mac-remote-workspace'.command = '/old/path'\n" + preserved,
      preserving: preserved)
    try assertTOMLCleanup(
      "mcp_servers.mac-remote-workspace = { command = '/old/path' }\n" + preserved,
      preserving: preserved, oldCommand: nil)
    try assertTOMLCleanup(
      "[mcp_servers]\nmac-remote-workspace = { command = '/old/path' }\nother.command = '/keep/path'\n",
      preserving: "[mcp_servers]\nother.command = '/keep/path'\n", oldCommand: nil)
  }

  func testTOMLInlineServersInstallRepairAndUninstall() throws {
    try fixture("codex") { client, file, home in
      try FileManager.default.createDirectory(
        at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
      let sibling = ##"other = { command = "x", args = ["a,b", "}", "#"] }"##
      let absent = "mcp_servers = { \(sibling) } # keep"
      let outdated = "mcp_servers = { 'mac-remote-workspace' = { command = 'old' }, \(sibling) } # keep"
      let installed =
        "mcp_servers = { \(sibling), mac-remote-workspace = { command = \"\(command)\", args = [] } } # keep"

      for (input, status) in [(absent, Editor.Status.detected), (outdated, .outdated(path: "old"))] {
        try Data(input.utf8).write(to: file)
        XCTAssertEqual(Editor.status(of: client, command: command, homeDirectory: home), status)
        try Editor.install(
          client, command: command,
          expectedSnapshot: Editor.captureSnapshot(for: client, homeDirectory: home),
          homeDirectory: home)
        XCTAssertEqual(try String(contentsOf: file, encoding: .utf8), installed)
        XCTAssertEqual(Editor.status(of: client, command: command, homeDirectory: home), .installed)
        try Editor.uninstall(
          client, expectedSnapshot: Editor.captureSnapshot(for: client, homeDirectory: home),
          homeDirectory: home)
        XCTAssertEqual(try String(contentsOf: file, encoding: .utf8), absent)
      }

      try Data(outdated.utf8).write(to: file)
      try Editor.uninstall(
        client, expectedSnapshot: Editor.captureSnapshot(for: client, homeDirectory: home),
        homeDirectory: home)
      XCTAssertEqual(try String(contentsOf: file, encoding: .utf8), absent)
    }
  }

  func testTOMLInlineDottedServersInstallRepairAndUninstall() throws {
    try fixture("codex") { client, file, home in
      try FileManager.default.createDirectory(
        at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
      let sibling = #"other.command = "/keep/path", other.args = []"#
      let absent = "mcp_servers = { \(sibling) } # keep"
      func outdated(_ key: String) -> String {
        "mcp_servers = { \(key).command = 'old', mac-remote-workspace.env.FOO = 'remove', \(sibling) } # keep"
      }
      let installed =
        "mcp_servers = { \(sibling), mac-remote-workspace = { command = \"\(command)\", args = [] } } # keep"

      for (input, status) in [
        (absent, Editor.Status.detected),
        (outdated("mac-remote-workspace"), .outdated(path: "old")),
        (outdated(#""mac-remote-workspace""#), .outdated(path: "old")),
        (outdated(#""mac-remote-\U00000077orkspace""#), .outdated(path: "old")),
      ] {
        try Data(input.utf8).write(to: file)
        XCTAssertEqual(Editor.status(of: client, command: command, homeDirectory: home), status)
        try Editor.install(
          client, command: command,
          expectedSnapshot: Editor.captureSnapshot(for: client, homeDirectory: home),
          homeDirectory: home)
        XCTAssertEqual(try String(contentsOf: file, encoding: .utf8), installed)
        XCTAssertEqual(Editor.status(of: client, command: command, homeDirectory: home), .installed)
        try Editor.uninstall(
          client, expectedSnapshot: Editor.captureSnapshot(for: client, homeDirectory: home),
          homeDirectory: home)
        XCTAssertEqual(try String(contentsOf: file, encoding: .utf8), absent)
      }

      try Data(outdated(#""mac-remote-workspace""#).utf8).write(to: file)
      try Editor.uninstall(
        client, expectedSnapshot: Editor.captureSnapshot(for: client, homeDirectory: home),
        homeDirectory: home)
      XCTAssertEqual(try String(contentsOf: file, encoding: .utf8), absent)
    }
  }

  func testTOMLMalformedInlineServersFailClosed() throws {
    try fixture("codex") { client, file, home in
      try FileManager.default.createDirectory(
        at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
      for input in [
        #"mcp_servers = { other = { command = "x" }"#,
        #"mcp_servers = { other = { command = "x" }, }"#,
        #"mcp_servers = { other = { command = "x" } other2 = { command = "y" } }"#,
        #"mcp_servers = { other = { command = "x" }, "other" = {} }"#,
        "mcp_servers = {}\n[mcp_servers.other]\ncommand = 'x'\n",
        "mcp_servers = {}\n[mcp_servers.other\n",
        "mcp_servers = {}\n[unrelated]]\n",
        "mcp_servers = {}\n[[unrelated]\n",
        "mcp_servers = {}\n[unrelated..table]\n",
        "mcp_servers = {}\r\n[mcp_servers.other\r\n",
        #"mcp_servers = {}"# + "\n" + #"["bad\q"]"#,
        #"mcp_servers = { other.command = "x", "other".command = "y" }"#,
        #"mcp_servers = { other.command = "x", other = {} }"#,
        #"mcp_servers = { other = {}, other.command = "x" }"#,
        #"mcp_servers = { other..command = "x" }"#,
        "mcp_servers.other.command = 'x'\nmcp_servers = {}\n",
      ] {
        let bytes = Data(input.utf8)
        try bytes.write(to: file)
        guard case .unreadable = Editor.status(of: client, command: command, homeDirectory: home) else {
          return XCTFail("Expected unreadable inline TOML")
        }
        let snapshot = try Editor.captureSnapshot(for: client, homeDirectory: home)
        XCTAssertThrowsError(try Editor.install(
          client, command: command, expectedSnapshot: snapshot, homeDirectory: home))
        XCTAssertThrowsError(try Editor.uninstall(
          client, expectedSnapshot: snapshot, homeDirectory: home))
        XCTAssertEqual(try Data(contentsOf: file), bytes)
      }
    }
  }

  private func assertTOMLCleanup(
    _ input: String, preserving preserved: String, oldCommand: String? = "/old/path"
  ) throws {
    try fixture("codex") { client, file, home in
      try FileManager.default.createDirectory(
        at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
      try Data(input.utf8).write(to: file)
      if let oldCommand {
        XCTAssertEqual(
          Editor.status(of: client, command: command, homeDirectory: home),
          .outdated(path: oldCommand))
      }
      try Editor.install(
        client, command: command,
        expectedSnapshot: Editor.captureSnapshot(for: client, homeDirectory: home),
        homeDirectory: home)
      XCTAssertEqual(
        try String(contentsOf: file, encoding: .utf8),
        preserved + Editor.tomlSnippet(command: command))
      try Data(input.utf8).write(to: file)
      try Editor.uninstall(
        client, expectedSnapshot: Editor.captureSnapshot(for: client, homeDirectory: home),
        homeDirectory: home)
      XCTAssertEqual(try String(contentsOf: file, encoding: .utf8), preserved)
    }
  }

  func testRejectsJSONCExtensions() throws {
    try fixture { client, file, home in
      for text in ["{ // comment\n}", #"{"a":1,}"#] {
        let bytes = Data(text.utf8)
        try bytes.write(to: file)
        let snapshot = try Editor.captureSnapshot(for: client, homeDirectory: home)
        XCTAssertThrowsError(
          try Editor.install(
            client, command: command, expectedSnapshot: snapshot,
            homeDirectory: home)
        ) {
          XCTAssertEqual($0 as? Editor.EditorError, .hasComments(path: file.path))
        }
        XCTAssertEqual(try Data(contentsOf: file), bytes)
      }
    }
  }

  func testRejectsTargetAndBackupSymlinks() throws {
    try fixture { client, file, home in
      let other = file.deletingLastPathComponent().appendingPathComponent("other")
      try Data("{}".utf8).write(to: other)
      try FileManager.default.createSymbolicLink(at: file, withDestinationURL: other)
      XCTAssertThrowsError(try Editor.captureSnapshot(for: client, homeDirectory: home)) {
        XCTAssertEqual($0 as? Editor.EditorError, .symlinkRejected(path: file.path))
      }
      try FileManager.default.removeItem(at: file)
      try Data("{}".utf8).write(to: file)
      let backup = URL(fileURLWithPath: file.path + ".mrw-backup")
      try FileManager.default.createSymbolicLink(at: backup, withDestinationURL: other)
      XCTAssertThrowsError(
        try Editor.install(
          client, command: command,
          expectedSnapshot: Editor.captureSnapshot(for: client, homeDirectory: home),
          homeDirectory: home)
      ) {
        XCTAssertEqual($0 as? Editor.EditorError, .unsafeBackupPath(path: backup.path))
      }
      XCTAssertEqual(try Data(contentsOf: other), Data("{}".utf8))
      XCTAssertEqual(try Data(contentsOf: file), Data("{}".utf8))
    }
  }

  func testStaleContentAndAtomicInodeReplacement() throws {
    try fixture { client, file, home in
      try Data("{}".utf8).write(to: file)
      let snapshot = try Editor.captureSnapshot(for: client, homeDirectory: home)
      let newer = Data(#"{"newer":true}"#.utf8)
      try newer.write(to: file)
      XCTAssertThrowsError(
        try Editor.install(
          client, command: command, expectedSnapshot: snapshot,
          homeDirectory: home)
      ) {
        XCTAssertEqual($0 as? Editor.EditorError, .staleFile(path: file.path))
      }
      XCTAssertEqual(try Data(contentsOf: file), newer)
      let updatedSnapshot = try Editor.captureSnapshot(for: client, homeDirectory: home)
      let replacement = file.deletingLastPathComponent().appendingPathComponent("replacement")
      try newer.write(to: replacement)
      XCTAssertThrowsError(
        try Editor.install(
          client, command: command, expectedSnapshot: updatedSnapshot,
          homeDirectory: home,
          beforeRenameHook: {
            XCTAssertEqual(rename(replacement.path, file.path), 0)
          })
      ) {
        XCTAssertEqual($0 as? Editor.EditorError, .staleFile(path: file.path))
      }
      XCTAssertEqual(try Data(contentsOf: file), newer)
      XCTAssertFalse(FileManager.default.fileExists(atPath: file.path + ".mrw-backup"))
    }
  }

  func testLockContentionAndBackupPermissions() throws {
    try fixture { client, file, home in
      let input = Data("{}".utf8)
      try input.write(to: file)
      XCTAssertEqual(chmod(file.path, 0o644), 0)
      let fd = open(file.path, O_RDONLY | O_CLOEXEC)
      XCTAssertGreaterThanOrEqual(fd, 0)
      defer { close(fd) }
      XCTAssertEqual(flock(fd, LOCK_EX | LOCK_NB), 0)
      let snapshot = try Editor.captureSnapshot(for: client, homeDirectory: home)
      XCTAssertThrowsError(
        try Editor.install(
          client, command: command, expectedSnapshot: snapshot,
          homeDirectory: home)
      ) {
        XCTAssertEqual($0 as? Editor.EditorError, .fileLocked(path: file.path))
      }
      XCTAssertEqual(flock(fd, LOCK_UN), 0)
      try Editor.install(client, command: command, expectedSnapshot: snapshot, homeDirectory: home)
      let backup = file.path + ".mrw-backup"
      var info = stat()
      XCTAssertEqual(lstat(backup, &info), 0)
      XCTAssertEqual(info.st_mode & 0o777, 0o600)
      XCTAssertEqual(try Data(contentsOf: URL(fileURLWithPath: backup)), input)
      XCTAssertEqual(lstat(file.path, &info), 0)
      XCTAssertEqual(info.st_mode & 0o777, 0o644)
    }
  }

  func testContinueCreatesAndRemovesOnlyItsOwnedFile() throws {
    try fixture("continue") { client, file, home in
      let snapshot = try Editor.captureSnapshot(for: client, homeDirectory: home)
      XCTAssertFalse(snapshot.exists)
      try Editor.install(client, command: command, expectedSnapshot: snapshot, homeDirectory: home)
      XCTAssertEqual(Editor.status(of: client, command: command, homeDirectory: home), .installed)
      let neighbor = file.deletingLastPathComponent().appendingPathComponent("other.yaml")
      try Data("leave this alone".utf8).write(to: neighbor)
      try Editor.uninstall(
        client, expectedSnapshot: Editor.captureSnapshot(for: client, homeDirectory: home),
        homeDirectory: home)
      XCTAssertFalse(FileManager.default.fileExists(atPath: file.path))
      XCTAssertEqual(try String(contentsOf: neighbor, encoding: .utf8), "leave this alone")
    }
  }

  func testMissingSnapshotRejectsNewFileAndSymlinkedAncestor() throws {
    try fixture("continue") { client, file, home in
      let missing = try Editor.captureSnapshot(for: client, homeDirectory: home)
      let parent = file.deletingLastPathComponent()
      let ancestor = parent.deletingLastPathComponent()
      let other = URL(fileURLWithPath: home).appendingPathComponent("other")
      try FileManager.default.createDirectory(at: other, withIntermediateDirectories: false)
      try FileManager.default.createSymbolicLink(at: ancestor, withDestinationURL: other)
      XCTAssertThrowsError(
        try Editor.install(
          client, command: command, expectedSnapshot: missing,
          homeDirectory: home)
      ) {
        XCTAssertEqual($0 as? Editor.EditorError, .symlinkRejected(path: ancestor.path))
      }
      XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: other.path), [])
      try FileManager.default.removeItem(at: ancestor)
      let newcomer = Data("new config".utf8)
      try FileManager.default.createDirectory(at: parent, withIntermediateDirectories: true)
      XCTAssertThrowsError(
        try Editor.install(
          client, command: command, expectedSnapshot: missing,
          homeDirectory: home,
          beforeRenameHook: {
            do { try newcomer.write(to: file) } catch { XCTFail("Fixture write failed: \(error)") }
          })
      ) {
        XCTAssertEqual($0 as? Editor.EditorError, .staleFile(path: file.path))
      }
      XCTAssertEqual(try Data(contentsOf: file), newcomer)
    }
  }

  func testStatusAndCatalog() throws {
    XCTAssertEqual(Set(MCPAgentClient.all.map(\.id)).count, 19)
    try fixture { client, file, home in
      XCTAssertEqual(Editor.status(of: client, command: command, homeDirectory: home), .notDetected)
      try Data("{}".utf8).write(to: file)
      XCTAssertEqual(Editor.status(of: client, command: command, homeDirectory: home), .detected)
      try Editor.install(
        client, command: command,
        expectedSnapshot: Editor.captureSnapshot(for: client, homeDirectory: home),
        homeDirectory: home)
      XCTAssertEqual(Editor.status(of: client, command: command, homeDirectory: home), .installed)
      XCTAssertEqual(
        Editor.status(of: client, command: "/new/helper", homeDirectory: home),
        .outdated(path: command))
      try Data("invalid".utf8).write(to: file)
      guard case .unreadable = Editor.status(of: client, command: command, homeDirectory: home)
      else { return XCTFail("Expected unreadable status") }
    }
    try fixture("goose") { client, file, home in
      try FileManager.default.createDirectory(
        at: file.appendingPathComponent(".config/goose"),
        withIntermediateDirectories: true)
      XCTAssertEqual(Editor.status(of: client, command: command, homeDirectory: home), .manual)
    }
  }
}
