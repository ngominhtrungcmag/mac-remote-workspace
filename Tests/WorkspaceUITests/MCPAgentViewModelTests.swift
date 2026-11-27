@testable import AppCore
import AppKit
import Darwin
import SwiftUI
import Foundation
import Testing
@testable import MacRemoteWorkspace

@MainActor
struct MCPAgentViewModelTests {
  @Test func disabledByDefaultAndShutdownPreservesPreference() async {
    let suite = "mcp-tests-\(UUID())"
    let defaults = UserDefaults(suiteName: suite)!
    defer { defaults.removePersistentDomain(forName: suite) }
    let service = MCPAgentService(socketPath: "")
    let model = MCPAgentViewModel(service: service, defaults: defaults, socketPath: "")
    #expect(!model.isEnabled)
    await model.launch()
    #expect(!(await service.snapshot()).isEnabled)
    await model.setEnabled(true)
    await model.shutdown()
    #expect(!(await service.snapshot()).isEnabled)
    #expect(defaults.bool(forKey: MCPAgentViewModel.enabledKey))
  }

  @Test func configRequiresConfirmationAndRejectsStaleFiles() async throws {
    let home = URL(fileURLWithPath: "/private/tmp", isDirectory: true).appendingPathComponent(UUID().uuidString)
    try FileManager.default.createDirectory(at: home, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: home) }
    let client = try #require(MCPAgentClient.all.first { $0.id == "claude-desktop" })
    let path = try #require(client.configPath(homeDirectory: home.path))
    let url = URL(fileURLWithPath: path)
    try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
    let model = MCPAgentViewModel(service: MCPAgentService(), homeDirectory: home.path, helperPath: "/test/mrw-mcp")
    await model.prepareConfigEdit(client, remove: false)
    let review = try #require(model.configReview)
    #expect(review.path == path)
    #expect(!FileManager.default.fileExists(atPath: path))
    model.cancelConfigEdit()
    await model.confirmConfigEdit(review)
    #expect(!FileManager.default.fileExists(atPath: path))

    await model.prepareConfigEdit(client, remove: false)
    let stale = try #require(model.configReview)
    let changed = Data("{}".utf8)
    try changed.write(to: url)
    await model.confirmConfigEdit(stale)
    #expect(model.configError != nil)
    #expect(try Data(contentsOf: url) == changed)

