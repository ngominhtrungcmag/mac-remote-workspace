import AppKit
import SwiftUI
import AppCore
import XCTest
@testable import MacRemoteWorkspace

final class AIAssistantViewModelTests: XCTestCase {
  private actor OCRProvider: RdpFrameOCRProviding {
    var continuation: CheckedContinuation<RdpFrameOCRResult, Error>?
    var started = false
    var cancelled = false
    func recognizeText(in framebuffer: RdpFramebuffer) async throws -> RdpFrameOCRResult {
      started = true
      let result = try await withCheckedThrowingContinuation { continuation = $0 }
      cancelled = Task.isCancelled
      return result
    }
    func finish(_ result: Result<RdpFrameOCRResult, Error>) { continuation?.resume(with: result); continuation = nil; started = false }
  }

  @MainActor
  private func rdpFixture(_ provider: OCRProvider) async throws -> (NativeRdpSession, RdpEmbeddedSessionModel) {
    let session = NativeRdpSession(configuration: .init(host: "", username: "fixture", credentialRefID: nil),
      certificateVerifier: NativeRdpCertificateTrustService(repository: InMemoryRdpHostTrustRepository()),
      credentialResolver: RdpCredentialResolver(credentialLookup: { _ in nil }))
    let renderer = RdpMetalRenderer()
    if let error = renderer.availabilityError { throw XCTSkip(error.localizedDescription) }
    let model = RdpEmbeddedSessionModel(session: session, renderer: renderer, ocrProvider: provider, onSessionState: { _ in })
    model.start()
    while true {
      if case .failed = model.state { break }
      await Task.yield()
    }
    try await Task.sleep(for: .milliseconds(50))
    return (session, model)
  }

  private var frame: RdpFramebuffer {
    RdpFramebuffer(width: 1, height: 1, bytesPerRow: 4, pixelFormat: .bgra8Unorm, data: Data(repeating: 0, count: 4))
  }

  func testCoalescedFrameSnapshotKeepsNewestAndRejectsStaleGenerations() throws {
    let snapshot = CoalescedFrameSnapshot()
    let firstGeneration = snapshot.start()
    snapshot.store(frame, generation: firstGeneration)
    let newest = RdpFramebuffer(width: 1, height: 1, bytesPerRow: 4, pixelFormat: .bgra8Unorm, data: Data(repeating: 7, count: 4))
    for _ in 0..<100 { snapshot.store(newest, generation: firstGeneration) }
    XCTAssertEqual(snapshot.read()?.frame.data, newest.data)
    snapshot.stop()
    snapshot.store(frame, generation: firstGeneration)
    XCTAssertNil(snapshot.read())
    let nextGeneration = snapshot.start()
    snapshot.store(newest, generation: nextGeneration)
    snapshot.store(frame, generation: firstGeneration)
    XCTAssertEqual(snapshot.read()?.frame.data, newest.data)
    XCTAssertFalse(snapshot.isCurrent(firstGeneration))
    XCTAssertTrue(snapshot.isCurrent(nextGeneration))
    snapshot.stop(permanently: true)
    let lateGeneration = snapshot.start()
    snapshot.store(frame, generation: lateGeneration)
    XCTAssertNil(snapshot.read())
  }

  @MainActor
  func testRdpOCRAttachmentAndEmptyResult() async throws {
    let provider = OCRProvider()
    let (session, model) = try await rdpFixture(provider)
    defer { model.stop() }
    session.onStateChange?(.connected)
    await Task.yield()
    session.onFrameReady?(frame)
    try await Task.sleep(for: .milliseconds(50))
    let assistant = AIAssistantViewModel()
    for text in ["password=canary-secret", ""] {
      let task = Task { try await model.captureScreenTextForAI() }
      for _ in 0..<1000 { if await provider.started { break }; await Task.yield() }
      guard await provider.started else { task.cancel(); XCTFail("OCR did not start"); return }
      await provider.finish(.success(.init(redactedText: text, lineCount: 1, wasTruncated: false, hadRedactions: false)))
      let result = try await task.value
      assistant.attachRDPScreenOCRText(result.redactedText, hadRedactions: result.hadRedactions, wasTruncated: result.wasTruncated)
      XCTAssertTrue(assistant.prompt.isEmpty)
      XCTAssertEqual(assistant.attachedScreen?.hadRedactions, !text.isEmpty)
      XCTAssertFalse(assistant.prompt.contains("canary-secret"))
    }
  }

  @MainActor
  func testRdpOCRNoFrameAndFailure() async throws {
    let provider = OCRProvider()
    let (session, model) = try await rdpFixture(provider)
    defer { model.stop() }
    do { _ = try await model.captureScreenTextForAI(); XCTFail("Expected no frame") }
    catch { XCTAssertEqual(error as? RdpFrameOCRError, .noFrameAvailable) }
    session.onStateChange?(.connected)
    await Task.yield()
    session.onFrameReady?(frame)
    try await Task.sleep(for: .milliseconds(50))
    let task = Task { try await model.captureScreenTextForAI() }
    for _ in 0..<1000 { if await provider.started { break }; await Task.yield() }
      guard await provider.started else { task.cancel(); XCTFail("OCR did not start"); return }
    await provider.finish(.failure(RdpFrameOCRError.invalidFramebuffer))
    do { _ = try await task.value; XCTFail("Expected OCR error") }
    catch { XCTAssertEqual(error as? RdpFrameOCRError, .invalidFramebuffer) }
  }

