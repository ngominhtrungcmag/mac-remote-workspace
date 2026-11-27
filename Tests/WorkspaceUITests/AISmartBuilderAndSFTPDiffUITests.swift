import AppCore
import Foundation
import os
import XCTest
@testable import MacRemoteWorkspace

final class AISmartBuilderAndSFTPDiffUITests: XCTestCase {
  @MainActor
  func testSmartBuilderAndSFTPDiffRejectCLIProfilesBeforeCloudAccess() async {
    for kind in [AIProviderKind.claudeAgent, .codexCLI] {
      let profile = AIProviderProfile(name: "CLI", kind: kind)
      let policy = AIEnvironmentPolicy(environment: .production)
      do {
        _ = try await generateReviewedAIPayload("Reviewed file", policy: policy, profile: profile, credentials: [])
        XCTFail("Expected the SFTP payload generator to reject CLI profiles")
      } catch {
        XCTAssertEqual(error as? AIReviewedPayloadError, .unsupportedCLI)
      }

      let builder = AISmartBuilderViewModel { payload, policy in
        try await generateReviewedAIPayload(payload, policy: policy, profile: profile, credentials: [])
      }
      builder.prompt = "Draft a staging host"
      builder.preparePreview()
      await builder.generateDraft()
      XCTAssertEqual(builder.error, AIReviewedPayloadError.unsupportedCLI.errorDescription)
      XCTAssertNil(builder.hostDraft)
    }
  }

