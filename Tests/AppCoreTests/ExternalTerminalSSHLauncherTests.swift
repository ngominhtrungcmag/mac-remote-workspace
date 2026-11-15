import XCTest
@testable import AppCore

final class ExternalTerminalSSHLauncherTests: XCTestCase {
  private let knownHosts = URL(fileURLWithPath: "/tmp/known_hosts")

  func testArgumentsAndDefaultUsername() throws {
    let settings = SSHConnectionSettings(username: "  ", port: 2222)
    XCTAssertEqual(try ExternalTerminalSSHLauncher.arguments(
      host: "example.com", settings: settings, defaultUsername: "local", configurationFileURL: knownHosts),
      ["-F", knownHosts.path, "-p", "2222", "--", "local@example.com"])
  }

  func testIdentityAndJumpOptions() throws {
    let key = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try Data().write(to: key)
    defer { try? FileManager.default.removeItem(at: key) }
    let settings = SSHConnectionSettings(
      username: " user ", port: 22, auth: .keychainCredential, credentialID: "never-export",
      keyFilePath: " \(key.path) ", proxyJump: "jump@bastion:2222")
    XCTAssertEqual(try ExternalTerminalSSHLauncher.arguments(
      host: "::1", settings: settings, defaultUsername: "local", configurationFileURL: knownHosts),
      ["-F", knownHosts.path, "-p", "22", "-i", key.path,
       "-J", "jump@bastion:2222", "--", "user@::1"])
  }

  func testRejectsInjectionAndInvalidPort() throws {
    let invalid = ["host;bad", "$(x)", "`x`", "a'b", "a\"b", "a\nb", "a b", "-host"]
    for value in invalid {
      XCTAssertThrowsError(try ExternalTerminalSSHLauncher.arguments(
        host: value, settings: .init(username: "user", port: 22),
        defaultUsername: "local", configurationFileURL: knownHosts), value)
      XCTAssertThrowsError(try ExternalTerminalSSHLauncher.arguments(
        host: "host", settings: .init(username: value, port: 22),
        defaultUsername: "local", configurationFileURL: knownHosts), value)
      XCTAssertThrowsError(try ExternalTerminalSSHLauncher.arguments(
        host: "host", settings: .init(username: "user", port: 22, proxyJump: value),
        defaultUsername: "local", configurationFileURL: knownHosts), value)
    }
    for port in [0, -1, 65536] {
      XCTAssertThrowsError(try ExternalTerminalSSHLauncher.arguments(
        host: "host", settings: .init(username: "user", port: port),
        defaultUsername: "local", configurationFileURL: knownHosts))
    }
  }