  @MainActor
  func testRdpOCRCancellationAndLateFrame() async throws {
    for disconnect in [true, false] {
      let provider = OCRProvider()
      let (session, model) = try await rdpFixture(provider)
      session.onStateChange?(.connected)
      await Task.yield()
      let callback = try XCTUnwrap(session.onFrameReady)
      callback(frame)
      try await Task.sleep(for: .milliseconds(50))
      let assistant = AIAssistantViewModel()
      let task = Task {
        if let result = try? await model.captureScreenTextForAI() {
          assistant.attachRDPScreenOCRText(result.redactedText, hadRedactions: result.hadRedactions, wasTruncated: result.wasTruncated)
        }
      }
      for _ in 0..<1000 { if await provider.started { break }; await Task.yield() }
      guard await provider.started else { task.cancel(); XCTFail("OCR did not start"); return }
      if disconnect {
        session.onStateChange?(.disconnected(reason: .networkDrop))
        await Task.yield()
        callback(frame)
        await Task.yield()
      } else { model.cancelOCR() }
      await provider.finish(.success(.init(redactedText: "stale text", lineCount: 1, wasTruncated: false, hadRedactions: false)))
      await task.value
      let cancelled = await provider.cancelled
      XCTAssertTrue(cancelled)
      XCTAssertTrue(assistant.prompt.isEmpty)
      XCTAssertNil(assistant.attachedScreen)
      if disconnect {
        do { _ = try await model.captureScreenTextForAI(); XCTFail("Frame must be cleared") }
        catch { XCTAssertEqual(error as? RdpFrameOCRError, .noFrameAvailable) }
      } else {
        let second = Task { try await model.captureScreenTextForAI() }
        for _ in 0..<1000 { if await provider.started { break }; await Task.yield() }
        guard await provider.started else { second.cancel(); XCTFail("Static frame was lost"); return }
        await provider.finish(.success(.init(redactedText: "static frame", lineCount: 1, wasTruncated: false, hadRedactions: false)))
        let result = try await second.value
        XCTAssertEqual(result.redactedText, "static frame")
      }
      model.stop()
    }
  }
  @MainActor
  func testRDPFailureAndStopResetBoundAssistantAndRejectLateFrames() async throws {
    for stop in [false, true] {
      let (session, model) = try await rdpFixture(OCRProvider())
      defer { model.stop() }
      session.onStateChange?(.connected)
      await Task.yield()
      let deliver = try XCTUnwrap(session.onFrameReady)
      deliver(frame)
      let assistant = AIAssistantViewModel()
      assistant.bindRDPSession(model)
      assistant.attachRDPScreen(Self.screenBundle())
      let priorSession = assistant.sessionID
      if stop { model.stop() }
      else { model.fail(.protocolViolation("fixture")) }
      deliver(frame)
      XCTAssertNotEqual(assistant.sessionID, priorSession)
      XCTAssertNil(assistant.attachedScreen)
      XCTAssertNil(model.currentResolutionDescription)
      do { _ = try await model.captureScreenForAI(); XCTFail("Frame must be cleared") }
      catch { XCTAssertEqual(error as? RdpFrameOCRError, .noFrameAvailable) }
    }
  }

  @MainActor
  func testRiskAcknowledgementAndContext() throws {
    let model = AIAssistantViewModel()
    model.sessionID = "one"
    model.draft = "pwd"
    XCTAssertEqual(model.riskAssessment.level, .readOnly)
    model.draft = "mkdir test"
    XCTAssertEqual(model.riskAssessment.level, .stateChanging)
    model.confirmInsertion(sessionID: "one")
    XCTAssertThrowsError(try model.insert(targetSessionID: "one", currentSessionID: "one", isAtShellPrompt: true, confirmed: true) { _ in })
    model.confirmInsertion(sessionID: "one")
    model.riskAcknowledged = true
    try model.insert(targetSessionID: "one", currentSessionID: "one", isAtShellPrompt: true, confirmed: true) { _ in }
    model.draft = "rm -rf test"
    XCTAssertEqual(model.riskAssessment.level, .destructive)
    model.riskAcknowledged = true
    model.draft = "rm -rf other"
    XCTAssertFalse(model.riskAcknowledged)
    model.riskAcknowledged = true
    model.sessionID = "two"
    XCTAssertFalse(model.riskAcknowledged)
    model.riskAcknowledged = true
    model.host = nil
    XCTAssertFalse(model.riskAcknowledged)
    model.attachTerminalContext("password=secret")
    model.preparePreview()
    XCTAssertTrue(model.redactionPreview.contains("<untrusted_remote_output source=\"terminal\">"))
    XCTAssertFalse(model.redactionPreview.contains("password=secret"))
  }

  @MainActor
  func testDiagnosticContextUsesProbedEndpoint() {
    let stage = SSHConnectionDiagnosticStage(status: .skipped, durationMilliseconds: nil)
    let report = SSHConnectionDiagnosticReport(dnsResolution: stage, tcpConnection: stage, sshHandshake: stage,
      probedHost: "jump.example.com", probedPort: 2222)
    let model = AIAssistantViewModel()
    model.attachDiagnosticContext(report.aiSummaryText(fallbackHost: "target.example.com", fallbackPort: 22))
    model.preparePreview()
    XCTAssertTrue(model.redactionPreview.contains("jump.example.com:2222"))
    XCTAssertTrue(model.redactionPreview.contains("<untrusted_remote_output source=\"diagnostics\">"))
  }

  private struct Provider: AIProviderService {
    func generateDraft(prompt: String) async throws -> String {
      XCTAssertFalse(prompt.contains("canary-secret"))
      return "rm -rf old-build"
    }
  }

  @MainActor
  func testPreviewAndGenerationRequireReview() async {
    let model = AIAssistantViewModel(provider: Provider())
    model.prompt = "Explain password=canary-secret"
    await model.generateDraft()
    XCTAssertTrue(model.draft.isEmpty)
    model.preparePreview()
    XCTAssertTrue(model.redactionPreview.contains("[REDACTED]"))
    XCTAssertFalse(model.redactionPreview.contains("canary-secret"))
    await model.generateDraft()
    XCTAssertEqual(model.draft, "rm -rf old-build")
    XCTAssertTrue(model.isDestructive)
    model.prompt = "changed"
    XCTAssertTrue(model.redactionPreview.isEmpty)
  }

  private struct UnavailableProvider: AIProviderService {
    func generateDraft(prompt: String) async throws -> String { throw AIProviderError.unavailable }
  }

  @MainActor
  func testProviderFailureIsVisibleAndKeepsEditableDraft() async {
    let model = AIAssistantViewModel(provider: UnavailableProvider())
    model.draft = "pwd"
    model.prompt = "Explain this error"
    model.preparePreview()
    await model.generateDraft()
    XCTAssertNotNil(model.errorMessage)
    XCTAssertFalse(model.isGenerating)
    XCTAssertEqual(model.draft, "pwd")
    model.draft = "ls"
    XCTAssertFalse(model.isDestructive)
  }

