import Darwin
import Foundation
import os
import Testing
@testable import AppCore

struct MCPSSHProposalTests {
  private final class Clock: MCPMonotonicClock, Sendable {
    let time = OSAllocatedUnfairLock(initialState: UInt64(0))
    func nowNanoseconds() -> UInt64 { time.withLock { $0 } }
  }

  private struct Fixture {
    let service: MCPAgentService
    let peer: MCPClientIdentity
    let session: MCPLiveSessionRecord
    let grant: MCPSessionGrant

    func call(_ tool: String, key: String, value: String) async -> MCPToolResult {
      await service.callTool(tool, arguments: [
        "sessionId": .string(session.id.uuidString), "epoch": .string(session.epoch.uuidString),
        key: .string(value),
      ], client: peer)
    }

    func propose(_ command: String) async -> MCPToolResult {
      await call("ssh_propose_command", key: "command", value: command)
    }
  }

  private func approvePeer(_ service: MCPAgentService, _ peer: MCPClientIdentity) async {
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
  }

  private func fixture(clock: Clock = Clock()) async throws -> Fixture {
    let service = MCPAgentService(socketPath: "", permissions: .init(isEnabled: true, allowSSHPropose: true), clock: clock)
    let peer = MCPClientIdentity(reportedName: "CLIENT_CANARY", executablePath: "/test/CLIENT_CANARY", isInitialized: true)
    await approvePeer(service, peer)
    let registered = await service.registry.register(protocolKind: .ssh, sharingAlias: "ALIAS_CANARY")
    await service.registry.updateState(sessionID: registered.id, state: .connected)
    let session = try #require(await service.registry.allSessions().first)
    let grant = try await service.grantSession(
      peerID: peer.peerID, sessionID: session.id, expectedEpoch: session.epoch,
      capabilities: [.sessionMetadata, .sshPropose], durationSeconds: 900
    )
    return Fixture(service: service, peer: peer, session: session, grant: grant)
  }

  @Test(.timeLimit(.minutes(1))) func validatesAndSendsOnce() async throws {
    let f = try await fixture()
    for command in ["echo token=literal", "echo\u{1B}", "echo\nls", String(repeating: "a", count: 8193)] {
      #expect(await f.propose(command) == .error("INVALID_REQUEST"))
    }
    for (command, risk) in [("echo COMMAND_CANARY", "readOnly"), ("mkdir example", "stateChanging"), ("rm -rf example", "destructive")] {
      let response = await f.propose(command)
      #expect(!response.isError)
      #expect(await f.propose("pwd") == .error("TOOL_ERROR"))
      let proposal = try #require(await f.service.snapshot().pendingSSHProposals.first)
      #expect(proposal.risk.rawValue == risk)
      let writes = OSAllocatedUnfairLock(initialState: [String]())
      let send: MCPSSHProposalService.Sender = { payload, fence in
        fence.withFirstWriteFence(epochIsLive: OSAllocatedUnfairLock(initialState: true)) {
          writes.withLock { $0.append(payload) }
          return 1
        } == nil ? .cancelled : .sent
      }
      #expect(writes.withLock { $0.isEmpty })
      #expect(await f.service.approveSSHProposal(proposal, send: send) == .sent)
      #expect(await f.service.approveSSHProposal(proposal, send: send) == .cancelled)
      #expect(writes.withLock { $0 } == [command + "\n"])
      let status = await f.call("ssh_proposal_status", key: "proposalId", value: proposal.id.uuidString)
      #expect(status.jsonValue.compactText.contains("approvedAndSent"))
    }
    let activity = String(reflecting: await f.service.snapshot().activity)
    for canary in ["COMMAND_CANARY", "CLIENT_CANARY", "ALIAS_CANARY"] {
      #expect(!activity.contains(canary))
    }
    await f.service.shutdown()
  }

