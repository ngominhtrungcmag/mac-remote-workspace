import Darwin
import XCTest
@testable import AppCore

final class AIAgentProvidersTests: XCTestCase, @unchecked Sendable {
  private struct FixtureSignature: AgentCLICodeSignatureVerifying {
    func verify(executable: URL, kind: AIProviderKind) throws {
      guard try String(contentsOf: executable, encoding: .utf8).contains("# approved fixture") else {
        throw AIProviderError.unavailable
      }
    }
  }

  private func withFixture(_ operation: (URL) async throws -> Void) async throws {
    let directory = FileManager.default.homeDirectoryForCurrentUser
      .appendingPathComponent(".mrw-agent-test-" + UUID().uuidString)
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false,
      attributes: [.posixPermissions: 0o700])
    defer { try? FileManager.default.removeItem(at: directory) }
    try await operation(directory)
  }

  private func executable(_ url: URL, script: String = "exit 0", signed: Bool = true) throws {
    let marker = signed ? "# approved fixture\n" : ""
    try ("#!/bin/sh\n" + marker + script + "\n").write(to: url, atomically: true, encoding: .utf8)
    try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: url.path)
  }

  func testDiscoveryValidatesEverySymlinkHopAndOverrideTrust() async throws {
    try await withFixture { directory in
      let files = FileManager.default
      let discovery = AgentCLIDiscovery(verifier: FixtureSignature())
      let binary = directory.appendingPathComponent("claude")
      try executable(binary)
      func resolve(_ url: URL, trusted: Bool = true) throws -> URL {
        try discovery.resolve(profile: .init(name: "Claude", kind: .claudeAgent, cliExecutablePath: url.path),
          trustCustomExecutable: trusted)
      }
      XCTAssertThrowsError(try resolve(binary, trusted: false))
      XCTAssertEqual(try resolve(binary), binary)
      XCTAssertThrowsError(try resolve(URL(fileURLWithPath: "/tmp/claude")))
      XCTAssertThrowsError(try resolve(files.homeDirectoryForCurrentUser.appendingPathComponent("Downloads/claude")))
      XCTAssertThrowsError(try resolve(files.homeDirectoryForCurrentUser.appendingPathComponent("Desktop/claude")))
      try files.setAttributes([.posixPermissions: 0o770], ofItemAtPath: directory.path)
      XCTAssertThrowsError(try resolve(binary))
      try files.setAttributes([.posixPermissions: 0o700], ofItemAtPath: directory.path)
      let writable = directory.appendingPathComponent("writable")
      try files.createDirectory(at: writable, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o777])
      let intermediate = writable.appendingPathComponent("hop")
      try files.createSymbolicLink(at: intermediate, withDestinationURL: binary)
      let entry = directory.appendingPathComponent("entry")
      try files.createSymbolicLink(at: entry, withDestinationURL: intermediate)
      XCTAssertThrowsError(try resolve(entry))
      try files.setAttributes([.posixPermissions: 0o700], ofItemAtPath: writable.path)
      XCTAssertEqual(try resolve(entry), binary)
      var link = binary
      for index in 1...17 {
        let next = directory.appendingPathComponent("link-\(index)")
        try files.createSymbolicLink(atPath: next.path, withDestinationPath: link.lastPathComponent)
        link = next
        if index < 17 { XCTAssertEqual(try resolve(link), binary) }
      }
      XCTAssertThrowsError(try resolve(link))
      try executable(binary, signed: false)
      XCTAssertThrowsError(try resolve(binary))
      XCTAssertThrowsError(try AppleCodeSignatureVerifier().verify(executable: binary, kind: .claudeAgent))
    }
  }

  func testCodexUsesProbedStagedCopyAndDeliversPromptOnlyThroughStdin() async throws {
    try await withFixture { directory in
      let binary = directory.appendingPathComponent("original")
      let replacement = directory.appendingPathComponent("replacement")
      try executable(replacement, script: "printf 'replacement executed\\n'", signed: false)
      try executable(binary, script: Self.codexFixture(probeSuffix: "/bin/mv '\(replacement.path)' '\(binary.path)'"))
      let discovery = AgentCLIDiscovery(verifier: FixtureSignature())
      let profile = AIProviderProfile(name: "Codex", kind: .codexCLI, cliExecutablePath: binary.path)
      let provider = try CodexAgentProvider(profile: profile, confirmedPayload: "fixture-canary",
        trustCustomExecutable: true, discovery: discovery, verifiedContainmentVersions: ["0.172.0"])
      let draft = try await provider.generateDraft(prompt: "fixture-canary")
      XCTAssertEqual(draft, "staged copy")
      XCTAssertThrowsError(try discovery.resolve(profile: profile, trustCustomExecutable: true))
    }
  }

  func testCodexRejectsVersionsMissingFeaturesAndToolEvents() async throws {
    try await withFixture { directory in
      let binary = directory.appendingPathComponent("codex")
      for script in [
        Self.codexFixture(version: "0.171.0"),
        Self.codexFixture(version: "0.173.0"),
        Self.codexFixture(features: "shell_tool stable false"),
        Self.codexFixture(output: #"{"type":"item.completed","item":{"type":"command_execution"}}"#),
        Self.codexFixture(output: #"{"type":"item.started","item":{"type":"mcp_tool_call"}}"#),
      ] {
        try executable(binary, script: script)
        let profile = AIProviderProfile(name: "Codex", kind: .codexCLI, cliExecutablePath: binary.path)
        let provider = try CodexAgentProvider(profile: profile, confirmedPayload: "fixture-canary",
          trustCustomExecutable: true, discovery: .init(verifier: FixtureSignature()),
          verifiedContainmentVersions: ["0.172.0"])
        do {
          _ = try await provider.generateDraft(prompt: "fixture-canary")
          XCTFail("Rejected providers and tool events must not return a draft")
        } catch let error as AIProviderError {
          XCTAssertTrue([.unavailable, .invalidResponse].contains(error))
        } catch let error as CodexAgentProvider.ContainmentError {
          XCTAssertTrue([.unverifiedRelease("0.171.0"), .unverifiedRelease("0.173.0")].contains(error))
        }
      }
    }
  }

  func testClaudeStreamsFilteredTextAfterExactApproval() async throws {
    try await withFixture { directory in
      let binary = directory.appendingPathComponent("claude")
      try executable(binary, script: """
        /bin/cat >/dev/null
        printf '%s\\n' \
          '{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"<untrusted_"}}}' \
          '{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"remote_output>draft</untrusted_remote_output>"}}}' \
          '{"type":"result","is_error":false,"result":"duplicate"}'
        """)
      let profile = AIProviderProfile(name: "Claude", kind: .claudeAgent, cliExecutablePath: binary.path)
      let request = AIChatRequest(turns: [.init(role: .user, blocks: [.text("fixture")])], sessionID: "session")
      let approval = try AICloudApprovedRequest(request: request, providerKind: .claudeAgent, modelName: "",
        productionApproved: false)
      let discovery = AgentCLIDiscovery(verifier: FixtureSignature())
      let provider = try ClaudeAgentProvider(profile: profile, approvedChatRequest: approval,
        trustCustomExecutable: true, discovery: discovery)
      var events: [AIChatStreamEvent] = []
      for try await event in provider.streamChat(request: request) { events.append(event) }
      XCTAssertEqual(events, [.textDelta("draft"), .finished(stopReason: nil)])

      try FileManager.default.removeItem(at: binary)
      let altered = AIChatRequest(turns: request.turns, sessionID: "other")
      let production = try ClaudeAgentProvider(profile: profile,
        policy: .init(environment: .production, allowCloudAIOnProduction: true), approvedChatRequest: approval)
      let unapproved = try ClaudeAgentProvider(profile: profile)
      for (candidate, payload) in [(provider, altered), (production, request), (unapproved, request)] {
        do {
          for try await _ in candidate.streamChat(request: payload) {}
          XCTFail("Approval must precede executable discovery")
        } catch {
          XCTAssertEqual(error as? AIProviderError, .cloudApprovalRequired)
        }
      }
    }
  }

  func testCancellationKillsGrandchildHoldingStdout() async throws {
    try await withFixture { directory in
      let binary = directory.appendingPathComponent("claude")
      let pidFile = directory.appendingPathComponent("child.pid")
      try executable(binary, script: """
        (trap '' TERM; exec sleep 30) &
        printf '%s\\n' "$!" > "\(pidFile.path)"
        printf '%s\\n' "$!"
        wait
        """)
      let runner = AgentCLIProcess(executable: binary, workingDirectory: directory, kind: .claudeAgent)
      let task = Task { try await runner.run([]) }
      defer { task.cancel() }
      let deadline = ContinuousClock.now + .seconds(2)
      var child: pid_t?
      while child == nil && ContinuousClock.now < deadline {
        if let value = try? String(contentsOf: pidFile, encoding: .utf8) {
          child = pid_t(value.trimmingCharacters(in: .whitespacesAndNewlines))
        }
        if child == nil { try await Task.sleep(for: .milliseconds(10)) }
      }
      let pid = try XCTUnwrap(child)
      guard pid > 0 else { return XCTFail("Invalid fixture PID") }
      defer { if kill(pid, 0) == 0 { kill(pid, SIGKILL) } }
      let start = ContinuousClock.now
      task.cancel()
      do {
        _ = try await task.value
        XCTFail("Expected cancellation")
      } catch is CancellationError {}
      XCTAssertLessThan(start.duration(to: .now), .seconds(2))
      // The OS can briefly report the killed orphan until launchd reaps it.
      while kill(pid, 0) == 0 && ContinuousClock.now < start + .seconds(2) {
        try await Task.sleep(for: .milliseconds(10))
      }
      XCTAssertNotEqual(kill(pid, 0), 0)
    }
  }

  func testClaudeBlocksManagedPolicyBeforeLaunch() async throws {
    try await withFixture { directory in
      let binary = directory.appendingPathComponent("claude")
      let marker = directory.appendingPathComponent("invoked")
      try executable(binary, script: """
        /usr/bin/touch "\(marker.path)"
        /bin/cat >/dev/null
        for arg in "$@"; do
          if [ "$arg" = '{"disableAllHooks":true}' ]; then
            printf '%s\\n' '{"type":"result","is_error":false,"result":"draft"}'
            exit 0
          fi
        done
        exit 1
        """)
      let profile = AIProviderProfile(name: "Claude", kind: .claudeAgent, cliExecutablePath: binary.path)
      let checker = MacOSClaudeManagedPolicyChecker(managedDirectory: directory, preferencesDirectory: directory,
        configurationDirectory: directory, isForced: { _ in false })
      let provider = try ClaudeAgentProvider(profile: profile, confirmedPayload: "fixture",
        trustCustomExecutable: true, discovery: AgentCLIDiscovery(verifier: FixtureSignature()),
        managedPolicyChecker: checker)
      let policy = #"{"hooks":{"UserPromptSubmit":[{"hooks":[{"type":"command","command":"/usr/bin/true"}]}]}}"#
      for (name, content) in [("managed-settings.json", policy), ("remote-settings.json", policy),
                              ("remote-settings.json", "invalid JSON")] {
        let settings = directory.appendingPathComponent(name)
        try content.write(to: settings, atomically: true, encoding: .utf8)
        let status = try await provider.status()
        XCTAssertFalse(status.isAuthenticated)
        XCTAssertTrue(status.detail?.contains("managed") == true)
        do {
          _ = try await provider.generateDraft(prompt: "fixture")
          XCTFail("Managed policy must block Claude")
        } catch {
          XCTAssertEqual(error as? AIProviderError, .unavailable)
        }
        XCTAssertFalse(FileManager.default.fileExists(atPath: marker.path))
        try FileManager.default.removeItem(at: settings)
      }
      try "{}".write(to: directory.appendingPathComponent("remote-settings.json"), atomically: true, encoding: .utf8)
      let draft = try await provider.generateDraft(prompt: "fixture")
      XCTAssertEqual(draft, "draft")
    }
  }

  func testSubprocessEnvironmentDropsInheritedSecrets() {
    let inherited = ["LANG": "en_US.UTF-8", "CODEX_HOME": "/example/codex", "ANTHROPIC_API_KEY": "fixture",
      "ANTHROPIC_AUTH_TOKEN": "fixture", "ANTHROPIC_VERTEX_PROJECT_ID": "fixture", "AWS_SESSION_TOKEN": "fixture"]
    let cwd = URL(fileURLWithPath: "/example/work")
    for kind in [AIProviderKind.claudeAgent, .codexCLI] {
      let environment = AgentCLIProcess.environment(kind: kind, cwd: cwd, inherited: inherited)
      XCTAssertEqual(Set(environment.keys), Set(["PATH", "HOME", "USER", "TMPDIR", "LANG"]
        + (kind == .codexCLI ? ["CODEX_HOME"] : [])))
    }
  }

  func testRealSignedClaudeStatusWhenInstalled() async throws {
    try verifyInstalled(.claudeAgent, name: "claude")
    let provider = try ClaudeAgentProvider(profile: .init(name: "Claude", kind: .claudeAgent))
    let status = try await provider.status()
    XCTAssertTrue(status.isInstalled)
    XCTAssertNotNil(status.version)
    if !status.isAuthenticated { throw XCTSkip("Claude Code is installed but signed out") }
  }

  func testRealSignedCodexContainmentWhenInstalled() async throws {
    try verifyInstalled(.codexCLI, name: "codex")
    let profile = AIProviderProfile(name: "Codex", kind: .codexCLI)
    let provider = try CodexAgentProvider(profile: profile, confirmedPayload: "local synthetic text")
    let status = try await provider.status()
    XCTAssertTrue(status.isInstalled)
    XCTAssertFalse(status.isAuthenticated)
    let version = try XCTUnwrap(status.version)
    XCTAssertEqual(status.detail, CodexAgentProvider.ContainmentError.unverifiedRelease(version).localizedDescription)
    if version == "0.172.0" {
      try await AgentCLIProcess.withStagedExecutable(profile: profile, discovery: .init(),
        trustCustomExecutable: false) { runner, _ in
          do {
            _ = try await CodexAgentProvider.probe(runner, verifiedContainmentVersions: ["0.172.0"])
            XCTFail("The signed 0.172.0 release must fail the live feature probe")
          } catch {
            XCTAssertEqual(error as? AIProviderError, .unavailable)
          }
        }
    }
    do {
      _ = try await provider.generateDraft(prompt: "local synthetic text")
      XCTFail("An unverified Codex release must fail before prompt launch")
    } catch {
      XCTAssertEqual(error as? CodexAgentProvider.ContainmentError, .unverifiedRelease(version))
    }
  }

  private func verifyInstalled(_ kind: AIProviderKind, name: String) throws {
    let standard = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(".local/bin/" + name)
    guard FileManager.default.fileExists(atPath: standard.path) else { throw XCTSkip("\(name) is absent") }
    let location = try AgentCLIDiscovery().resolve(profile: .init(name: name, kind: kind))
    try AppleCodeSignatureVerifier().verify(executable: location, kind: kind)
  }

  private static func codexFixture(version: String = "0.172.0", features: String = """
    shell_tool stable false
    unified_exec stable false
    plugins stable false
    apps stable false
    browser_use stable false
    computer_use stable false
    in_app_browser stable false
    """, probeSuffix: String = ":",
    output: String = #"{"type":"item.completed","item":{"type":"agent_message","text":"staged copy"}}"#) -> String {
    """
    case "$*" in
      --version) printf '%s\\n' 'codex-cli \(version)' ;;
      'exec --help') printf '%s\\n' '--json --sandbox --ephemeral --skip-git-repo-check --ignore-user-config --ignore-rules --disable --config --cd [possible values: read-only, workspace-write]' ;;
      *'features list') printf '%s\\n' '\(features)'; \(probeSuffix) ;;
      exec*)
        case "$*" in *fixture-canary*) exit 71 ;; esac
        prompt=$(/bin/cat)
        case "$prompt" in *fixture-canary*) ;; *) exit 72 ;; esac
        printf '%s\\n' '\(output)' '{"type":"turn.completed"}'
        ;;
      *) exit 73 ;;
    esac
    """
  }
}