  @MainActor
  func testInsertionIsExplicitAndNeverSubmits() throws {
    let model = AIAssistantViewModel(provider: Provider())
    model.draft = "pwd"
    var sent: [String] = []
    XCTAssertThrowsError(try model.insert(targetSessionID: "a", currentSessionID: "a", isAtShellPrompt: true, confirmed: false) { sent.append($0) })
    XCTAssertThrowsError(try model.insert(targetSessionID: "a", currentSessionID: "a", isAtShellPrompt: false, confirmed: true) { sent.append($0) })
    XCTAssertThrowsError(try model.insert(targetSessionID: "a", currentSessionID: "b", isAtShellPrompt: true, confirmed: true) { sent.append($0) })
    XCTAssertTrue(sent.isEmpty)
    model.confirmInsertion(sessionID: "a")
    try model.insert(targetSessionID: "a", currentSessionID: "a", isAtShellPrompt: true, confirmed: true) { sent.append($0) }
    XCTAssertEqual(sent, ["pwd"])
    for command in ["pwd\n", "pwd\r", "\u{1B}[31mpwd", ""] {
      model.draft = command
      model.confirmInsertion(sessionID: "a")
      XCTAssertThrowsError(try model.insert(targetSessionID: "a", currentSessionID: "a", isAtShellPrompt: true, confirmed: true) { sent.append($0) })
    }
    XCTAssertEqual(sent, ["pwd"])
  }
  @MainActor
  func testConfirmationExpiresWithPromptDraftSessionAndInsertion() throws {
    let model = AIAssistantViewModel(provider: Provider())
    model.draft = "pwd"
    func insert(_ session: String = "a") throws {
      try model.insert(targetSessionID: session, currentSessionID: session,
        isAtShellPrompt: true, confirmed: true) { _ in }
    }
    model.confirmInsertion(sessionID: "a")
    model.prompt = "changed"
    XCTAssertThrowsError(try insert())
    model.confirmInsertion(sessionID: "a")
    model.draft = "ls"
    XCTAssertThrowsError(try insert())
    model.confirmInsertion(sessionID: "a")
    XCTAssertThrowsError(try insert("b"))
    XCTAssertThrowsError(try insert())
    model.confirmInsertion(sessionID: "a")
    try insert()
    XCTAssertThrowsError(try insert())
  }

  @MainActor
  func testCloudProfilesAndProductionPolicy() async throws {
    let reference = KeychainCredentialReference(service: "test", account: "test")
    let credential = CredentialRefRecord(id: "key-ref", label: "API key", kind: .password, keychainItemID: reference.encoded)
    let model = AIAssistantViewModel(provider: Provider(), credentials: [credential])
    for kind in [AIProviderKind.openAI, .anthropic, .googleGemini, .openRouter] {
      try model.apply(AIProviderProfile(name: kind.rawValue, kind: kind, modelName: "test-model", credentialRefID: credential.id))
      XCTAssertEqual(model.profile?.kind, kind)
      model.prompt = "Explain this error"
      model.preparePreview()
      await model.generateDraft()
      XCTAssertNotNil(model.errorMessage)
      XCTAssertTrue(model.draft.isEmpty)
    }
    XCTAssertThrowsError(try model.environmentPolicy.validate(providerKind: .openAI))
    model.allowCloudOnProduction = true
    XCTAssertNoThrow(try model.environmentPolicy.validate(providerKind: .openAI))
    model.prompt = "new payload"
    XCTAssertFalse(model.allowCloudOnProduction)
    model.confirmInsertion(sessionID: "a")
    model.host = HostRecord(id: "h", workspaceID: "w", displayName: "Host", address: "localhost", environment: .staging, version: 1)
    XCTAssertNil(model.confirmedSessionID)
    XCTAssertTrue(model.redactionPreview.isEmpty)
    XCTAssertNoThrow(try model.environmentPolicy.validate(providerKind: .openAI))
    model.host = HostRecord(id: "h", workspaceID: "w", displayName: "Host", address: "localhost", environment: .staging, version: 1, tags: ["PRODUCTION"])
    XCTAssertThrowsError(try model.environmentPolicy.validate(providerKind: .openAI))
    XCTAssertThrowsError(try model.apply(AIProviderProfile(name: "Missing key", kind: .openAI, modelName: "test", credentialRefID: "missing")))
  }

  private struct StreamingProvider: AIProviderService {
    let stream: AsyncThrowingStream<String, Error>
    func generateDraft(prompt: String) async throws -> String { "unused" }
    func streamDraft(prompt: String) -> AsyncThrowingStream<String, Error> { stream }
  }

  @MainActor
  func testStreamingHistoryAndClear() async {
    let (stream, continuation) = AsyncThrowingStream<String, Error>.makeStream()
    let model = AIAssistantViewModel(provider: StreamingProvider(stream: stream))
    model.prompt = "Explain password=canary-secret"
    model.preparePreview()
    let task = Task { await model.generateDraft() }
    continuation.yield("echo")
    for _ in 0..<1000 { if model.draft == "echo" { break }; await Task.yield() }
    XCTAssertEqual(model.draft, "echo")
    XCTAssertTrue(model.isGenerating)
    continuation.yield(" hello")
    continuation.finish()
    await task.value
    XCTAssertEqual(model.draft, "echo hello")
    XCTAssertEqual(model.turns.count, 1)
    XCTAssertFalse(model.turns[0].prompt.contains("canary-secret"))
    model.prompt = "next question"
    model.preparePreview()
    XCTAssertTrue(model.redactionPreview.contains("echo hello"))
    XCTAssertTrue(model.redactionPreview.contains("next question"))
    model.confirmInsertion(sessionID: "a")
    model.clearConversation()
    XCTAssertTrue(model.turns.isEmpty)
    XCTAssertTrue(model.draft.isEmpty)
    XCTAssertTrue(model.redactionPreview.isEmpty)
    XCTAssertTrue(model.prompt.isEmpty)
    XCTAssertNil(model.confirmedSessionID)
  }

  @MainActor
  func testCancelKeepsPartialDraftWithoutError() async {
    let (stream, continuation) = AsyncThrowingStream<String, Error>.makeStream()
    let model = AIAssistantViewModel(provider: StreamingProvider(stream: stream))
    model.prompt = "draft"
    model.preparePreview()
    let task = Task { await model.generateDraft() }
    continuation.yield("partial")
    for _ in 0..<1000 { if model.draft == "partial" { break }; await Task.yield() }
    model.cancelGeneration()
    await task.value
    XCTAssertFalse(model.isGenerating)
    XCTAssertNil(model.errorMessage)
    XCTAssertEqual(model.draft, "partial")
    XCTAssertTrue(model.turns.isEmpty)
    continuation.finish()
  }