  @Test(.timeLimit(.minutes(1))) func proposalIsPrivateToItsAttachmentAndRequiresItsOwnCapability() async throws {
    let f = try await fixture()
    let peer = MCPClientIdentity(reportedName: "second", executablePath: "/test/second", isInitialized: true)
    await approvePeer(f.service, peer)
    let metadataGrant = try await f.service.grantSession(
      peerID: peer.peerID, sessionID: f.session.id, expectedEpoch: f.session.epoch,
      capabilities: [.sessionMetadata], durationSeconds: 900
    )
    let metadataOnly = Fixture(service: f.service, peer: peer, session: f.session, grant: metadataGrant)
    #expect(await metadataOnly.propose("pwd") == .error("ACCESS_DENIED"))

    let grant = try await f.service.grantSession(
      peerID: peer.peerID, sessionID: f.session.id, expectedEpoch: f.session.epoch,
      capabilities: [.sessionMetadata, .sshPropose], durationSeconds: 900
    )
    let second = Fixture(service: f.service, peer: peer, session: f.session, grant: grant)
    #expect(!(await f.propose("pwd")).isError)
    let proposal = try #require(await f.service.snapshot().pendingSSHProposals.first)
    #expect(await second.propose("pwd") == .error("TOOL_ERROR"))
    for tool in ["ssh_proposal_status", "ssh_proposal_cancel"] {
      #expect(await second.call(tool, key: "proposalId", value: proposal.id.uuidString) == .error("ACCESS_DENIED"))
    }
    #expect(await f.service.snapshot().pendingSSHProposals == [proposal])
    await f.service.shutdown()
  }