  func testMissingKeyAndDirectoryRejectedWithoutWriting() throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
    defer { try? FileManager.default.removeItem(at: directory) }
    for path in [directory.path, directory.appendingPathComponent("missing").path] {
      XCTAssertThrowsError(try ExternalTerminalSSHLauncher.arguments(
        host: "host", settings: .init(username: "user", port: 22, keyFilePath: path),
        defaultUsername: "local", configurationFileURL: knownHosts))
    }
    XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: directory.path), [])
  }

  func testScriptQuotesRoundTripThroughShell() throws {
    let arguments = ["/tmp/key with 'quotes'", "$(touch /never-execute)", "`x`", "a\nb", "", "--", "user@::1"]
    let script = ExternalTerminalSSHLauncher.script(arguments: arguments, privateDirectory: URL(fileURLWithPath: "/tmp/private dir'"))
    XCTAssertTrue(script.hasPrefix("#!/bin/sh\ntrap "))
    XCTAssertTrue(script.contains(" EXIT HUP INT TERM\n"))
    XCTAssertTrue(script.hasSuffix("status=$?\nexit \"$status\"\n"))
    let command = try XCTUnwrap(script.components(separatedBy: "\n/usr/bin/ssh ").last)
    let quoted = try XCTUnwrap(command.components(separatedBy: "\nstatus=$?\n").first)
    let process = Process()
    process.executableURL = URL(fileURLWithPath: "/bin/sh")
    process.arguments = ["-c", "printf '%s\\000' " + quoted]
    let output = Pipe()
    process.standardOutput = output
    try process.run()
    let data = output.fileHandleForReading.readDataToEndOfFile()
    process.waitUntilExit()
    XCTAssertEqual(process.terminationStatus, 0)
    XCTAssertEqual(data, Data((arguments.joined(separator: "\0") + "\0").utf8))
  }

  func testTrapCleansPrivateDirectoryOnExitAndSignals() throws {
    for action in ["/usr/bin/false", "kill -HUP $$", "kill -INT $$", "kill -TERM $$"] {
      let directory = FileManager.default.temporaryDirectory.appendingPathComponent("mrw-trap-'\(UUID())")
      try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
      defer { try? FileManager.default.removeItem(at: directory) }
      let script = ExternalTerminalSSHLauncher.script(arguments: [], privateDirectory: directory)
        .replacingOccurrences(of: "/usr/bin/ssh ", with: action)
      let process = Process()
      process.executableURL = URL(fileURLWithPath: "/bin/sh")
      process.arguments = ["-c", script]
      try process.run()
      process.waitUntilExit()
      XCTAssertFalse(FileManager.default.fileExists(atPath: directory.path), action)
      if action == "/usr/bin/false" { XCTAssertEqual(process.terminationStatus, 1) }
    }
  }

  func testScriptPermissions() throws {
    let url = try ExternalTerminalSSHLauncher.prepareLaunch(
      host: "host", settings: .init(username: "user", port: 22),
      defaultUsername: "local", knownHostsFileURL: knownHosts)
    defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
    XCTAssertEqual(url.pathExtension, "command")
    let configURL = url.deletingLastPathComponent().appendingPathComponent("ssh_config")
    let config = try String(contentsOf: configURL, encoding: .utf8)
    XCTAssertTrue(config.contains("StrictHostKeyChecking yes\n"))
    XCTAssertTrue(config.contains("CheckHostIP no\n"))
    for forbidden in ["StrictHostKeyChecking ask", "StrictHostKeyChecking no", "accept-new", "StrictHostKeyChecking off"] {
      XCTAssertFalse(config.contains(forbidden))
    }
    XCTAssertEqual((try FileManager.default.attributesOfItem(atPath: configURL.path)[.posixPermissions] as? NSNumber)?.intValue, 0o600)
    for item in [url, url.deletingLastPathComponent()] {
      let attributes = try FileManager.default.attributesOfItem(atPath: item.path)
      XCTAssertEqual((attributes[.posixPermissions] as? NSNumber)?.intValue, 0o700)
    }
  }

  func testIPv6DestinationIsAcceptedBySystemSSH() throws {
    let process = Process()
    process.executableURL = URL(fileURLWithPath: "/usr/bin/ssh")
    process.arguments = ["-G"] + (try ExternalTerminalSSHLauncher.arguments(
      host: "::1", settings: .init(username: "user", port: 2222),
      defaultUsername: "local", configurationFileURL: URL(fileURLWithPath: "/dev/null")))
    let output = Pipe()
    process.standardOutput = output
    process.standardError = FileHandle.nullDevice
    try process.run()
    let data = output.fileHandleForReading.readDataToEndOfFile()
    process.waitUntilExit()
    XCTAssertEqual(process.terminationStatus, 0)
    let config = String(decoding: data, as: UTF8.self)
    XCTAssertTrue(config.contains("hostname ::1\n"))
    XCTAssertTrue(config.contains("user user\n"))
    XCTAssertTrue(config.contains("port 2222\n"))
  }

  func testRejectsUnsafeKnownHostsPaths() throws {
    for path in ["/tmp/a\"b", "/tmp/a\nb", "/tmp/a\tb", "/tmp/a\\b", "/tmp/%h", "/tmp/${HOME}"] {
      XCTAssertThrowsError(try ExternalTerminalSSHLauncher.prepareLaunch(
        host: "host", settings: .init(username: "user", port: 22),
        defaultUsername: "local", knownHostsFileURL: URL(fileURLWithPath: path)))
    }
  }

  func testSystemSSHUsesPrivateConfigForDestinationAndJump() throws {
    let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try FileManager.default.createDirectory(at: root.appendingPathComponent(".ssh"), withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: root) }
    try Data("Host *\n  StrictHostKeyChecking no\n  UserKnownHostsFile /tmp/wrong\n".utf8)
      .write(to: root.appendingPathComponent(".ssh/config"))
    let url = try ExternalTerminalSSHLauncher.prepareLaunch(
      host: "target.example", settings: .init(username: "u", port: 22, proxyJump: "u@jump.example"),
      defaultUsername: "local", knownHostsFileURL: knownHosts, directory: root)
    let configURL = url.deletingLastPathComponent().appendingPathComponent("ssh_config")
    for host in ["target.example", "jump.example"] {
      let process = Process()
      process.executableURL = URL(fileURLWithPath: "/usr/bin/ssh")
      process.arguments = ["-vv", "-G", "-F", configURL.path, "-J", "u@jump.example", "--", "u@" + host]
      if host == "jump.example" { process.arguments = ["-G", "-F", configURL.path, "--", "u@" + host] }
      process.environment = ProcessInfo.processInfo.environment.merging(["HOME": root.path]) { _, new in new }
      let output = Pipe()
      process.standardOutput = output
      process.standardError = output
      try process.run()
      let result = String(decoding: output.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
      process.waitUntilExit()
      XCTAssertEqual(process.terminationStatus, 0)
      XCTAssertTrue(result.contains("stricthostkeychecking true\n"), result)
      XCTAssertTrue(result.contains("userknownhostsfile " + knownHosts.path + "\n"), result)
      if host == "target.example" {
        XCTAssertTrue(result.contains("-F") && result.contains(configURL.path) && result.contains("Setting implicit ProxyCommand from ProxyJump:"), result)
      }
    }
  }
}
