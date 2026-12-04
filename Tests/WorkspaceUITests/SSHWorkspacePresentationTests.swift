import AppCore
import AppKit
import SwiftTerm
import SwiftUI
import XCTest
@testable import MacRemoteWorkspace

final class SSHWorkspacePresentationTests: XCTestCase {
  @MainActor
  func testFilesInheritsAccountPortAndRouteWithoutConnecting() throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: directory) }
    let database = directory.appendingPathComponent("metadata.sqlite")
    let repository = try SQLiteHostRepository(databaseURL: database)
    let host = try repository.createHost(HostDraft(displayName: "Ops", address: "ops.test", environment: .staging))
    try repository.upsertSSHConnectionSettings(hostID: host.id, settings: .init(username: "saved", port: 22, auth: .password))
    try repository.close()

    let settings = SSHConnectionSettings(username: "deploy", port: 2202, auth: .sshAgent, proxyJump: "invalid jump")
    let files = SFTPBrowserViewModel(host: host, repositoryOpener: { try SQLiteHostRepository(databaseURL: database) },
      initialSettings: settings)
    XCTAssertEqual(files.username, "deploy")
    XCTAssertEqual(files.port, 2202)
    XCTAssertEqual(files.authMethod, .agent)
    XCTAssertFalse(files.isConnecting)
    XCTAssertFalse(files.isConnected)
    files.connect()
    XCTAssertEqual(files.validationError, AppLocalization.string("Invalid ProxyJump configuration."))
    XCTAssertFalse(files.isConnecting)
    XCTAssertFalse(files.isConnected)
  }

  @MainActor
  func testLiveWorkspaceRestoresFocusDirectoryAndPTYSize() async throws {
    let environment = ProcessInfo.processInfo.environment
    guard let directory = environment["MRW_NATIVE_FIXTURE_ROOT"],
          environment["MRW_NATIVE_SSH_HOST"] == "127.0.0.1",
          let port = environment["MRW_NATIVE_SSH_PORT"].flatMap(Int.init),
          let username = environment["MRW_NATIVE_SSH_USER"],
          let socket = environment["MRW_NATIVE_AGENT_SOCK"] else {
      throw XCTSkip("Requires the disposable SSH fixture.")
    }
    let previousSocket = getenv("SSH_AUTH_SOCK").map { String(cString: $0) }
    setenv("SSH_AUTH_SOCK", socket, 1)
    defer {
      if let previousSocket { setenv("SSH_AUTH_SOCK", previousSocket, 1) }
      else { unsetenv("SSH_AUTH_SOCK") }
    }
    let previousLanguage = UserDefaults.standard.object(forKey: AppLanguage.preferenceKey)
    UserDefaults.standard.set(AppLanguage.vietnamese.rawValue, forKey: AppLanguage.preferenceKey)
    defer { UserDefaults.standard.set(previousLanguage, forKey: AppLanguage.preferenceKey) }

    let root = URL(fileURLWithPath: directory, isDirectory: true)
    let evidence = environment["MRW_SSHUI_EVIDENCE_DIR"].map { URL(fileURLWithPath: $0, isDirectory: true) }
    let database = root.appendingPathComponent("sshui-metadata.sqlite")
    let services = AppServices(repositoryProvider: { try SQLiteHostRepository(databaseURL: database) },
      trustService: NativeSSHHostTrustService(knownHostsFileURL: root.appendingPathComponent("known_hosts")))
    let repository = try services.makeHostRepositoryConnection()
    let host = try repository.createHost(HostDraft(displayName: "Disposable SSH 01", address: "127.0.0.1",
      environment: .staging, protocols: ["ssh"]))
    try repository.close()
    let preset = SSHConnectionSettings(username: username, port: port, auth: .sshAgent)
    let filesQueue = SFTPTransferQueue()
    var files: SFTPBrowserViewModel?
    var authenticated = false
    let view = NSHostingView(rootView: SSHSessionSheet(host: host, embedded: true, connectOnOpen: true,
      pinnedSettings: preset, onFilesChange: { files = $0 }, transferQueue: filesQueue,
      onRunningChange: { authenticated = $0 }, credentialRepositoryProvider: nil)
      .environment(\.appServices, services))
    let window = makeWindow(view, width: 1020, height: 740)
    defer {
      window.contentView = nil
      window.close()
    }

    try await waitUntil { authenticated && window.firstResponder is TerminalView }
    let terminal = try XCTUnwrap(window.firstResponder as? TerminalView)
    XCTAssertEqual(view.bounds.width, 1020)
    let fullColumns = terminal.getTerminal().cols
    XCTAssertNil(files)
    try capture(window, named: "connected-vi-light", under: evidence)

    let filesKey = try keyEvent("f", modifiers: [.command, .option], window: window)
    XCTAssertTrue(window.performKeyEquivalent(with: filesKey))
    try await waitUntil { files != nil }
    try await waitUntil { terminal.getTerminal().cols < fullColumns }
    let browser = try XCTUnwrap(files)
    XCTAssertEqual(browser.port, port)
    XCTAssertEqual(browser.username, username)
    XCTAssertFalse(browser.isConnected)
    XCTAssertNil(browser.validationError)
    browser.connect()
    try await waitUntil { browser.hasLoadedDirectory }
    let remoteDirectory = root.appendingPathComponent("sshui-disposable-directory", isDirectory: true)
    try FileManager.default.createDirectory(at: remoteDirectory, withIntermediateDirectories: false)
    browser.loadDirectory(path: remoteDirectory.path)
    try await waitUntil { browser.currentPath == remoteDirectory.path && !browser.isLoadingDirectory }
    try capture(window, named: "connected-files-vi-light", under: evidence)

    window.makeFirstResponder(nil)
    XCTAssertTrue(window.performKeyEquivalent(with: filesKey))
    try await waitUntil { window.firstResponder === terminal && terminal.getTerminal().cols == fullColumns }
    XCTAssertTrue(window.performKeyEquivalent(with: filesKey))
    try await waitUntil { terminal.getTerminal().cols < fullColumns }
    XCTAssertTrue(browser.isConnected)
    XCTAssertEqual(browser.currentPath, remoteDirectory.path)
    XCTAssertTrue(files === browser)

    window.appearance = NSAppearance(named: .darkAqua)
    window.setContentSize(NSSize(width: 440, height: 720))
    try await waitUntil { view.bounds.width == 440 }
    try await Task.sleep(for: .milliseconds(150))
    try capture(window, named: "narrow-files-vi-dark", under: evidence)

    let filesVisibleRows = terminal.getTerminal().rows
    XCTAssertTrue(window.performKeyEquivalent(with: filesKey))
    try await waitUntil { window.firstResponder === terminal && terminal.getTerminal().rows > filesVisibleRows }
    let terminalRows = terminal.getTerminal().rows
    let terminalColumns = terminal.getTerminal().cols
    terminal.insertText("printf '%s_%s\\n' 'SSHUI' 'Việt'; printf '%s_%s\\n' SIZE \"$(stty size)\"",
      replacementRange: NSRange(location: 0, length: 0))
    terminal.keyDown(with: try keyEvent("\r", keyCode: 36, window: window))
    try await waitUntil {
      let text = String(decoding: terminal.getTerminal().getBufferAsData(), as: UTF8.self)
      return text.contains("SSHUI_Việt") && text.contains("SIZE_\(terminalRows) \(terminalColumns)")
    }

    terminal.insertText("exit", replacementRange: NSRange(location: 0, length: 0))
    terminal.keyDown(with: try keyEvent("\r", keyCode: 36, window: window))
    try await waitUntil { !authenticated }
    try capture(window, named: "disconnected-vi-dark", under: evidence)
    XCTAssertTrue(window.performKeyEquivalent(with: try keyEvent("\r", keyCode: 36, window: window)))
    try await waitUntil { authenticated && window.firstResponder === terminal }

    let otherHost = HostRecord(id: "sshui-2", workspaceID: "fixture", displayName: "Disposable SSH 02", address: "localhost",
      environment: .development, version: 1)
    let pinnedWindow = SSHWindowOpenRequests.shared.request(pin: TaskPinEndpoint(host: host, settings: preset))
    let splitView = NSHostingView(rootView: SSHSessionTabsSheet(host: otherHost, windowID: pinnedWindow, services: services)
      .environment(\.appServices, services))
    let splitWindow = makeWindow(splitView, width: 900, height: 700)
    defer {
      splitWindow.contentView = nil
      splitWindow.close()
    }
    try await waitUntil { splitWindow.firstResponder is TerminalView }
    let connectedPane = try XCTUnwrap(splitWindow.firstResponder as? TerminalView)
    XCTAssertTrue(splitWindow.performKeyEquivalent(with: try keyEvent("d", modifiers: .command, window: splitWindow)))
    try await waitUntil { splitWindow.firstResponder !== connectedPane && connectedPane.getTerminal().cols < 70 }
    try capture(splitWindow, named: "split-vi-light", under: evidence)
    XCTAssertTrue(splitWindow.performKeyEquivalent(with: try keyEvent("[", modifiers: [.command, .option], window: splitWindow)))
    try await waitUntil { splitWindow.firstResponder === connectedPane }
  }

  @MainActor
  private func makeWindow<Content: View>(_ view: NSHostingView<Content>, width: CGFloat, height: CGFloat) -> NSWindow {
    let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: width, height: height),
      styleMask: [.titled, .closable, .resizable], backing: .buffered, defer: false)
    window.isReleasedWhenClosed = false
    window.appearance = NSAppearance(named: .aqua)
    view.sizingOptions = []
    view.frame = NSRect(x: 0, y: 0, width: width, height: height)
    view.autoresizingMask = [.width, .height]
    window.contentView = view
    window.setContentSize(NSSize(width: width, height: height))
    window.center()
    window.makeKeyAndOrderFront(nil)
    return window
  }

  @MainActor
  private func keyEvent(_ character: String, modifiers: NSEvent.ModifierFlags = [], keyCode: UInt16 = 3,
                        window: NSWindow) throws -> NSEvent {
    try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: modifiers, timestamp: 0,
      windowNumber: window.windowNumber, context: nil, characters: character, charactersIgnoringModifiers: character,
      isARepeat: false, keyCode: keyCode))
  }

  @MainActor
  private func waitUntil(_ condition: () -> Bool, file: StaticString = #filePath, line: UInt = #line) async throws {
    let deadline = Date().addingTimeInterval(8)
    while !condition() && Date() < deadline { try await Task.sleep(for: .milliseconds(20)) }
    _ = try XCTUnwrap(condition() ? true : nil, "Timed out waiting for workspace state", file: file, line: line)
  }

  @MainActor
  private func capture(_ window: NSWindow, named name: String, under directory: URL?) throws {
    guard let directory else { return }
    window.displayIfNeeded()
    let process = Process()
    process.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
    process.arguments = ["-x", "-o", "-l\(window.windowNumber)", directory.appendingPathComponent("\(name).png").path]
    try process.run()
    process.waitUntilExit()
    XCTAssertEqual(process.terminationStatus, 0)
  }
}