  @MainActor
  func testTerminalContextRedactsBeforeLineAndByteTruncation() {
    for body in [Array(repeating: "PRIVATE_BODY_CANARY", count: 40).joined(separator: "\n"), String(repeating: "PRIVATE_BODY_CANARY", count: 400)] {
      let raw = "before\n-----BEGIN PRIVATE KEY-----\n" + body + "\n-----END PRIVATE KEY-----\nafter"
      let tail = AIAssistantViewModel.sanitizeTerminalTail(raw)
      XCTAssertFalse(tail.contains("PRIVATE_BODY_CANARY"))
      XCTAssertFalse(tail.contains("PRIVATE KEY"))
      XCTAssertTrue(tail.contains("after"))
    }
    let orphan = AIAssistantViewModel.sanitizeTerminalTail("PRIVATE_BODY_CANARY\n-----END PRIVATE KEY-----\nsafe")
    XCTAssertFalse(orphan.contains("PRIVATE_BODY_CANARY"))
    XCTAssertTrue(orphan.contains("safe"))
    XCTAssertEqual(AIAssistantViewModel.sanitizeTerminalTail("\u{1B}[31mred\u{1B}[0m\u{1B}]0;title\u{07}\nnext\u{00}"), "red\nnext")
    XCTAssertEqual(AIAssistantViewModel.sanitizeTerminalTail("one\ntwo\n", maxLines: 1), "two")
    let unicodeTail = AIAssistantViewModel.sanitizeTerminalTail("🦊🦊🦊", maxBytes: 5)
    XCTAssertEqual(unicodeTail, "🦊")
  }

  @MainActor
  func testAttachmentAndQuickActionRequireNewPreview() {
    let model = AIAssistantViewModel()
    model.prompt = "original"
    model.preparePreview()
    model.confirmInsertion(sessionID: "a")
    model.attachTerminalContext("password=canary-secret")
    XCTAssertTrue(model.redactionPreview.isEmpty)
    XCTAssertNil(model.confirmedSessionID)
    XCTAssertFalse(model.prompt.contains("canary-secret"))
    model.applyQuickAction(.explainError, terminalOutput: "an error")
    XCTAssertTrue(model.prompt.contains("an error"))
    XCTAssertFalse(model.prompt.contains("original"))
    XCTAssertTrue(model.redactionPreview.isEmpty)
  }

  @MainActor
  func testConnectionStatesAndSafeFailure() async {
    let model = AIAssistantViewModel()
    XCTAssertEqual(model.connectionTestState, .idle)
    let task = Task {
      await model.testConnection(tester: {
        try await Task.sleep(for: .milliseconds(20))
        return AIProviderConnectionCheckResult(latencyMs: 12, modelCount: 3)
      })
    }
    for _ in 0..<1000 { if model.connectionTestState == .testing { break }; await Task.yield() }
    XCTAssertEqual(model.connectionTestState, .testing)
    await task.value
    XCTAssertEqual(model.connectionTestState, .succeeded(latencyMs: 12, modelCount: 3))
    await model.testConnection(tester: { throw NSError(domain: "canary-secret", code: 1) })
    guard case let .failed(message) = model.connectionTestState else { return XCTFail("Expected failure") }
    XCTAssertFalse(message.contains("canary-secret"))
  }