  @MainActor
  func testBuilderRequiresPreviewAndOnlyProducesDrafts() async throws {
    var requests: [String] = []
    var response = #"{"name":"Example","address":"example.test","environment":"staging","tags":[],"protocols":["ssh"]}"#
    let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: folder) }
    let repository = try SQLiteHostRepository(databaseURL: folder.appendingPathComponent("metadata.sqlite"))
    let current = try repository.createHost(.init(displayName: "Current", address: "current.test", environment: .development))
    let model = AISmartBuilderViewModel { payload, _ in
      requests.append(payload)
      return response
    }
    model.prompt = "Create a host, password=demo-canary"
    await model.generateDraft()
    XCTAssertTrue(requests.isEmpty)
    model.preparePreview()
    XCTAssertFalse(try XCTUnwrap(model.preview).contains("demo-canary"))
    await model.generateDraft()
    XCTAssertEqual(model.hostDraft?.address, "example.test")

    model.mode = .snippet
    XCTAssertNil(model.preview)
    XCTAssertNil(model.hostDraft)
    model.prompt = "Make a cleanup snippet"
    model.preparePreview()
    response = #"{"title":"Cleanup","command":"rm -rf example"}"#
    await model.generateDraft()
    XCTAssertEqual(model.snippetDraft?.riskAssessment.level, .destructive)
    model.snippetDraft?.command = "ls"
    XCTAssertEqual(model.snippetDraft?.riskAssessment.level, .readOnly)
    model.snippetDraft?.command = "rm example"
    XCTAssertEqual(model.snippetDraft?.riskAssessment.level, .stateChanging)

    model.prompt = "Make another snippet"
    model.preparePreview()
    response = #"{"title":"Bad","command":"API_KEY=demo-canary"}"#
    await model.generateDraft()
    XCTAssertNil(model.snippetDraft)
    XCTAssertNotNil(model.error)
    XCTAssertEqual(try repository.listHosts(), [current])
    XCTAssertTrue(try repository.listCommandSnippets(hostID: current.id, groupID: nil).isEmpty)
  }

  @MainActor
  func testBuilderSavesRDPHostWithoutUsernameOrProfile() throws {
    let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: folder) }
    let repository = try SQLiteHostRepository(databaseURL: folder.appendingPathComponent("metadata.sqlite"))
    let store = WorkspaceStore(repository: repository)
    for (index, username) in ["", "   "].enumerated() {
      let draft = AISmartHostDraft(name: "Windows \(index)", address: "windows-\(index).test", environment: "development",
                                   tags: [], protocols: ["rdp"], rdpUsername: username)
      try AISmartBuilderSheet.persistHost(draft, workspace: nil, group: nil, store: store, repository: repository) {
        XCTFail("Saving a valid host should not roll back")
      }
      let host = try XCTUnwrap(store.hosts.first { $0.address == draft.address })
      XCTAssertNil(try repository.rdpProfileDetails(hostID: host.id))
    }
    XCTAssertEqual(try repository.listHosts().count, 2)
  }

  @MainActor
  func testBuilderRejectsCustomRDPPortWithBlankUsername() throws {
    let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: folder) }
    let repository = try SQLiteHostRepository(databaseURL: folder.appendingPathComponent("metadata.sqlite"))
    let store = WorkspaceStore(repository: repository)
    let draft = AISmartHostDraft(name: "Windows", address: "windows.test", environment: "development",
                                 tags: [], protocols: ["rdp"], rdpPort: 3390, rdpUsername: "")
    XCTAssertThrowsError(try AISmartBuilderSheet.persistHost(
      draft, workspace: nil, group: nil, store: store, repository: repository, onRollbackFailure: {
        XCTFail("Validation should happen before saving")
      })) { error in
      XCTAssertEqual(error.localizedDescription, AppLocalization.string("Enter an RDP username to save the RDP settings."))
    }
    XCTAssertTrue(try repository.listHosts().isEmpty)

    var corrected = draft
    corrected.rdpUsername = "alice"
    try AISmartBuilderSheet.persistHost(corrected, workspace: nil, group: nil, store: store, repository: repository) {
      XCTFail("Saving a valid host should not roll back")
    }
    let host = try XCTUnwrap(store.hosts.first)
    let defaults = try XCTUnwrap(try repository.rdpProfileDefaults(hostID: host.id))
    XCTAssertEqual(defaults.port, 3390)
    XCTAssertEqual(defaults.username, "alice")
    XCTAssertNil(defaults.credentialRefID)
  }

  @MainActor
  func testSFTPPreviewFreshListingRejectsChangedEntryBeforeDownload() async throws {
    let model = try makeSFTPPreviewModel()
    let entry = configEntry()
    let limit = AISFTPConfigDiffService.maxFileBytes
    for fresh in [configEntry(size: Int64(limit + 1)), configEntry(symlink: true)] {
      do {
        _ = try await model.readConfigForAI(entry, list: { parent, _ in
          XCTAssertEqual(parent, "/etc")
          return [fresh]
        }, download: { _, _, _ in
          XCTFail("A changed entry must not be downloaded")
          throw CancellationError()
        })
        XCTFail("Expected the fresh listing to reject the entry")
      } catch {
        if fresh.isSymlink {
          XCTAssertEqual((error as? CocoaError)?.code, .fileReadUnsupportedScheme)
        } else {
          XCTAssertEqual(error as? AISFTPConfigDiffError, .fileTooLarge(maxBytes: limit))
        }
      }
    }
  }

  @MainActor
  func testSFTPPreviewCancelsWhenEitherProgressCountExceedsLimit() async throws {
    let model = try makeSFTPPreviewModel()
    let entry = configEntry()
    let limit = AISFTPConfigDiffService.maxFileBytes
    for (bytes, total) in [(Int64(limit + 1), 0), (0, Int64(limit + 1))] {
      do {
        _ = try await model.readConfigForAI(entry, list: { _, _ in [entry] }, download: { _, progress, cancelled in
          progress(Int64(limit), Int64(limit))
          XCTAssertFalse(cancelled())
          progress(bytes, total)
          XCTAssertTrue(cancelled())
          throw SFTPError.cancelled
        })
        XCTFail("Expected the download to exceed the byte cap")
      } catch {
        XCTAssertEqual(error as? AISFTPConfigDiffError, .fileTooLarge(maxBytes: limit))
      }
    }
  }

  @MainActor
  func testSFTPPreviewDismissalAndDisconnectCancelDownloadAndRemoveDirectory() async throws {
    let model = try makeSFTPPreviewModel()
    let entry = configEntry()
    for cancel in [model.cancelConfigPreview, model.disconnect] {
      let folder = OSAllocatedUnfairLock<URL?>(initialState: nil)
      let release = DispatchSemaphore(value: 0)
      let task = Task {
        try await model.readConfigForAI(entry, list: { _, _ in [entry] }, download: { directory, _, cancelled in
          folder.withLock { $0 = directory }
          _ = release.wait(timeout: .now() + 5)
          XCTAssertTrue(cancelled())
          throw SFTPError.cancelled
        })
      }
      for _ in 0..<100 where folder.withLock({ $0 == nil }) { try await Task.sleep(for: .milliseconds(10)) }
      guard let directory = folder.withLock({ $0 }) else {
        release.signal()
        task.cancel()
        return XCTFail("Download did not start")
      }
      XCTAssertTrue(FileManager.default.fileExists(atPath: directory.path))
      cancel()
      XCTAssertFalse(FileManager.default.fileExists(atPath: directory.path))
      release.signal()
      do {
        _ = try await task.value
        XCTFail("Expected cancellation")
      } catch is CancellationError {}
    }
  }

  @MainActor
  private func makeSFTPPreviewModel() throws -> SFTPBrowserViewModel {
    let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: folder) }
    let url = folder.appendingPathComponent("metadata.sqlite")
    let repository = try SQLiteHostRepository(databaseURL: url)
    let host = try repository.createHost(.init(displayName: "Fixture", address: "fixture.test", environment: .development))
    return SFTPBrowserViewModel(host: host, repositoryOpener: { try SQLiteHostRepository(databaseURL: url) })
  }

  private func configEntry(size: Int64 = 20, symlink: Bool = false) -> SFTPFileEntry {
    .init(name: "config", path: "/etc/config", isDirectory: false, isSymlink: symlink, size: size,
          permissions: symlink ? "lrwxrwxrwx" : "-rw-------")
  }

  func testSFTPRejectsUnsupportedFilesAndCleansPrivateDownload() throws {
    func entry(size: Int64 = 20, symlink: Bool = false) -> SFTPFileEntry {
      .init(name: "config", path: "/config", isDirectory: false, isSymlink: symlink, size: size, permissions: "-rw-------")
    }
    for rejected in [entry(size: 65_537), entry(symlink: true)] {
      XCTAssertThrowsError(try SFTPBrowserViewModel.downloadConfigForAI(rejected) { _ in
        XCTFail("Rejected entries must not download")
        throw CancellationError()
      })
    }
    for bytes in [Data([0, 255]), Data(repeating: 65, count: 65_537)] {
      var temporaryDirectory: URL?
      XCTAssertThrowsError(try SFTPBrowserViewModel.downloadConfigForAI(entry()) { directory in
        temporaryDirectory = directory
        let url = directory.appendingPathComponent("config")
        try bytes.write(to: url)
        return url
      })
      XCTAssertFalse(FileManager.default.fileExists(atPath: try XCTUnwrap(temporaryDirectory).path))
    }
  }

  func testSFTPRejectsDownloadedSymlink() {
    let entry = SFTPFileEntry(name: "config", path: "/config", isDirectory: false, isSymlink: false,
                              size: 9, permissions: "-rw-------")
    XCTAssertThrowsError(try SFTPBrowserViewModel.downloadConfigForAI(entry) { directory in
      let target = directory.appendingPathComponent("target")
      try Data("port=22".utf8).write(to: target)
      let link = directory.appendingPathComponent(entry.name)
      try FileManager.default.createSymbolicLink(at: link, withDestinationURL: target)
      return link
    })
  }

  func testSFTPPreviewRedactsAndDiffsWithoutRemoteWrites() throws {
    var reads = 0
    let entry = SFTPFileEntry(name: "config", path: "/config", isDirectory: false, isSymlink: false,
                              size: 35, permissions: "-rw-------")
    let data = try SFTPBrowserViewModel.downloadConfigForAI(entry) { directory in
      reads += 1
      let file = directory.appendingPathComponent(entry.name)
      try Data("port=22\npassword=demo-canary\n".utf8).write(to: file)
      return file
    }
    let payload = try AISFTPConfigDiffService.buildDiffPayload(fileName: entry.name, data: data, goal: "Change port")
    XCTAssertTrue(payload.hadRedactions)
    XCTAssertFalse(payload.sanitizedPrompt.contains("demo-canary"))
    let proposed = payload.redactedContent.replacingOccurrences(of: "port=22", with: "port=2222")
    let diff = AISFTPConfigDiffService.computeUnifiedDiff(original: payload.redactedContent, proposed: proposed, fileName: entry.name)
    XCTAssertTrue(diff.contains("-port=22\n+port=2222\n"))
    XCTAssertEqual(diff, AISFTPConfigDiffService.computeUnifiedDiff(original: payload.redactedContent, proposed: proposed, fileName: entry.name))
    XCTAssertEqual(reads, 1)
    XCTAssertThrowsError(try AIEnvironmentPolicy(environment: .production).validate(providerKind: .openAI))
    XCTAssertNoThrow(try AIEnvironmentPolicy(environment: .production, allowCloudAIOnProduction: true).validate(providerKind: .openAI))
  }

  func testSavedDirectEmbeddedRDPAutoLaunchesWithBastionInInventory() async throws {
    let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: folder) }
    let url = folder.appendingPathComponent("metadata.sqlite")
    let repository = try SQLiteHostRepository(databaseURL: url)
    let host = try repository.createHost(.init(displayName: "Windows", address: "windows.test", environment: .development,
                                               protocols: ["rdp"]))
    let bastion = try repository.createHost(.init(displayName: "Bastion", address: "bastion.test", environment: .development,
                                                  protocols: ["ssh"]))
    let ref = try repository.createCredentialRef(label: "Fixture", kind: .rdpPassword, keychainItemID: "fixture/unused")
    try repository.upsertRdpProfile(hostID: host.id, port: 3389, username: "fixture", credentialRefID: ref.id)
    let preparation = try await RdpLaunchPreparation.load(hostID: host.id, launcher: RdpLauncher(searchRoots: []),
                                                          openRepository: { try SQLiteHostRepository(databaseURL: url) })
    XCTAssertEqual(preparation.bastionHosts.map(\.id), [bastion.id])
    XCTAssertTrue(preparation.shouldAutoLaunchEmbedded(mode: .embedded, automaticallyConnect: true))
    XCTAssertFalse(preparation.shouldAutoLaunchEmbedded(mode: .embedded, automaticallyConnect: false))
  }

  @MainActor
  func testRDPTunnelStopsOnDisconnect() async throws {
    try await assertTunnelLifecycle(failConnect: false)
  }

  @MainActor
  func testRDPTunnelStopsOnConnectFailure() async throws {
    try await assertTunnelLifecycle(failConnect: true)
  }

  @MainActor
  func testRDPTunnelStopsIfCoordinatorReturnsAfterCancellation() async throws {
    let renderer = RdpMetalRenderer()
    if let error = renderer.availabilityError { throw XCTSkip(error.localizedDescription) }
    let events = TunnelEvents()
    let tunnel = RdpSessionTunnel(
      bastion: .init(hostID: "jump", host: "jump.test", port: 22, username: "fixture"),
      name: "Jump", targetHostID: "rdp", targetHost: "rdp.test", targetPort: 3390, options: .init(),
      knownHostsURL: URL(fileURLWithPath: "/unused"),
      coordinator: MockTunnelCoordinator(handle: MockTunnelHandle(events: events), delayUntilCancelled: true)
    ) { _ in fatalError("Cancelled startup must never construct an RDP session") }
    let model = RdpEmbeddedSessionModel(renderer: renderer, onSessionState: { _ in }, tunnel: tunnel)
    model.start()
    for _ in 0..<100 where events.values.isEmpty { try await Task.sleep(for: .milliseconds(10)) }
    model.stop()
    for _ in 0..<100 where !events.values.contains("stop") { try await Task.sleep(for: .milliseconds(10)) }
    XCTAssertEqual(events.values, ["start", "stop"])
  }

  @MainActor
  private func assertTunnelLifecycle(failConnect: Bool) async throws {
    let renderer = RdpMetalRenderer()
    if let error = renderer.availabilityError { throw XCTSkip(error.localizedDescription) }
    let events = TunnelEvents()
    let handle = MockTunnelHandle(events: events)
    let tunnel = RdpSessionTunnel(
      bastion: .init(hostID: "jump", host: "jump.test", port: 22, username: "fixture"),
      name: "Jump", targetHostID: "rdp", targetHost: "rdp.test", targetPort: 3390, options: .init(),
      knownHostsURL: URL(fileURLWithPath: "/unused"),
      coordinator: MockTunnelCoordinator(handle: handle)
    ) { endpoint in
      events.append("make")
      return NativeRdpSession(configuration: .init(
        host: "rdp.test", port: 3390, username: "fixture", credentialRefID: nil,
        transportHost: endpoint?.host, transportPort: endpoint?.port),
        certificateVerifier: NativeRdpCertificateTrustService(repository: InMemoryRdpHostTrustRepository()),
        credentialResolver: RdpCredentialResolver(credentialLookup: { _ in nil }))
    }
    let model = RdpEmbeddedSessionModel(renderer: renderer, onSessionState: { _ in }, tunnel: tunnel) { session in
      XCTAssertEqual(session.configuration.host, "rdp.test")
      XCTAssertEqual(session.configuration.port, 3390)
      XCTAssertEqual(session.configuration.transportHost, "127.0.0.1")
      XCTAssertEqual(session.configuration.transportPort, 49152)
      events.append("connect")
      if failConnect { throw RdpSessionError.invalidEndpoint("fixture failure") }
      session.onStateChange?(.connected)
    }
    defer { model.stop() }
    model.start()
    if !failConnect {
      for _ in 0..<100 where model.state != .connected { try await Task.sleep(for: .milliseconds(10)) }
      XCTAssertEqual(model.state, .connected)
      await model.session?.disconnect()
    }
    for _ in 0..<100 where !events.values.contains("stop") { try await Task.sleep(for: .milliseconds(10)) }
    XCTAssertEqual(events.values, ["start", "make", "connect", "stop"])
  }
}

private final class TunnelEvents: @unchecked Sendable {
  private let lock = NSLock()
  private var events: [String] = []
  var values: [String] { lock.withLock { events } }
  func append(_ event: String) { lock.withLock { events.append(event) } }
}

private struct MockTunnelHandle: RdpSSHTunnelHandle {
  let events: TunnelEvents
  let localHost = "127.0.0.1"
  let localPort = 49152
  func stop() { events.append("stop") }
}

private struct MockTunnelCoordinator: RdpSSHTunnelCoordinating {
  let handle: MockTunnelHandle
  var delayUntilCancelled = false

  func startTunnel(bastion: RdpSSHTunnelBastion, targetHost: String, targetPort: Int,
                   targetHostID: String?, knownHostsURL: URL) async throws -> any RdpSSHTunnelHandle {
    XCTAssertEqual(bastion.host, "jump.test")
    XCTAssertEqual(targetHost, "rdp.test")
    XCTAssertEqual(targetPort, 3390)
    handle.events.append("start")
    if delayUntilCancelled { try? await Task.sleep(for: .seconds(10)) }
    return handle
  }
}