  @Test(.timeLimit(.minutes(1))) func productionProposalSharingRequiresExplicitOverride() async throws {
    let f = try await fixture()
    let registered = await f.service.registry.register(protocolKind: .ssh, environmentTag: "production")
    let epoch = UUID()
    await f.service.registry.updateState(sessionID: registered.id, state: .connected, newEpoch: epoch)
    await #expect(throws: MCPLiveSessionRegistry.SharingError.productionOverrideRequired) {
      try await f.service.grantSession(
        peerID: f.peer.peerID, sessionID: registered.id, expectedEpoch: epoch,
        capabilities: [.sessionMetadata, .sshPropose], durationSeconds: 900
      )
    }
    let grant = try await f.service.grantSession(
      peerID: f.peer.peerID, sessionID: registered.id, expectedEpoch: epoch,
      capabilities: [.sessionMetadata, .sshPropose], durationSeconds: 900, allowProductionOverride: true
    )
    #expect(grant.capabilities.contains(.sshPropose))
    await f.service.shutdown()
  }

  @Test(.timeLimit(.minutes(1)), arguments: [false, true])
  func sendingCannotReplayAndRevocationFencesFirstWrite(stop: Bool) async throws {
    let f = try await fixture()
    #expect(!(await f.propose("pwd")).isError)
    let proposal = try #require(await f.service.snapshot().pendingSSHProposals.first)
    let (started, signal) = AsyncStream<Void>.makeStream()
    let (resume, release) = AsyncStream<Void>.makeStream()
    let writes = OSAllocatedUnfairLock(initialState: 0)
    let approval = Task {
      await f.service.approveSSHProposal(proposal) { _, fence in
        signal.yield(())
        for await _ in resume { break }
        let written = fence.withFirstWriteFence(epochIsLive: OSAllocatedUnfairLock(initialState: true)) {
          writes.withLock { $0 += 1 }
          return 1
        }
        return written == nil ? .cancelled : .sent
      }
    }
    var iterator = started.makeAsyncIterator()
    _ = await iterator.next()
    defer { release.finish() }
    #expect(await f.service.snapshot().pendingSSHProposals.isEmpty)
    #expect(await f.call("ssh_proposal_status", key: "proposalId", value: proposal.id.uuidString)
      .jsonValue.compactText.contains("sending"))
    #expect(await f.service.approveSSHProposal(proposal) { _, _ in
      Issue.record("The proposal was already consumed")
      return .sent
    } == .cancelled)
    if stop { await f.service.stopAgents() }
    else { await f.service.revokeGrant(grantID: f.grant.id) }
    release.yield(())
    #expect(await approval.value == .cancelled)
    #expect(writes.withLock { $0 } == 0)
    await f.service.shutdown()
  }

  @Test(.timeLimit(.minutes(1)))
  func replacementRacesWithFirstWriteRetries() async throws {
    let f = try await fixture()
    let epochIsLive = OSAllocatedUnfairLock(initialState: true)
    for _ in 0..<32 {
      #expect(!(await f.propose("pwd")).isError)
      let proposal = try #require(await f.service.snapshot().pendingSSHProposals.first)
      let result = await f.service.approveSSHProposal(proposal) { _, fence in
        let (started, signal) = AsyncStream<Void>.makeStream(bufferingPolicy: .bufferingNewest(1))
        let retries = Task.detached {
          for _ in 0..<256 {
            let count = fence.withFirstWriteFence(epochIsLive: epochIsLive) { -1 }
            signal.yield(())
            if count == nil { break }
            await Task.yield()
          }
        }
        var iterator = started.makeAsyncIterator()
        _ = await iterator.next()
        signal.finish()
        do {
          try await f.service.grantSession(
            peerID: f.peer.peerID, sessionID: f.session.id, expectedEpoch: f.session.epoch,
            capabilities: [.sessionMetadata, .sshPropose], durationSeconds: 900
          )
        } catch {
          Issue.record("Grant replacement failed: \(error)")
        }
        await retries.value
        let count = fence.withFirstWriteFence(epochIsLive: epochIsLive) {
          Issue.record("A replaced grant reached the first write")
          return 1
        }
        return count == nil ? .cancelled : .sent
      }
      #expect(result == .cancelled)
    }
    await f.service.shutdown()
  }

  private static func mutateAndAttemptWrite(
    registry: isolated MCPLiveSessionRegistry, grant: MCPSessionGrant,
    fence: MCPSSHProposalAuthorization, rotateEpoch: Bool, writes: OSAllocatedUnfairLock<Int>
  ) -> MCPSSHProposalSendResult {
    if rotateEpoch {
      registry.updateState(sessionID: grant.sessionID, state: .connected, newEpoch: UUID())
    } else {
      registry.revokeGrant(grantID: grant.id)
    }
    // Attempt byte zero before any registry observer can refresh proposal state.
    return fence.withFirstWriteFence(epochIsLive: OSAllocatedUnfairLock(initialState: true)) {
      writes.withLock { $0 += 1 }
      return 1
    } == nil ? .cancelled : .sent
  }

  @Test(.timeLimit(.minutes(1)), arguments: [false, true])
  func directRegistryMutationFencesQueuedWrite(rotateEpoch: Bool) async throws {
    let f = try await fixture()
    #expect(!(await f.propose("pwd")).isError)
    let proposal = try #require(await f.service.snapshot().pendingSSHProposals.first)
    let (started, signal) = AsyncStream<Void>.makeStream()
    let (resume, release) = AsyncStream<Void>.makeStream()
    let writes = OSAllocatedUnfairLock(initialState: 0)

    let approval = Task {
      await f.service.approveSSHProposal(proposal) { _, fence in
        signal.yield(())
        for await _ in resume { break }
        return await Self.mutateAndAttemptWrite(
          registry: f.service.registry, grant: f.grant, fence: fence, rotateEpoch: rotateEpoch, writes: writes
        )
      }
    }
    var iterator = started.makeAsyncIterator()
    _ = await iterator.next()
    release.yield(())
    release.finish()
    #expect(await approval.value == .cancelled)
    #expect(writes.withLock { $0 } == 0)
    await f.service.shutdown()
  }

  #if DEBUG
  @Test func nonblockingPipeRetriesFirstWriteAfterEAGAIN() throws {
    var fds: [Int32] = [-1, -1]
    try #require(pipe(&fds) == 0)
    let reader = fds[0]
    let writer = fds[1]
    let session = NativeSSHSession(testWriteFD: writer)
    defer { session.close(); Darwin.close(reader) }
    try #require(fcntl(writer, F_SETFL, O_NONBLOCK) == 0)
    let filler = [UInt8](repeating: 1, count: 4096)
    while Darwin.write(writer, filler, filler.count) > 0 {}
    try #require(errno == EAGAIN)
    let payload = Data("pwd\n".utf8)
    var attempts = 0
    let result = session.writeApprovedProposal(payload, timeout: 1) { write in
      attempts += 1
      let count = write()
      if attempts == 1 {
        let writeError = errno
        #expect(count == -1 && writeError == EAGAIN)
        var drained = [UInt8](repeating: 0, count: filler.count)
        #expect(Darwin.read(reader, &drained, drained.count) == filler.count)
      }
      return count
    }
    #expect(result == .sent)
    #expect(attempts == 2)
  }

  @Test func nonblockingPipeClosesAfterPartialWrite() throws {
    var fds: [Int32] = [-1, -1]
    try #require(pipe(&fds) == 0)
    let reader = fds[0]
    let writer = fds[1]
    let session = NativeSSHSession(testWriteFD: writer)
    defer { session.close(); Darwin.close(reader) }
    try #require(fcntl(writer, F_SETFL, O_NONBLOCK) == 0)
    let data = Data(repeating: 88, count: 1024 * 1024)
    let result = session.writeApprovedProposal(data, timeout: 0.1) { write in
      let count = write()
      #expect(count.map { $0 > 0 && $0 < data.count } == true)
      return count
    }
    #expect(result == .partialWriteDisconnected)
    #expect(!session.isAuthenticated)
    #expect(throws: NativeSSHError.self) { try session.write(string: "\n") }
    var buffer = [UInt8](repeating: 0, count: data.count)
    let count = Darwin.read(reader, &buffer, buffer.count)
    #expect(count > 0 && count < data.count)
    #expect(Darwin.read(reader, &buffer, buffer.count) == 0)
  }
  #endif

  enum Invalidation: CaseIterable { case disconnect, disconnectPeer, rotate, revoke, replaceGrant, stop, expire, cancel, reject }

  @Test(.timeLimit(.minutes(1)), arguments: Invalidation.allCases)
  func invalidationPreventsReplay(_ invalidation: Invalidation) async throws {
    let clock = Clock()
    let f = try await fixture(clock: clock)
    #expect(!(await f.propose("pwd")).isError)
    let proposal = try #require(await f.service.snapshot().pendingSSHProposals.first)
    switch invalidation {
    case .disconnect: await f.service.registry.updateState(sessionID: f.session.id, state: .disconnected)
    case .disconnectPeer: await f.service.disconnectPeer(f.peer.peerID)
    case .rotate: await f.service.registry.updateState(sessionID: f.session.id, state: .connected, newEpoch: UUID())
    case .revoke: await f.service.revokeGrant(grantID: f.grant.id)
    case .replaceGrant:
      _ = try await f.service.grantSession(
        peerID: f.peer.peerID, sessionID: f.session.id, expectedEpoch: f.session.epoch,
        capabilities: [.sessionMetadata, .sshPropose], durationSeconds: 900
      )
    case .stop: await f.service.stopAgents()
    case .expire:
      clock.time.withLock { $0 = 59_999_999_999 }
      #expect(await f.service.snapshot().pendingSSHProposals.count == 1)
      clock.time.withLock { $0 += 1 }
    case .reject: await f.service.rejectSSHProposal(proposal)
    case .cancel:
      #expect(!(await f.call("ssh_proposal_cancel", key: "proposalId", value: proposal.id.uuidString)).isError)
    }
    let writes = OSAllocatedUnfairLock(initialState: 0)
    #expect(await f.service.approveSSHProposal(proposal) { _, _ in
      writes.withLock { $0 += 1 }
      return .sent
    } == .cancelled)
    #expect(writes.withLock { $0 } == 0)
    #expect(await f.service.snapshot().pendingSSHProposals.isEmpty)
    await f.service.shutdown()
  }
}