    await model.prepareConfigEdit(client, remove: false)
    let fresh = try #require(model.configReview)
    await model.confirmConfigEdit(fresh)
    #expect(model.configError == nil)
    let backup = path + ".mrw-backup"
    #expect(try Data(contentsOf: URL(fileURLWithPath: backup)) == changed)
    let attributes = try FileManager.default.attributesOfItem(atPath: backup)
    #expect((attributes[.posixPermissions] as? NSNumber)?.intValue == 0o600)
  }

  @Test func pendingApprovalFollowsVisibleAndKeyWindows() async throws {
    let suite = "mcp-tests-\(UUID())"
    let defaults = UserDefaults(suiteName: suite)!
    defer { defaults.removePersistentDomain(forName: suite) }
    let service = MCPAgentService(socketPath: "")
    let model = MCPAgentViewModel(service: service, defaults: defaults, socketPath: "")
    await model.setEnabled(true)

    let primary = UUID()
    let secondary = UUID()
    model.updateApprovalPresenter(id: primary, isEligible: true, isKey: false)
    model.updateApprovalPresenter(id: secondary, isEligible: true, isKey: true)

    let client = MCPClientIdentity(reportedName: "test", executablePath: "/test/agent", isInitialized: true)
    await service.attachPeer(client.peerID, executablePath: client.executablePath)
    let request = Task { await service.callTool("sessions_list", arguments: [:], client: client) }
    do {
      #expect(await waitUntil { model.pendingApprovals.first?.peerID == client.peerID })
      let approval = try #require(model.pendingApprovals.first)
      #expect(model.approval(for: secondary)?.id == approval.id)

      model.updateApprovalPresenter(id: secondary, isEligible: true, isKey: false)
      model.updateApprovalPresenter(id: primary, isEligible: true, isKey: true)
      #expect(model.approval(for: primary)?.id == approval.id)

      model.updateApprovalPresenter(id: primary, isEligible: false, isKey: false)
      #expect(model.approval(for: primary) == nil)
      #expect(model.approval(for: secondary)?.id == approval.id)

      model.updateApprovalPresenter(id: secondary, isEligible: false, isKey: false)
      #expect(model.approval(for: secondary) == nil)
      model.updateApprovalPresenter(id: secondary, isEligible: true, isKey: false)
      model.updateApprovalPresenter(id: primary, isEligible: true, isKey: true)
      #expect(model.approval(for: primary)?.id == approval.id)
      #expect(model.approval(for: secondary) == nil)
    } catch {
      await model.shutdown()
      throw error
    }
    await model.shutdown()
    _ = await request.value
  }

  @Test func miniaturizingWindowHandsPendingApprovalToAnotherWindow() async throws {
    let suite = "mcp-tests-\(UUID())"
    let defaults = UserDefaults(suiteName: suite)!
    defer { defaults.removePersistentDomain(forName: suite) }
    let service = MCPAgentService(socketPath: "")
    let model = MCPAgentViewModel(service: service, defaults: defaults, socketPath: "")
    await model.setEnabled(true)

    func makeWindow() -> NSWindow {
      let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 400, height: 300),
                            styleMask: [.titled, .closable, .miniaturizable], backing: .buffered, defer: false)
      window.isReleasedWhenClosed = false
      window.contentView = NSHostingView(rootView: Text("Test").modifier(MCPApprovalDialogModifier(model: model)))
      window.makeKeyAndOrderFront(nil)
      return window
    }
    let windowA = makeWindow()
    let windowB = makeWindow()
    defer { windowA.close(); windowB.close() }

    #expect(await waitUntil { windowA.isVisible && windowB.isVisible })
    windowA.miniaturize(nil)
    #expect(await waitUntil { windowA.isMiniaturized })

    let client = MCPClientIdentity(reportedName: "test", executablePath: "/test/agent", isInitialized: true)
    await service.attachPeer(client.peerID, executablePath: client.executablePath)
    let request = Task { await service.callTool("sessions_list", arguments: [:], client: client) }
    #expect(await waitUntil { windowB.attachedSheet != nil })
    #expect(windowA.attachedSheet == nil)
    await model.shutdown()
    _ = await request.value
  }

  @Test func attachmentDecisionsGrantsAndEmergencyStop() async throws {
    let suite = "mcp-tests-\(UUID())"
    let defaults = UserDefaults(suiteName: suite)!
    defer { defaults.removePersistentDomain(forName: suite) }
    let service = MCPAgentService(socketPath: "")
    let model = MCPAgentViewModel(service: service, defaults: defaults, socketPath: "")
    await model.setEnabled(true)
    do {
      try await checkConsentAndGrants(model, service: service)
    } catch {
      await model.shutdown()
      throw error
    }
    await model.shutdown()
  }

  private func checkConsentAndGrants(_ model: MCPAgentViewModel, service: MCPAgentService) async throws {
    let primary = UUID()
    let secondary = UUID()
    model.updateApprovalPresenter(id: primary, isEligible: true, isKey: true)
    model.updateApprovalPresenter(id: secondary, isEligible: true, isKey: false)
    defer { model.unmountApprovalPresenter(secondary) }

    let denied = MCPClientIdentity(reportedName: "ignored", executablePath: "/test/agent", isInitialized: true)
    await service.attachPeer(denied.peerID, executablePath: denied.executablePath)
    await withTaskGroup(of: MCPToolResult.self) { group in
      group.addTask { await service.callTool("sessions_list", arguments: [:], client: denied) }
      guard await waitUntil({ model.pendingApprovals.first?.peerID == denied.peerID }),
        let approval = model.pendingApprovals.first else {
        await service.shutdown()
        Issue.record("No denial prompt")
        return
      }
      #expect(model.approval(for: primary)?.id == approval.id)
      #expect(model.approval(for: secondary) == nil)
      model.unmountApprovalPresenter(primary)
      #expect(model.approval(for: primary) == nil)
      #expect(model.approval(for: secondary)?.id == approval.id)
      await model.denyConnection(approval.id)
      #expect(await group.next() == .error("CONSENT_DECLINED"))
    }

    let approved = MCPClientIdentity(reportedName: "ignored", executablePath: "/test/agent", isInitialized: true)
    await service.attachPeer(approved.peerID, executablePath: approved.executablePath)
    await withTaskGroup(of: MCPToolResult.self) { group in
      group.addTask { await service.callTool("sessions_list", arguments: [:], client: approved) }
      guard await waitUntil({ model.pendingApprovals.first?.peerID == approved.peerID }),
        let approval = model.pendingApprovals.first else {
        await service.shutdown()
        Issue.record("No approval prompt")
        return
      }
      await model.approveConnection(approval.id)
      #expect(await group.next() != .error("CONSENT_DECLINED"))
    }
    #expect(await waitUntil { model.connectedClients.contains { $0.id == approved.peerID && $0.isApproved } })

    let registration = MCPLiveSessionRegistration(registry: service.registry, protocolKind: .rdp, environment: .production)
    registration.updateState(.connected)
    #expect(await waitUntil { model.sessions.first?.state == .connected })
    let reviewed = try #require(model.sessions.first)
    await #expect(throws: MCPLiveSessionRegistry.SharingError.productionOverrideRequired) {
      try await model.grantSessionAccess(peerID: approved.peerID, sessionID: reviewed.id, expectedEpoch: reviewed.epoch,
                                         capabilities: [.sessionMetadata])
    }
    registration.updateState(.disconnected)
    registration.updateState(.connected)
    #expect(await waitUntil {
      model.sessions.first?.state == .connected && model.sessions.first?.epoch != reviewed.epoch
    })
    await #expect(throws: MCPLiveSessionRegistry.SharingError.staleEpoch) {
      try await model.grantSessionAccess(peerID: approved.peerID, sessionID: reviewed.id, expectedEpoch: reviewed.epoch,
                                         capabilities: [.sessionMetadata], allowProductionOverride: true)
    }
    let current = try #require(model.sessions.first)
    try await model.grantSessionAccess(peerID: approved.peerID, sessionID: current.id, expectedEpoch: current.epoch,
                                       capabilities: [.sessionMetadata], allowProductionOverride: true)
    #expect(await waitUntil { model.activeGrants.count == 1 })

    await model.stopAllAgents()
    #expect(await waitUntil { model.isStopped && model.activeGrants.isEmpty && model.connectedClients.isEmpty })

    registration.close()
    #expect(await waitUntil { model.sessions.isEmpty })
  }

  @Test(.enabled(if: ProcessInfo.processInfo.environment["MRW_NATIVE_FIXTURE_ROOT"] != nil))
  func authenticatedSSHSessionCanGrantAndStopSharing() async throws {
    let env = ProcessInfo.processInfo.environment
    let address = try #require(env["MRW_NATIVE_SSH_HOST"])
    let port = try #require(env["MRW_NATIVE_SSH_PORT"].flatMap(Int.init))
    let username = try #require(env["MRW_NATIVE_SSH_USER"])
    let root = try #require(env["MRW_NATIVE_FIXTURE_ROOT"])
    let agentSocket = try #require(env["MRW_NATIVE_AGENT_SOCK"])
    let suite = "mcp-tests-\(UUID())"
    let defaults = UserDefaults(suiteName: suite)!
    defer { defaults.removePersistentDomain(forName: suite) }
    let service = MCPAgentService(socketPath: "")
    let model = MCPAgentViewModel(service: service, defaults: defaults, socketPath: "")
    await model.setEnabled(true)
    defer { Task { await model.shutdown() } }

    let peer = MCPClientIdentity(reportedName: "ignored", executablePath: "/test/agent", isInitialized: true)
    await service.attachPeer(peer.peerID, executablePath: peer.executablePath)
    await withTaskGroup(of: MCPToolResult.self) { group in
      group.addTask { await service.callTool("sessions_list", arguments: [:], client: peer) }
      if await waitUntil({ model.pendingApprovals.first?.peerID == peer.peerID }),
         let approval = model.pendingApprovals.first {
        await model.approveConnection(approval.id)
        #expect(await group.next() != .error("CONSENT_DECLINED"))
      } else {
        await model.shutdown()
        Issue.record("No approval prompt")
      }
    }

    let ssh = SSHSessionViewModel(
      host: HostRecord(id: "fixture", workspaceID: "fixture", displayName: "SSH fixture",
                       address: address, environment: .development, version: 1),
      mcpRegistry: service.registry
    )
    defer { ssh.disconnect() }
    ssh.startSSHSession(configuration: NativeSSHConfiguration(
      host: address, port: port, username: username,
      knownHostsFileURL: URL(fileURLWithPath: root).appendingPathComponent("known_hosts"),
      authentication: .agent(socketURL: URL(fileURLWithPath: agentSocket))
    ))
    #expect(await waitUntil { model.sessions.first?.state == .connected })
    let session = try #require(model.sessions.first)
    #expect(session.protocolKind == .ssh)
    try await model.grantSessionAccess(peerID: peer.peerID, sessionID: session.id, expectedEpoch: session.epoch,
                                       capabilities: [.sessionMetadata])
    #expect(await waitUntil {
      model.activeGrants.contains { $0.sessionID == session.id && $0.epoch == session.epoch }
    })
    await model.stopSharing(sessionID: session.id)
    #expect(await waitUntil { model.activeGrants.isEmpty })

    try await model.grantSessionAccess(peerID: peer.peerID, sessionID: session.id, expectedEpoch: session.epoch,
                                       capabilities: [.sessionMetadata])
    ssh.disconnect()
    #expect(await waitUntil {
      model.activeGrants.isEmpty && model.sessions.first?.state == .disconnected &&
        model.sessions.first?.epoch != session.epoch
    })
  }

  @Test func shutdownCancelsPendingApprovalAndObservation() async {
    let suite = "mcp-tests-\(UUID())"
    let defaults = UserDefaults(suiteName: suite)!
    defer { defaults.removePersistentDomain(forName: suite) }
    let service = MCPAgentService(socketPath: "")
    let model = MCPAgentViewModel(service: service, defaults: defaults, socketPath: "")
    await model.setEnabled(true)

    let peer = MCPClientIdentity(reportedName: "ignored", executablePath: "/test/agent", isInitialized: true)
    await service.attachPeer(peer.peerID, executablePath: peer.executablePath)
    async let result = service.callTool("sessions_list", arguments: [:], client: peer)
    #expect(await waitUntil { !model.pendingApprovals.isEmpty })
    await model.shutdown()
    #expect(await result == .error("DISABLED"))
    #expect(model.snapshot == nil)
    #expect(!(await service.snapshot()).isListening)
  }

  #if DEBUG
  enum QueuedProposal: CaseIterable {
    case enter, interrupt, replies, unfinished, delete, killLine, revoke, stop, partial
    case escaped, quoted, heredoc, binaryOperator, compound, opaque, balanced, interruptThenType
    case singleQuote, backtick, pipe, orOperator, parenthesis, brace, closedHeredoc, hereString, substitution

    case functionHeader, spacedFunctionHeader, namedFunction, namedFunctionWithParens, completeFunction
    case functionKeyword, functionWithSubshell, tabbedFunctionHeader

    var shellInput: String? {
      switch self {
      case .escaped: "echo \u{5C}\r"
      case .quoted: "echo \"unclosed\r"
      case .singleQuote: "echo 'unclosed\r"
      case .backtick: "echo `date\r"
      case .pipe: "echo ok | # comment\r"
      case .orOperator: "echo ok ||\r"
      case .parenthesis: "(echo ok\r"
      case .brace: "{ echo ok\r"
      case .closedHeredoc: "cat <<-'EOF'\r\tbody\r\tEOF\r"
      case .hereString: "cat <<< 'ok'\r"
      case .substitution: "echo \"$(echo\rhello)\"\r"
      case .heredoc: "cat <<EOF\r"
      case .binaryOperator: "echo ok &&\r"
      case .compound: "if true; then\r"
      case .opaque: "draft\u{15}\r"
      case .balanced: "if true; then\recho hello\rfi\r"
      case .interruptThenType: "echo \u{5C}\r\u{3}draft"
      case .functionHeader: "foo()\r"
      case .tabbedFunctionHeader: "foo\t()\r"
      case .spacedFunctionHeader: "foo ()\r"
      case .namedFunction: "function foo\r"
      case .namedFunctionWithParens: "function foo()\r"
      case .completeFunction: "foo() { echo hi; }\r"
      case .functionKeyword: "function\r"
      case .functionWithSubshell: "foo()\r(echo hi)\r"
      default: nil
      }
    }
  }

  @Test(.timeLimit(.minutes(1)), arguments: QueuedProposal.allCases)
  func approvedProposalUsesSSHIOQueue(_ scenario: QueuedProposal) async throws {
    var fds: [Int32] = [-1, -1]
    try #require(socketpair(AF_UNIX, SOCK_STREAM, 0, &fds) == 0)
    let reader = fds[0]
    let writer = fds[1]
    let session = NativeSSHSession(testWriteFD: writer)
    defer { session.close(); Darwin.close(reader) }
    try #require(fcntl(writer, F_SETFL, O_NONBLOCK) == 0)
    try #require(fcntl(reader, F_SETFL, O_NONBLOCK) == 0)
    if scenario == .partial {
      var capacity: Int32 = 4096
      try #require(setsockopt(writer, SOL_SOCKET, SO_SNDBUF, &capacity,
                              socklen_t(MemoryLayout<Int32>.size)) == 0)
    }

    let service = MCPAgentService(socketPath: "", permissions: .init(isEnabled: true, allowSSHPropose: true))
    let model = MCPAgentViewModel(service: service, socketPath: "")
    let ssh = SSHSessionViewModel(
      host: HostRecord(id: "fixture", workspaceID: "fixture", displayName: "SSH fixture",
                       address: "localhost", environment: .development, version: 1),
      mcpRegistry: service.registry
    )
    defer { ssh.disconnect() }
    ssh.installTestSSHSession(session)
    let peer = MCPClientIdentity(reportedName: "test", executablePath: "/test/agent", isInitialized: true)
    await service.attachPeer(peer.peerID, executablePath: peer.executablePath)
    let snapshots = await service.onSnapshotChange
    let request = Task { await service.callTool("sessions_list", arguments: [:], client: peer) }
    for await snapshot in snapshots {
      if let approval = snapshot.pendingApproval {
        await service.resolveApproval(id: approval.id, allow: true)
        break
      }
    }
    _ = await request.value
    try #require(await waitUntil { ssh.mcpRegistration.currentEpoch != nil })
    let id = try #require(ssh.mcpRegistration.id)
    let epoch = try #require(ssh.mcpRegistration.currentEpoch)
    let grant = try await service.grantSession(peerID: peer.peerID, sessionID: id, expectedEpoch: epoch,
                                               capabilities: [.sessionMetadata, .sshPropose], durationSeconds: 60)
    let command = scenario == .partial ? "echo " + String(repeating: "x", count: 8187) : "pwd"
    let response = await service.callTool(
      "ssh_propose_command", arguments: [
        "sessionId": .string(id.uuidString), "epoch": .string(epoch.uuidString), "command": .string(command),
      ], client: peer
    )
    try #require(!response.isError)
    let proposal = try #require(await service.snapshot().pendingSSHProposals.first)

    let queueGate = DispatchSemaphore(value: 0)
    let replies = Array("\u{1B}[?1;2c\u{1B}[>0;1;0c\u{1B}[4;2R\u{1B}]10;rgb:00/00/00\u{7}\u{1B}]11;rgb:00/00/00\u{1B}\\"
      .utf8)
    let typed = Array("draft".utf8)
    if scenario != .partial {
      ssh.enqueueTestIO { _ = queueGate.wait(timeout: .now() + 8) }
      if scenario == .replies {
        ssh.sendRaw(replies[...])
      } else if let input = scenario.shellInput {
        ssh.send(input)
      } else {
        ssh.send("draft")
        switch scenario {
        case .enter, .revoke, .stop: ssh.sendRaw([UInt8(13)][...])
        case .interrupt: ssh.sendControlCharacter("C")
        case .delete: ssh.sendControlCharacter("D")
        case .killLine: ssh.sendControlCharacter("U")
        default: break
        }
      }
    }
    defer { queueGate.signal() }
    let approval = Task { await model.approveProposal(proposal, session: ssh) }
    if scenario != .partial {
      let arguments: MCPJSONValue = [
        "sessionId": .string(id.uuidString), "epoch": .string(epoch.uuidString),
        "proposalId": .string(proposal.id.uuidString),
      ]
      let deadline = ContinuousClock.now + .seconds(2)
      var sending = false
      repeat {
        let status = await service.callTool("ssh_proposal_status", arguments: arguments, client: peer)
        sending = status.jsonValue.compactText.contains("sending")
        if !sending { try await Task.sleep(for: .milliseconds(10)) }
      } while !sending && ContinuousClock.now < deadline
      #expect(sending)
      if scenario == .revoke { await service.revokeGrant(grantID: grant.id) }
      if scenario == .stop { await service.stopAgents() }
    }
    queueGate.signal()
    let result = await approval.value

    var bytes = [UInt8](repeating: 0, count: 8193)
    var received: [UInt8] = []
    while true {
      let count = Darwin.read(reader, &bytes, bytes.count)
      guard count > 0 else { break }
      received.append(contentsOf: bytes.prefix(count))
    }
    switch scenario {
    case .balanced, .closedHeredoc, .hereString, .substitution, .completeFunction, .functionWithSubshell:
      #expect(result == .sent)
      #expect(received == Array((try #require(scenario.shellInput) + "pwd\n").utf8))
    case .escaped, .quoted, .heredoc, .binaryOperator, .compound, .opaque, .interruptThenType,
         .singleQuote, .backtick, .pipe, .orOperator, .parenthesis, .brace,
         .functionHeader, .spacedFunctionHeader, .namedFunction, .namedFunctionWithParens,
         .functionKeyword, .tabbedFunctionHeader:
      #expect(result == .unfinishedLine)
      #expect(received == Array(try #require(scenario.shellInput).utf8))
      #expect(ssh.status == .running && session.isAuthenticated)
      if scenario == .escaped || scenario == .functionHeader {
        ssh.sendControlCharacter("C")
        let retry = await service.callTool(
          "ssh_propose_command", arguments: [
            "sessionId": .string(id.uuidString), "epoch": .string(epoch.uuidString), "command": .string(command),
          ], client: peer
        )
        try #require(!retry.isError)
        let next = try #require(await service.snapshot().pendingSSHProposals.first)
        #expect(await model.approveProposal(next, session: ssh) == .sent)
        let count = Darwin.read(reader, &bytes, bytes.count)
        #expect(count == 5)
        #expect(Array(bytes.prefix(max(0, count))) == [3] + Array("pwd\n".utf8))
      }
    case .enter, .interrupt, .replies:
      #expect(result == .sent)
      let prefix = scenario == .replies ? replies : typed + [scenario == .enter ? 13 : 3]
      #expect(received == prefix + Array("pwd\n".utf8))
    case .unfinished, .delete, .killLine:
      #expect(result == .unfinishedLine)
      let suffix: [UInt8] = scenario == .delete ? [4] : scenario == .killLine ? [21] : []
      #expect(received == typed + suffix)
      #expect(ssh.status == .running && session.isAuthenticated)
    case .stop, .revoke:
      #expect(result == .cancelled)
      #expect(received == typed + [13])
      #expect(session.isAuthenticated)
    case .partial:
      #expect(result == .partialWriteDisconnected)
      #expect(ssh.status == .disconnected(exitCode: nil))
      #expect(!received.isEmpty && received.count < command.utf8.count + 1)
      #expect(!received.contains(10))
      #expect(!session.isAuthenticated)
    }
    await service.shutdown()
  }
  #endif

  private func waitUntil(_ predicate: () -> Bool) async -> Bool {
    let deadline = ContinuousClock.now + .seconds(2)
    while !predicate(), ContinuousClock.now < deadline {
      try? await Task.sleep(for: .milliseconds(10))
    }
    return predicate()
  }
}