  @MainActor
  func testOpeningPanelMovesFocusFromExternalResponderToComposer() async throws {
    final class ExternalResponder: NSView {
      override var acceptsFirstResponder: Bool { true }
    }
    let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 800, height: 700),
                          styleMask: [.titled], backing: .buffered, defer: false)
    let container = NSView(frame: window.contentRect(forFrameRect: window.frame))
    let external = ExternalResponder(frame: NSRect(x: 0, y: 0, width: 400, height: 700))
    container.addSubview(external)
    window.contentView = container
    window.makeKeyAndOrderFront(nil)
    defer { window.orderOut(nil) }
    XCTAssertTrue(window.makeFirstResponder(external))
    XCTAssertTrue(window.firstResponder === external)

    let panel = NSHostingView(rootView: AIAssistantPanelView(mode: .rdp, targetName: "Test RDP", sessionID: nil))
    panel.frame = NSRect(x: 400, y: 0, width: 380, height: 700)
    container.addSubview(panel)
    for _ in 0..<100 {
      if window.firstResponder is NSTextView { break }
      try await Task.sleep(for: .milliseconds(10))
    }
    XCTAssertFalse(window.firstResponder === external)
    let composer = try XCTUnwrap(window.firstResponder as? NSTextView)
    XCTAssertTrue(composer.isDescendant(of: panel))
  }

  @MainActor
  func testPanelAndSettingsScreenshots() throws {
    let views: [(String, AnyView, NSSize)] = [
      ("panel", AnyView(AIAssistantPanelView(targetName: "Test SSH", sessionID: nil,
        terminalContextProvider: { "example error" }, send: { _ in })), NSSize(width: 360, height: 900)),
      ("rdp-panel", AnyView(AIAssistantPanelView(mode: .rdp, targetName: "Test RDP", sessionID: nil)), NSSize(width: 380, height: 900)),
      ("settings", AnyView(AIProviderSettingsView()), NSSize(width: 720, height: 700)),
    ]
    for (name, rootView, size) in views {
      let view = NSHostingView(rootView: rootView.environment(\.locale, Locale(identifier: "en")).preferredColorScheme(.light).background(Color(nsColor: .windowBackgroundColor)))
      view.frame = NSRect(origin: .zero, size: size)
      let window = NSWindow(contentRect: view.frame, styleMask: [.borderless], backing: .buffered, defer: false)
      window.contentView = view
      window.orderFrontRegardless()
      defer { window.orderOut(nil) }
      RunLoop.main.run(until: Date().addingTimeInterval(0.2))
      view.layoutSubtreeIfNeeded()
      view.displayIfNeeded()
      let bitmap = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
      view.cacheDisplay(in: view.bounds, to: bitmap)
      try XCTUnwrap(bitmap.representation(using: .png, properties: [:]))
        .write(to: URL(fileURLWithPath: "/tmp/mrw-ai-\(name).png"))
    }
  }

  private final class ChatProvider: AIProviderService, @unchecked Sendable {
    private let lock = NSLock()
    private var requests: [AIChatRequest] = []
    private let events: @Sendable (Int) -> AsyncThrowingStream<AIChatStreamEvent, Error>

    init(events: @escaping @Sendable (Int) -> AsyncThrowingStream<AIChatStreamEvent, Error>) {
      self.events = events
    }

    var capturedRequests: [AIChatRequest] { lock.withLock { requests } }

    func generateDraft(prompt: String) async throws -> String { throw AIProviderError.invalidInput }

    func streamChat(request: AIChatRequest) -> AsyncThrowingStream<AIChatStreamEvent, Error> {
      let index = lock.withLock {
        let index = requests.count
        requests.append(request)
        return index
      }
      return events(index)
    }
  }

  private static func toolCall(_ index: Int) -> AIChatStreamEvent {
    .toolCall(.init(id: "query-\(index)", name: "query_rdp_table",
      argumentsJSON: #"{"column":"Khoa","equals":"Khoa Ngoại","limit":1}"#))
  }

  private static func screenBundle(region: CGRect? = nil) -> RdpScreenCaptureBundle {
    let table = RdpScreenTable(id: 0, headers: ["Khoa", "Patient"],
      rows: [["Khoa Ngoại", "A"], ["Khoa Nội", "B"], ["Khoa Ngoại", "C"]])
    return .init(document: .init(tables: [table], paragraphs: [], plainText: "EMR fixture",
      regionOfInterest: region, wasTruncated: true, hadRedactions: true, hadPIIMasking: true, lineCount: 4),
      image: nil, capturedAt: Date(), regionOfInterest: region, resolutionDescription: "1280×720")
  }

  @MainActor
  private func chatModel(provider: ChatProvider, cloud: Bool = false) throws -> (AIAssistantViewModel, AIProviderProfile) {
    let reference = KeychainCredentialReference(service: "test", account: "chat-test")
    let credential = CredentialRefRecord(id: "fixture", label: "Test ref", kind: .password, keychainItemID: reference.encoded)
    let profile = AIProviderProfile(name: "OpenAI", kind: .openAI, modelName: "gpt-4o", credentialRefID: credential.id)
    let model = AIAssistantViewModel(provider: provider, credentials: [credential], chatProviderOverride: provider,
      savedProfiles: [profile])
    model.sessionMode = .rdp
    model.sessionID = "rdp-test-session"
    if cloud { try model.apply(profile) }
    return (model, profile)
  }

  @MainActor
  func testRDPBlockChatExecutesReadOnlyQueryAndFiltersStreamingTags() async throws {
    let provider = ChatProvider { index in
      AsyncThrowingStream { stream in
        if index == 0 { stream.yield(Self.toolCall(index)) }
        else {
          for chunk in ["<untrusted_rem", "ote_output source=\"test\">Two", " matches.</untrusted_", "remote_output>"] {
            stream.yield(.textDelta(chunk))
          }
        }
        stream.finish()
      }
    }
    let (model, _) = try chatModel(provider: provider)
    model.prompt = "How many?"
    model.attachRDPScreen(Self.screenBundle())
    await model.sendRDPMessage()
    XCTAssertTrue(model.showHostAccessPrompt)
    await model.confirmHostAccess()
    let turn = try XCTUnwrap(model.turns.last)
    XCTAssertEqual(turn.prompt, "How many?")
    XCTAssertEqual(model.prompt, turn.prompt)
    XCTAssertEqual(model.draft, "Two matches.")
    XCTAssertEqual(turn.response, model.draft)
    XCTAssertEqual(turn.assistantBlocks.count, 3)
    guard case .attachment = turn.userBlocks.last,
          case .toolUse = turn.assistantBlocks[0],
          case .toolResult(let result) = turn.assistantBlocks[1],
          case .text("Two matches.") = turn.assistantBlocks[2] else { return XCTFail("Expected typed blocks") }
    XCTAssertFalse(result.isError)
    XCTAssertTrue(result.content.contains("2 of 3 rows matched"))
    XCTAssertEqual(provider.capturedRequests.count, 2)
    await model.sendRDPMessage()
    XCTAssertTrue(model.showHostAccessPrompt)
    XCTAssertEqual(provider.capturedRequests.count, 2)
  }

  @MainActor
  func testRDPToolRoundCap() async throws {
    let provider = ChatProvider { index in
      AsyncThrowingStream { stream in
        stream.yield(Self.toolCall(index))
        stream.finish()
      }
    }
    let (model, _) = try chatModel(provider: provider)
    model.setHostAccessPolicy(.alwaysAllow)
    model.prompt = "Count matches."
    model.attachRDPScreen(Self.screenBundle())
    await model.sendRDPMessage()
    let results = try XCTUnwrap(model.turns.last).assistantBlocks.filter {
      if case .toolResult = $0 { return true }
      return false
    }
    XCTAssertEqual(results.count, AIChatToolDispatcher.maxToolRounds)
    XCTAssertEqual(provider.capturedRequests.count, AIChatToolDispatcher.maxToolRounds + 1)
    XCTAssertNotNil(model.errorMessage)
  }

  @MainActor
  func testRDPCloudContinuationWaitsForNewApprovalAndResetClearsIt() async throws {
    let provider = ChatProvider { index in
      AsyncThrowingStream { stream in
        stream.yield(Self.toolCall(index))
        stream.finish()
      }
    }
    let (model, profile) = try chatModel(provider: provider, cloud: true)
    model.prompt = "Count visible rows."
    model.attachRDPScreen(Self.screenBundle())
    await model.sendRDPMessage()
    await model.confirmHostAccess()
    let initial = try XCTUnwrap(model.pendingCloudSend)
    XCTAssertFalse(initial.isToolContinuation)
    XCTAssertTrue(provider.capturedRequests.isEmpty)
    await model.confirmAndSendCloudRequest()
    XCTAssertTrue(provider.capturedRequests.isEmpty)
    model.allowCloudOnProduction = true
    await model.confirmAndSendCloudRequest()
    let continuation = try XCTUnwrap(model.pendingCloudSend)
    XCTAssertTrue(continuation.isToolContinuation)
    XCTAssertEqual(provider.capturedRequests, [initial.request])
    XCTAssertTrue(continuation.previewText.contains("2 of 3 rows matched"))
    XCTAssertNotEqual(initial.approval.serializedPayloadSHA256, continuation.approval.serializedPayloadSHA256)
    XCTAssertEqual(continuation.approval.serializedPayloadSHA256,
      try AICloudApprovalHasher.canonicalDigest(request: continuation.request, providerKind: profile.kind, modelName: "gpt-4o"))
    XCTAssertFalse(model.allowCloudOnProduction)
    XCTAssertTrue(model.liveAssistantBlocks.contains { if case .toolResult = $0 { true } else { false } })
    model.allowCloudOnProduction = true
    await model.confirmAndSendCloudRequest()
    XCTAssertEqual(provider.capturedRequests, [initial.request, continuation.request])
    model.handleRDPSessionReset()
    await model.confirmAndSendCloudRequest()
    XCTAssertEqual(provider.capturedRequests.count, 2)
    XCTAssertNil(model.pendingCloudSend)
    XCTAssertNil(model.attachedScreen)
    XCTAssertTrue(model.liveAssistantBlocks.isEmpty)
    XCTAssertTrue(model.redactionPreview.isEmpty)
  }

  @MainActor
  func testRDPOnDeviceRefusalFallbackPreviewsCloudPayload() async throws {
    let provider = ChatProvider { _ in
      AsyncThrowingStream { $0.finish(throwing: AIProviderError.contextWindowExceeded) }
    }
    let (model, profile) = try chatModel(provider: provider)
    model.setHostAccessPolicy(.alwaysAllow)
    model.prompt = "Read the screen"
    model.attachRDPScreen(Self.screenBundle())
    await model.sendRDPMessage()
    XCTAssertEqual(model.onDeviceRefusal?.fallbackProfile, profile)
    await model.fallbackFromOnDeviceToConfiguredProvider()
    XCTAssertTrue(model.pendingCloudSend?.isFromOnDeviceFallback == true)
    XCTAssertTrue(model.pendingCloudSend?.previewText.contains("EMR fixture") == true)
    XCTAssertEqual(provider.capturedRequests.count, 1)
  }

  @MainActor
  func testRDPLargeVietnameseScreenReachesOnDeviceFitting() async throws {
    let provider = ChatProvider { _ in
      AsyncThrowingStream { $0.finish(throwing: AIProviderError.contextWindowExceeded) }
    }
    let (model, profile) = try chatModel(provider: provider)
    model.setHostAccessPolicy(.alwaysAllow)
    model.prompt = "Đọc màn hình"
    let text = String(repeating: "Khoa Ngoại đang điều trị nhiều bệnh nhân. ", count: 340)
    XCTAssertGreaterThan(AIChatPreflight.estimatedTokens(text), 4096)
    model.attachRDPScreen(.init(document: .init(tables: [], paragraphs: [text], plainText: text,
      regionOfInterest: nil, wasTruncated: false, hadRedactions: false, hadPIIMasking: false, lineCount: 1),
      image: nil, capturedAt: Date(), regionOfInterest: nil, resolutionDescription: ""))
    await model.sendRDPMessage()
    XCTAssertEqual(provider.capturedRequests.first?.rdpScreenDocument?.plainText, text)
    XCTAssertEqual(model.onDeviceRefusal?.fallbackProfile, profile)
  }

  @MainActor
  func testRDPSlashCommandsAccessGateAndTableExport() async throws {
    let provider = ChatProvider { _ in
      AsyncThrowingStream { stream in
        stream.yield(.textDelta("Screen response"))
        stream.finish()
      }
    }
    let (model, _) = try chatModel(provider: provider)
    let crop = CGRect(x: 0.1, y: 0.1, width: 0.5, height: 0.5)
    let capture: AIAssistantViewModel.RDPCaptureProvider = { region, _, _ in Self.screenBundle(region: region) }
    model.selectedCropRegion = crop
    model.prompt = "/help"
    await model.sendRDPMessage()
    XCTAssertTrue(model.draft.contains("/powershell"))
    XCTAssertTrue(provider.capturedRequests.isEmpty)
    model.prompt = "/count Khoa Ngoại"
    await model.sendRDPMessage(captureProvider: capture)
    XCTAssertTrue(model.showHostAccessPrompt)
    XCTAssertNil(model.attachedScreen)
    await model.confirmHostAccess()
    XCTAssertEqual(model.attachedScreen?.regionOfInterest, crop)
    XCTAssertTrue(model.draft.contains("2 of 3 rows matched"))
    XCTAssertEqual(model.screenCaptureStatusBadges.count, 3)
    XCTAssertTrue(model.exportAttachedTableMarkdown()?.contains("| Khoa | Patient |") == true)
    XCTAssertTrue(model.exportAttachedTableCSV()?.contains("Khoa Ngoại,A") == true)
    XCTAssertNil(model.exportAttachedTableCSV(tableIndex: -1))
    for command in ["/table", "/screen Khoa Ngoại?"] {
      model.prompt = command
      await model.sendRDPMessage(captureProvider: capture)
      XCTAssertTrue(model.showHostAccessPrompt)
      await model.confirmHostAccess()
      XCTAssertEqual(model.draft, "Screen response")
    }
    XCTAssertEqual(provider.capturedRequests.count, 2)
    model.setHostAccessPolicy(.never)
    model.prompt = "/screen"
    await model.sendRDPMessage(captureProvider: capture)
    XCTAssertNotNil(model.errorMessage)
    XCTAssertNil(model.attachedScreen)
    XCTAssertEqual(provider.capturedRequests.count, 2)
  }

  @MainActor
  func testRDPSessionResetDiscardsLateStreamOutput() async throws {
    let events = AsyncThrowingStream<AIChatStreamEvent, Error>.makeStream()
    defer { events.continuation.finish() }
    let provider = ChatProvider { _ in events.stream }
    let (model, _) = try chatModel(provider: provider)
    model.setHostAccessPolicy(.alwaysAllow)
    model.prompt = "Read this screen."
    model.attachRDPScreen(Self.screenBundle())
    let task = Task { await model.sendRDPMessage() }
    for _ in 0..<1000 { if !provider.capturedRequests.isEmpty { break }; await Task.yield() }
    XCTAssertEqual(provider.capturedRequests.count, 1)
    events.continuation.yield(.textDelta("partial"))
    for _ in 0..<1000 { if !model.draft.isEmpty { break }; await Task.yield() }
    XCTAssertEqual(model.draft, "partial")
    model.handleRDPSessionReset()
    events.continuation.yield(.textDelta("late screen data"))
    await task.value
    XCTAssertFalse(model.isGenerating)
    XCTAssertTrue(model.draft.isEmpty)
    XCTAssertTrue(model.turns.isEmpty)
    XCTAssertTrue(model.liveAssistantBlocks.isEmpty)
    XCTAssertNil(model.attachedScreen)
  }

  private actor RecordingProvider: AIProviderService {
    private(set) var payload = ""
    func generateDraft(prompt: String) async throws -> String {
      payload = prompt
      return "echo done"
    }
  }

  @MainActor
  func testHistoryPayloadMatchesPreviewAndHasTenTurnLimit() async {
    let provider = RecordingProvider()
    let model = AIAssistantViewModel(provider: provider)
    for index in 0..<12 {
      model.prompt = "question \(index)"
      model.preparePreview()
      let preview = model.redactionPreview
      await model.generateDraft()
      let sent = await provider.payload
      XCTAssertEqual(sent, preview)
    }
    XCTAssertEqual(model.turns.count, 10)
    XCTAssertEqual(model.turns.first?.prompt, "question 2")
    XCTAssertEqual(model.turns.last?.prompt, "question 11")
  }

  private struct LargeResponseProvider: AIProviderService {
    func generateDraft(prompt: String) async throws -> String {
      String(repeating: "🦊", count: 20_000)
    }
  }

  @MainActor
  func testLargeHistoryStaysWithinUTF8BudgetAndPreservesCurrentPrompt() async {
    let model = AIAssistantViewModel(provider: LargeResponseProvider())
    for index in 0..<3 {
      model.prompt = "previous question \(index)"
      model.preparePreview()
      await model.generateDraft()
      XCTAssertEqual(model.turns.last?.prompt, "previous question \(index)")
      let retained = model.turns.map { "User: \($0.prompt)\nAssistant: \($0.response)" }.joined(separator: "\n\n")
      XCTAssertLessThanOrEqual(retained.utf8.count, 65_536)
    }
    for current in ["Current question 🦊", String(repeating: "🦊", count: 16_384)] {
      model.prompt = current
      model.preparePreview()
      XCTAssertLessThanOrEqual(model.redactionPreview.utf8.count, 65_536)
      XCTAssertTrue(model.redactionPreview.hasSuffix(current))
      XCTAssertFalse(model.redactionPreview.contains("�"))
    }
  }

  @MainActor
  func testUnsavedConnectionChecksDoNotChangePersistedOrActiveProfile() async throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: directory) }
    let databaseURL = directory.appendingPathComponent("metadata.sqlite")
    let metadata = try SQLiteHostRepository(databaseURL: databaseURL)
    defer { try? metadata.close() }
    let repository = try AIProviderSettingsRepository(databaseURL: databaseURL)
    let persisted = AIProviderProfile(id: "working", name: "Ollama", kind: .localOpenAICompatible,
      endpointURL: URL(string: "http://localhost:11434/v1"), modelName: "working-model")
    try repository.saveProfile(persisted)
    let model = AIAssistantViewModel(repository: repository)
    try model.apply(persisted)
    let selection = UserDefaults.standard.string(forKey: "ai.selectedProfileID")
    let edited = AIProviderProfile(id: persisted.id, name: "LM Studio", kind: .localOpenAICompatible,
      endpointURL: URL(string: "http://localhost:1234/v1"), modelName: "unsaved-model")
    await model.testConnection(profile: edited, tester: { AIProviderConnectionCheckResult(latencyMs: 1) })
    XCTAssertEqual(model.connectionTestState, .succeeded(latencyMs: 1, modelCount: nil))
    XCTAssertEqual(try repository.listProfiles(), [persisted])
    await model.testConnection(profile: edited, tester: { throw AIProviderError.unavailable })
    guard case .failed = model.connectionTestState else { return XCTFail("Expected failed connection") }
    XCTAssertEqual(try repository.listProfiles(), [persisted])
    XCTAssertEqual(model.profile, persisted)
    XCTAssertEqual(model.selectedProfileID, persisted.id)
    XCTAssertEqual(UserDefaults.standard.string(forKey: "ai.selectedProfileID"), selection)
  }

  @MainActor
  func testCLIProfileCRUDClearsTrustOnPathChangeAndDeletion() throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: directory) }
    let databaseURL = directory.appendingPathComponent("metadata.sqlite")
    let metadata = try SQLiteHostRepository(databaseURL: databaseURL)
    defer { try? metadata.close() }
    let repository = try AIProviderSettingsRepository(databaseURL: databaseURL)
    let model = AIAssistantViewModel(repository: repository)
    let initial = AIProviderProfile(name: "Claude Code", kind: .claudeAgent, cliExecutablePath: "/Applications/claude")
    let changed = AIProviderProfile(id: initial.id, name: "Claude Code", kind: .claudeAgent,
      cliExecutablePath: "/Applications/other-claude")
    let trustKey = "ai.cliTrustedPath." + initial.id
    let selectionKey = "ai.selectedProfileID"
    let previousSelection = UserDefaults.standard.string(forKey: selectionKey)
    defer {
      UserDefaults.standard.set(previousSelection, forKey: selectionKey)
      UserDefaults.standard.removeObject(forKey: trustKey)
    }
    try model.addProfile(initial)
    XCTAssertEqual(try repository.listProfiles(), [initial])
    XCTAssertEqual(model.profile, initial)
    XCTAssertThrowsError(try model.addProfile(initial))
    UserDefaults.standard.set(["path": "/Applications/claude", "canonical": "/Applications/claude",
      "kind": initial.kind.rawValue], forKey: trustKey)
    try model.updateProfile(changed)
    XCTAssertNil(UserDefaults.standard.object(forKey: trustKey))
    XCTAssertEqual(model.profile, changed)
    XCTAssertEqual(try repository.listProfiles(), [changed])
    UserDefaults.standard.set(["path": "/Applications/other-claude", "canonical": "/Applications/other-claude",
      "kind": changed.kind.rawValue], forKey: trustKey)
    try model.deleteProfile(id: initial.id)
    XCTAssertNil(UserDefaults.standard.object(forKey: trustKey))
    XCTAssertNil(model.profile)
    XCTAssertTrue(try repository.listProfiles().isEmpty)
  }

  @MainActor
  func testCLIApprovalAndOverrideTrustInBothSidebars() async throws {
    for kind in [AIProviderKind.claudeAgent, .codexCLI] {
      for mode in [AIAssistantSessionMode.ssh, .rdp] {
        let profile = AIProviderProfile(name: "CLI", kind: kind, cliExecutablePath: "/Applications/unsigned-agent")
        let model = AIAssistantViewModel()
        model.sessionMode = mode
        model.sessionID = "reviewed-session"
        try model.apply(profile)
        await model.testConnection(profile: profile)
        guard case .failed(let trustMessage) = model.connectionTestState else {
          return XCTFail("Untrusted override was accepted")
        }
        model.prompt = "Explain this log"
        if mode == .ssh {
          await model.generateDraft()
          XCTAssertNil(model.errorMessage)
          model.preparePreview()
        } else {
          await model.confirmAndSendCloudRequest()
          XCTAssertNil(model.errorMessage)
          await model.sendRDPMessage()
          await model.confirmHostAccess()
          let pending = try XCTUnwrap(model.pendingCloudSend)
          XCTAssertEqual(pending.approval.modelName, "")
          XCTAssertEqual(pending.approval.sessionID, "reviewed-session")
          XCTAssertTrue(pending.request.tools.isEmpty)
        }
        XCTAssertTrue(model.redactionPreview.contains("Explain this log"))
        if mode == .ssh { await model.generateDraft() }
        else { await model.confirmAndSendCloudRequest() }
        XCTAssertEqual(model.errorMessage, AppLocalization.string("Allow cloud AI for this production payload"))
        model.allowCloudOnProduction = true
        if mode == .ssh { await model.generateDraft() }
        else { await model.confirmAndSendCloudRequest() }
        XCTAssertEqual(model.errorMessage, trustMessage)
        XCTAssertTrue(model.draft.isEmpty)
      }
    }
  }

  @MainActor
  func testFetchLocalModelsRejectsNonLoopbackEndpoint() async throws {
    let model = AIAssistantViewModel()
    let url = try XCTUnwrap(URL(string: "http://example.test/v1"))
    do {
      _ = try await model.fetchLocalModels(endpoint: url)
      XCTFail("Expected endpoint validation to fail")
    } catch {
      XCTAssertEqual(error as? AIProviderError, .invalidEndpoint)
    }
  }

  @MainActor
  func testInstalledCodexReportsFailClosedStatus() async throws {
    let model = AIAssistantViewModel()
    let statuses = await model.probeCLIAgents()
    guard let status = statuses[.codexCLI] else { throw XCTSkip("A verified Codex installation is unavailable") }
    let version = try XCTUnwrap(status.version)
    XCTAssertFalse(status.isAuthenticated)
    await model.testConnection(profile: .init(name: "Codex CLI", kind: .codexCLI))
    guard case .failed(let detail) = model.connectionTestState else { return XCTFail("Codex must fail closed") }
    XCTAssertTrue(detail.contains(version))
    if version == "0.172.0" { XCTAssertTrue(detail.contains("unified_exec")) }
  }

  func testMessageParserAndQuickActions() {
    XCTAssertEqual(AIAssistantMessageParser.parse("hello"), [.prose(id: "0", text: "hello")])
    let text = "Intro\n```bash\necho hi\n```\nMiddle\n```powershell\nGet-Service\n```"
    let segments = AIAssistantMessageParser.parse(text)
    XCTAssertEqual(segments.count, 4)
    XCTAssertEqual(segments[1], .code(id: "1", language: "bash", content: "echo hi\n"))
    XCTAssertEqual(segments[3], .code(id: "3", language: "powershell", content: "Get-Service\n"))
    XCTAssertEqual(AIAssistantMessageParser.parse("```bash\necho"), [.code(id: "0", language: "bash", content: "echo")])
    XCTAssertEqual(AIAssistantMessageParser.firstCommandCandidate(in: text), "echo hi")
    XCTAssertNil(AIAssistantMessageParser.firstCommandCandidate(in: "just prose"))
    XCTAssertEqual(AIQuickAction.actions(for: .ssh), [.explainError, .writeCommand, .fixCommand])
    XCTAssertEqual(AIQuickAction.actions(for: .rdp), [.readScreen, .extractTable, .countScreenData, .powerShellCommand, .explainWindowsError, .troubleshootService])
  }

  @MainActor
  func testClipboardRedactionAndRDPInsertion() {
    let model = AIAssistantViewModel()
    model.prompt = "password=canary-secret"
    model.preparePreview()
    XCTAssertTrue(model.redactionChangedInput)
    model.confirmInsertion(sessionID: "a")
    model.attachClipboardContext("PRIVATE_BODY_CANARY\n-----END PRIVATE KEY-----\nsafe")
    XCTAssertFalse(model.prompt.contains("PRIVATE_BODY_CANARY"))
    XCTAssertTrue(model.redactionPreview.isEmpty)
    XCTAssertNil(model.confirmedSessionID)
    model.sessionMode = .rdp
    model.draft = "pwd"
    model.confirmInsertion(sessionID: "a")
    XCTAssertThrowsError(try model.insert(targetSessionID: "a", currentSessionID: "a", isAtShellPrompt: true, confirmed: true) { _ in XCTFail("RDP must not insert") })
  }

  @MainActor
  func testSelectingActiveProfileRequiresNewReview() throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: directory) }
    let url = directory.appendingPathComponent("metadata.sqlite")
    let metadata = try SQLiteHostRepository(databaseURL: url)
    defer { try? metadata.close() }
    let repository = try AIProviderSettingsRepository(databaseURL: url)
    let model = AIAssistantViewModel(repository: repository)
    let previous = UserDefaults.standard.object(forKey: "ai.selectedProfileID")
    defer { UserDefaults.standard.set(previous, forKey: "ai.selectedProfileID") }
    model.saveSettings(name: "Apple Foundation Models", endpoint: "", model: "")
    let firstID = model.selectedProfileID
    model.createNewProfile()
    model.saveSettings(name: "Local", endpoint: "http://localhost:11434/v1", model: "test")
    model.prompt = "review me"
    model.preparePreview()
    model.allowCloudOnProduction = true
    model.selectActiveProfile(id: firstID)
    XCTAssertEqual(model.profile?.kind, .appleFoundationModels)
    XCTAssertEqual(UserDefaults.standard.string(forKey: "ai.selectedProfileID"), firstID)
    XCTAssertTrue(model.redactionPreview.isEmpty)
    XCTAssertFalse(model.allowCloudOnProduction)
  }

}
