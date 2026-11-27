import AppCore
import Foundation
import Observation
#if canImport(FoundationModels)
import FoundationModels
#endif

public struct AIConversationTurn: Identifiable, Equatable, Sendable {
  public let id: UUID
  public let prompt: String
  public let response: String
  public let userBlocks: [AIChatContentBlock]
  public let assistantBlocks: [AIChatContentBlock]
  public let providerLabel: String?

  public init(id: UUID = UUID(), prompt: String, response: String,
              userBlocks: [AIChatContentBlock]? = nil, assistantBlocks: [AIChatContentBlock]? = nil,
              providerLabel: String? = nil) {
    self.id = id
    self.prompt = prompt
    self.response = response
    self.userBlocks = userBlocks ?? [.text(prompt)]
    self.assistantBlocks = assistantBlocks ?? [.text(response)]
    self.providerLabel = providerLabel
  }
}

public struct RDPScreenAttachment: Equatable, Sendable {
  public let id = UUID()
  public let document: RdpScreenDocument
  public let image: AIImageAttachment?
  public let capturedAt: Date
  public let regionOfInterest: CGRect?
  public let resolutionDescription: String?
  public var tables: [RdpScreenTable] { document.tables }
  public var tableCount: Int { tables.count }
  public var totalRowCount: Int { tables.reduce(0) { $0 + $1.rowCount } }
  public var hadRedactions: Bool { document.hadRedactions }
  public var hadPIIMasking: Bool { document.hadPIIMasking }
  public var wasTruncated: Bool { document.wasTruncated }
  public var hasImage: Bool { image != nil }
}

public struct PendingCloudSend: Equatable, Sendable {
  public let request: AIChatRequest
  public let approval: AICloudApprovedRequest
  public let previewText: String
  public let images: [AIImageAttachment]
  public let isToolContinuation: Bool
  public let isFromOnDeviceFallback: Bool
}

public struct OnDeviceRefusalState: Equatable, Sendable {
  public let reason: String
  public let userPrompt: String
  public let fallbackProfile: AIProviderProfile?
}

public enum AIAssistantSessionMode: String, Equatable, Sendable { case ssh, rdp }

public enum AIAssistantMessageSegment: Identifiable, Equatable, Sendable {
  case prose(id: String, text: String)
  case code(id: String, language: String?, content: String)

  public var id: String {
    switch self { case .prose(let id, _), .code(let id, _, _): id }
  }
}

public enum AIAssistantMessageParser {
  public static func parse(_ text: String) -> [AIAssistantMessageSegment] {
    var result: [AIAssistantMessageSegment] = []
    var remaining = text[...]
    while let opening = remaining.range(of: "```") {
      let prose = String(remaining[..<opening.lowerBound])
      if !prose.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
        result.append(.prose(id: String(result.count), text: prose))
      }
      remaining = remaining[opening.upperBound...]
      guard let newline = remaining.firstIndex(of: "\n") else {
        let language = remaining.trimmingCharacters(in: .whitespacesAndNewlines)
        result.append(.code(id: String(result.count), language: language.isEmpty ? nil : language, content: ""))
        return result
      }
      let language = remaining[..<newline].trimmingCharacters(in: .whitespacesAndNewlines)
      remaining = remaining[remaining.index(after: newline)...]
      if let closing = remaining.range(of: "```") {
        result.append(.code(id: String(result.count), language: language.isEmpty ? nil : language, content: String(remaining[..<closing.lowerBound])))
        remaining = remaining[closing.upperBound...]
      } else {
        result.append(.code(id: String(result.count), language: language.isEmpty ? nil : language, content: String(remaining)))
        return result
      }
    }
    let prose = String(remaining)
    if !prose.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
      result.append(.prose(id: String(result.count), text: prose))
    }
    return result
  }

  public static func firstCommandCandidate(in text: String) -> String? {
    for segment in parse(text) {
      if case .code(_, _, let content) = segment {
        let command = content.trimmingCharacters(in: .whitespacesAndNewlines)
        if !command.isEmpty { return command }
      }
    }
    return nil
  }
}

public enum AIQuickAction: String, CaseIterable, Sendable {
  case explainError, writeCommand, fixCommand, powerShellCommand, explainWindowsError, troubleshootService
  case readScreen, extractTable, countScreenData

  public static func actions(for mode: AIAssistantSessionMode) -> [AIQuickAction] {
    switch mode {
    case .ssh: [.explainError, .writeCommand, .fixCommand]
    case .rdp: [.readScreen, .extractTable, .countScreenData, .powerShellCommand, .explainWindowsError, .troubleshootService]
    }
  }

  public var promptPrefix: String {
    switch self {
    case .readScreen: "/screen "
    case .extractTable: "/table "
    case .countScreenData: "/count "
    default: title + ":\n"
    }
  }

  var title: String {
    switch self {
    case .readScreen: AppLocalization.string("Read Screen")
    case .extractTable: AppLocalization.string("Extract Table")
    case .countScreenData: AppLocalization.string("Count Screen Data")
    case .explainError: AppLocalization.string("Explain Error")
    case .writeCommand: AppLocalization.string("Write Command")
    case .fixCommand: AppLocalization.string("Fix Command")
    case .powerShellCommand: AppLocalization.string("PowerShell Command")
    case .explainWindowsError: AppLocalization.string("Explain Windows Error")
    case .troubleshootService: AppLocalization.string("Troubleshoot Service")
    }
  }
}

public enum AIConnectionTestState: Equatable, Sendable {
  case idle, testing, succeeded(latencyMs: Int, modelCount: Int?), failed(String)
}

/// US-028 / SEC-T01: in-memory drafts; only the validated insertion callback can reach a terminal.
@MainActor @Observable
final class AIAssistantViewModel {
  public var sessionMode: AIAssistantSessionMode = .ssh {
    didSet {
      if oldValue == .rdp, sessionMode != .rdp { handleRDPSessionReset() }
      invalidateConfirmation()
    }
  }
  var prompt = "" {
    didSet {
      if oldValue != prompt, sessionMode == .rdp || profile?.kind.isCLIAgent == true { cancelGeneration() }
      invalidatePayload()
    }
  }
  var draft = "" { didSet { invalidateConfirmation() } }
  var riskAcknowledged = false
  var sessionID: String? {
    didSet {
      guard oldValue != sessionID else { return }
      if sessionMode == .rdp { handleRDPSessionReset() }
      else {
        if profile?.kind.isCLIAgent == true { cancelGeneration() }
        invalidatePayload()
      }
    }
  }
  private(set) var confirmedSessionID: String?
  var allowCloudOnProduction = false
  private(set) var credentials: [CredentialRefRecord] = []
  var host: HostRecord? {
    didSet {
      if sessionMode == .rdp, oldValue?.id != host?.id { handleRDPSessionReset() }
      else {
        if sessionMode == .rdp || profile?.kind.isCLIAgent == true { cancelGeneration() }
        invalidatePayload()
      }
    }
  }
  private(set) var redactionPreview = ""
  private(set) var isGenerating = false
  private(set) var errorMessage: String?
  private(set) var providerName = "On-device"
  private(set) var profile: AIProviderProfile?
  public private(set) var turns: [AIConversationTurn] = []
  public private(set) var savedProfiles: [AIProviderProfile] = []
  public var selectedProfileID = "local-default"
  public private(set) var connectionTestState: AIConnectionTestState = .idle
  private var generationTask: Task<Void, Never>?
  private var generationID = UUID()
  private var connectionTestID = UUID()
  private static let selectedProfileKey = "ai.selectedProfileID"
  private var repository: AIProviderSettingsRepository?
  private var payloadRevision = UUID()
  private var sshCLIPreview: AIChatRequest?
  private var provider: any AIProviderService
  typealias RDPCaptureProvider = @Sendable (CGRect?, Bool, Bool) async throws -> RdpScreenCaptureBundle
  private struct RDPTurn {
    let prompt: String
    let blocks: [AIChatContentBlock]
    let context: AIRDPToolSessionContext
    let fallback: Bool
    var round = 0
  }
  private var rdpTurn: RDPTurn?
  private let bridgeSessionID = UUID().uuidString
  private var effectiveSessionID: String { sessionID ?? bridgeSessionID }
  private var hostAccessGate = AIHostAccessGate()
  private var pendingHostAccessAction: (() async -> Void)?
  public private(set) var showHostAccessPrompt = false
  public private(set) var attachedScreen: RDPScreenAttachment?
  public private(set) var pendingCloudSend: PendingCloudSend?
  public private(set) var onDeviceRefusal: OnDeviceRefusalState?
  public private(set) var liveAssistantBlocks: [AIChatContentBlock] = []
  public var includeImageForVision = false { didSet { if oldValue != includeImageForVision { cancelGeneration(); invalidatePayload() } } }
  public var redactScreenPII = false { didSet { if oldValue != redactScreenPII { detachRDPScreen(); turns = [] } } }
  public var selectedCropRegion: CGRect? { didSet { if oldValue != selectedCropRegion { detachRDPScreen(); turns = [] } } }
  public var autoCaptureScreenOnSend = true
  public var activeCapabilities: AIModelCapabilities { AIModelCapabilities.resolve(for: profile) }
  public var canAttachVisionImage: Bool { activeCapabilities.supportsImages }
  public var isCloudProvider: Bool { profile?.kind.isCloud == true }
  public var isOnDeviceProvider: Bool { profile == nil || profile?.kind == .appleFoundationModels }
  private var clipboardBlock: AIChatContentBlock?
  private weak var boundRDPSession: RdpEmbeddedSessionModel?
  #if DEBUG
  private let chatProviderOverride: (any AIProviderService)?
  #endif


  init(provider: any AIProviderService = AppleFoundationModelProvider(), credentials: [CredentialRefRecord] = [],
       repository: AIProviderSettingsRepository? = nil, chatProviderOverride: (any AIProviderService)? = nil,
       savedProfiles: [AIProviderProfile] = []) {
    self.provider = provider
    self.credentials = credentials
    self.repository = repository
    #if DEBUG
    self.chatProviderOverride = chatProviderOverride
    #endif
    self.savedProfiles = savedProfiles
  }

  public var redactionChangedInput: Bool { !redactionPreview.isEmpty && AIRedactionFilter.preview(prompt) != prompt }

  var riskAssessment: AIDestructiveCommandClassifier.RiskAssessment { AIDestructiveCommandClassifier.assess(draft) }
  var requiresElevatedRiskConfirmation: Bool { riskAssessment.requiresElevatedConfirmation(isProduction: environmentPolicy.isProduction) }
  var isDestructive: Bool { riskAssessment.level == .destructive }

  func loadSettings() {
    do {
      let metadata = try SQLiteHostRepository.openApplicationRepository()
      defer { try? metadata.close() }
      credentials = try metadata.listCredentialRefs()
      guard let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first else {
        throw AIProviderError.storageFailure
      }
      let repository = try AIProviderSettingsRepository(databaseURL: SQLiteHostRepository.applicationDatabaseURL(applicationSupportDirectory: support))
      self.repository = repository
      savedProfiles = try repository.listProfiles()
      selectedProfileID = UserDefaults.standard.string(forKey: Self.selectedProfileKey) ?? selectedProfileID
      if let profile = savedProfiles.first(where: { $0.id == selectedProfileID && $0.isEnabled }) ?? savedProfiles.first(where: { $0.isEnabled }) {
        try apply(profile)
      }
      errorMessage = nil
    } catch {
      errorMessage = AppLocalization.string("AI settings unavailable.")
    }
  }

  func saveSettings(name: String, endpoint: String, model: String, credentialRefID: String? = nil) {
    do {
      let profile = settingsProfile(name: name, endpoint: endpoint, model: model, credentialRefID: credentialRefID)
      try saveProfile(profile, trustCustomExecutable: false, select: true)
    } catch {
      errorMessage = AppLocalization.string("Could not save AI settings. Check the provider, credential, URL and model name.")
    }
  }

  func settingsProfile(name: String, endpoint: String, model: String, credentialRefID: String?) -> AIProviderProfile {
    let isApple = name == "Apple Foundation Models"
    let kind: AIProviderKind = ["OpenAI": .openAI, "Anthropic": .anthropic, "Gemini": .googleGemini, "OpenRouter": .openRouter][name] ?? (isApple ? .appleFoundationModels : .localOpenAICompatible)
    return AIProviderProfile(id: selectedProfileID, name: name, kind: kind,
      endpointURL: isApple || kind.isAPIKeyCloud ? nil : URL(string: endpoint), modelName: isApple ? nil : model,
      credentialRefID: kind.isAPIKeyCloud ? credentialRefID : nil)
  }

  func apply(_ profile: AIProviderProfile) throws {
    switch profile.kind {
    case .openAI, .anthropic, .googleGemini, .openRouter:
      try BYOKCloudProvider.validateProfile(profile)
      guard credentials.contains(where: { $0.id == profile.credentialRefID }) else { throw AIProviderError.invalidProfile }
      providerName = profile.name
    case .claudeAgent, .codexCLI:
      providerName = profile.name
    case .appleFoundationModels:
      provider = AppleFoundationModelProvider()
      providerName = "On-device"
    case .localOpenAICompatible:
      guard let endpoint = profile.endpointURL, let model = profile.modelName else { throw AIProviderError.invalidProfile }
      provider = try LocalOpenAICompatibleProvider(endpoint: endpoint, model: model)
      providerName = "Local"
    }
    cancelGeneration()
    self.profile = profile
    selectedProfileID = profile.id
    connectionTestID = UUID()
    connectionTestState = .idle
    invalidatePayload()
  }

  private static let historyByteLimit = 65_536

  private static func utf8Prefix(_ text: String, maxBytes: Int) -> String {
    guard text.utf8.count > maxBytes else { return text }
    var bytes = Array(text.utf8.prefix(maxBytes))
    while !bytes.isEmpty {
      if let prefix = String(bytes: bytes, encoding: .utf8) { return prefix }
      bytes.removeLast()
    }
    return ""
  }

  func preparePreview() {
    if sessionMode == .rdp {
      guard pendingCloudSend == nil else { return }
      redactionPreview = AIRedactionFilter.preview(prompt)
      errorMessage = nil
      return
    }
    sshCLIPreview = nil
    if profile?.kind.isCLIAgent == true { allowCloudOnProduction = false }
    var history = turns.map { "User: \($0.prompt)\nAssistant: \($0.response)" }
    while true {
      let payload = history.isEmpty ? prompt : history.joined(separator: "\n\n") + "\n\nUser: " + prompt
      redactionPreview = AIRedactionFilter.preview(payload)
      if history.isEmpty {
        redactionPreview = Self.utf8Prefix(redactionPreview, maxBytes: Self.historyByteLimit)
        break
      }
      if redactionPreview.utf8.count <= Self.historyByteLimit { break }
      history.removeFirst()
    }
    errorMessage = nil
    if let profile, profile.kind.isCLIAgent, !redactionPreview.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
      let request = AIChatRequest(turns: [.init(role: .user, blocks: [.text(redactionPreview)])],
        systemPrompt: AIPromptDefense.systemGuardrailInstruction, sessionID: effectiveSessionID)
      do {
        redactionPreview = String(decoding: try AICloudApprovalHasher.serializedPayload(request: request,
          providerKind: profile.kind, modelName: profile.modelName ?? ""), as: UTF8.self)
        sshCLIPreview = request
      } catch {
        redactionPreview = ""
        errorMessage = AppLocalization.string("Could not prepare AI payload.")
      }
    }
  }

  func generateDraft() async {
    if sessionMode == .rdp {
      if pendingCloudSend != nil { await confirmAndSendCloudRequest() }
      else { await sendRDPMessage() }
      return
    }
    guard !isGenerating, !redactionPreview.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
    let policy = environmentPolicy
    let cliRequest = sshCLIPreview
    if profile?.kind.isCLIAgent == true {
      guard cliRequest?.sessionID == effectiveSessionID else { return }
      guard !policy.isProduction || allowCloudOnProduction else {
        errorMessage = AppLocalization.string("Allow cloud AI for this production payload")
        return
      }
    }
    let payload = redactionPreview
    let revision = payloadRevision
    let userPrompt = AIRedactionFilter.preview(prompt)
    let id = UUID()
    generationID = id
    isGenerating = true
    errorMessage = nil
    let task = Task { @MainActor in
      defer {
        if generationID == id { isGenerating = false; allowCloudOnProduction = false }
      }
      do {
        guard generationID == id, payloadRevision == revision else { return }
        try Task.checkCancellation()
        let chunks: AsyncThrowingStream<String, Error>
        if let profile, profile.kind.isCLIAgent, let cliRequest {
          let approval = try AICloudApprovedRequest(request: cliRequest, providerKind: profile.kind,
            modelName: profile.modelName ?? "", productionApproved: policy.allowCloudAIOnProduction)
          let requestProvider = try cloudProvider(profile, policy: policy, approval: approval)
          chunks = Self.cliText(requestProvider.streamChat(request: cliRequest))
        } else if let profile, profile.kind.isAPIKeyCloud {
          guard let credential = credentials.first(where: { $0.id == profile.credentialRefID }) else { throw AIProviderError.invalidProfile }
          chunks = try BYOKCloudProvider(profile: profile, credential: credential,
            policy: policy, confirmedPayload: payload).streamDraft(prompt: payload)
        } else { chunks = provider.streamDraft(prompt: payload) }
        var started = false
        var filter = AIPromptDefense.StreamingTagFilter()
        for try await chunk in chunks {
          try Task.checkCancellation()
          guard generationID == id, payloadRevision == revision, redactionPreview == payload else { return }
          if !started { draft = ""; started = true }
          draft += filter.push(chunk)
        }
        try Task.checkCancellation()
        guard generationID == id, payloadRevision == revision, redactionPreview == payload else { return }
        draft += filter.finish()
        let retainedPrompt = Self.utf8Prefix(userPrompt, maxBytes: Self.historyByteLimit / 2)
        let retainedResponse = Self.utf8Prefix(AIRedactionFilter.preview(draft),
          maxBytes: Self.historyByteLimit - retainedPrompt.utf8.count - "User: \nAssistant: ".utf8.count)
        turns.append(AIConversationTurn(id: UUID(), prompt: retainedPrompt, response: retainedResponse))
        turns = Array(turns.suffix(10))
        while turns.map({ "User: \($0.prompt)\nAssistant: \($0.response)" }).joined(separator: "\n\n").utf8.count > Self.historyByteLimit {
          turns.removeFirst()
        }
        invalidatePayload()
      } catch {
        if !Task.isCancelled, generationID == id, !(error is CancellationError) {
          errorMessage = Self.cliErrorMessage(error) ?? AppLocalization.string("Draft generation failed. Check provider availability and settings.")
        }
      }
    }
    generationTask = task
    await withTaskCancellationHandler { await task.value } onCancel: { task.cancel() }
  }

  private static func cliText(_ events: AsyncThrowingStream<AIChatStreamEvent, Error>) -> AsyncThrowingStream<String, Error> {
    AsyncThrowingStream { continuation in
      let task = Task {
        do {
          for try await event in events {
            switch event {
            case .textDelta(let text): continuation.yield(text)
            case .finished: break
            case .toolCall: throw AIProviderError.invalidResponse
            }
          }
          continuation.finish()
        } catch { continuation.finish(throwing: error) }
      }
      continuation.onTermination = { _ in task.cancel() }
    }
  }

  public func generate() async { await generateDraft() }

  public func cancelGeneration() {
    generationTask?.cancel()
    generationTask = nil
    generationID = UUID()
    isGenerating = false
    allowCloudOnProduction = false
    if sessionMode == .rdp {
      hostAccessGate.finishTurn(hostID: accessHostID, sessionID: effectiveSessionID)
      invalidatePayload()
      liveAssistantBlocks = []
      onDeviceRefusal = nil
    }
  }

  public func clearConversation() {
    cancelGeneration()
    turns = []
    attachedScreen = nil
    clipboardBlock = nil
    prompt = ""
    draft = ""
    errorMessage = nil
    invalidatePayload()
  }

  public static func sanitizeTerminalTail(_ rawOutput: String, maxLines: Int = 25, maxBytes: Int = 4096) -> String {
    guard maxLines > 0, maxBytes > 0 else { return "" }
    var text = rawOutput
    for pattern in [#"\u001B\[[0-9;?]*[ -/]*[@-~]"#, #"\u001B\][^\u0007\u001B]*(?:\u0007|\u001B\\)"#] {
      text = text.replacingOccurrences(of: pattern, with: "", options: .regularExpression)
    }
    text = String(String.UnicodeScalarView(text.unicodeScalars.filter {
      $0 == "\n" || $0 == "\t" || !CharacterSet.controlCharacters.contains($0)
    }))
    // Redact the full buffer before any truncation can discard a private-key header.
    text = AIRedactionFilter.preview(text)
    // An orphan end marker means the buffer itself may start inside a private key.
    if let marker = text.range(of: #"-----END [A-Z0-9 ]*PRIVATE KEY-----"#, options: .regularExpression) {
      text = "[REDACTED]" + text[marker.upperBound...]
    }
    var lines = text.components(separatedBy: "\n")
    while lines.last == "" { lines.removeLast() }
    text = lines.suffix(maxLines).joined(separator: "\n")
    if text.utf8.count > maxBytes {
      let bytes = Array(text.utf8.suffix(maxBytes))
      var offset = 0
      while offset < bytes.count && bytes[offset] & 0xC0 == 0x80 { offset += 1 }
      text = String(decoding: bytes.dropFirst(offset), as: UTF8.self)
    }
    if text.range(of: #"-----(?:BEGIN|END) [A-Z0-9 ]*PRIVATE KEY-----"#, options: .regularExpression) != nil {
      return "[REDACTED]"
    }
    return AIRedactionFilter.preview(text)
  }

  public func attachTerminalContext(_ rawOutput: String) {
    let tail = Self.sanitizeTerminalTail(rawOutput)
    guard !tail.isEmpty else { invalidatePayload(); return }
    prompt += "\n\n" + AIPromptDefense.wrapUntrustedContext(source: "terminal", content: tail)
  }

  public func attachClipboardContext(_ clipboardText: String) {
    let tail = Self.sanitizeTerminalTail(clipboardText)
    guard !tail.isEmpty else { invalidatePayload(); return }
    if sessionMode == .rdp {
      clipboardBlock = .attachment(.clipboard(preview: tail))
      invalidatePayload()
    } else {
      prompt += "\n\n" + AIPromptDefense.wrapUntrustedContext(source: "clipboard", content: tail)
    }
  }

  func attachDiagnosticContext(_ summary: String) {
    prompt = AppLocalization.string("Explain this connection failure.")
    prompt += "\n\n" + AIPromptDefense.wrapUntrustedContext(source: "diagnostics", content: Self.sanitizeTerminalTail(summary))
  }

  func attachRDPScreenOCRText(_ text: String, hadRedactions: Bool, wasTruncated: Bool) {
    let sanitized = AIRedactionFilter.preview(text)
    guard selectedCropRegion == nil else { return }
    let document = RdpScreenDocument(tables: [], paragraphs: sanitized.isEmpty ? [] : [sanitized],
      plainText: sanitized, regionOfInterest: nil, wasTruncated: wasTruncated,
      hadRedactions: hadRedactions || sanitized != text, hadPIIMasking: false,
      lineCount: sanitized.split(separator: "\n").count)
    attachRDPScreen(.init(document: document, image: nil, capturedAt: Date(),
      regionOfInterest: nil, resolutionDescription: ""))
  }

  func attachRDPScreen(_ bundle: RdpScreenCaptureBundle) {
    guard bundle.regionOfInterest.map({ $0.width > 0 && $0.height > 0 &&
      CGRect(x: 0, y: 0, width: 1, height: 1).contains($0) }) ?? true,
          bundle.regionOfInterest == selectedCropRegion,
          bundle.document.regionOfInterest == selectedCropRegion else { return }
    attachedScreen = RDPScreenAttachment(document: bundle.document, image: bundle.image,
      capturedAt: bundle.capturedAt, regionOfInterest: bundle.regionOfInterest,
      resolutionDescription: bundle.resolutionDescription.isEmpty ? nil : bundle.resolutionDescription)
    invalidatePayload()
  }

  func detachRDPScreen() {
    cancelGeneration()
    attachedScreen = nil
    invalidatePayload()
  }

  var screenCaptureStatusBadges: [String] {
    guard let screen = attachedScreen else { return [] }
    return [
      screen.hadRedactions ? AppLocalization.string("Sensitive data redacted") : nil,
      screen.hadPIIMasking ? AppLocalization.string("Screen PII masked in text (best effort)") : nil,
      screen.wasTruncated ? AppLocalization.string("Screen text truncated") : nil
    ].compactMap { $0 }
  }

  func exportAttachedTableMarkdown(tableIndex: Int = 0) -> String? { attachedTable(at: tableIndex)?.toMarkdown() }
  func exportAttachedTableCSV(tableIndex: Int = 0) -> String? { attachedTable(at: tableIndex)?.toCSV() }

  private func attachedTable(at index: Int) -> RdpScreenTable? {
    guard let tables = attachedScreen?.tables, tables.indices.contains(index) else { return nil }
    return tables[index]
  }

  private var accessHostID: String { host?.id ?? effectiveSessionID }

  func hostAccessPolicy() -> AIHostAccessPolicy { hostAccessGate.policy(for: accessHostID) }

  func setHostAccessPolicy(_ policy: AIHostAccessPolicy) {
    hostAccessGate.setPolicy(policy, hostID: accessHostID)
    if policy == .never {
      handleRDPSessionReset()
    } else if isGenerating || pendingCloudSend != nil {
      cancelGeneration()
    }
  }

  func confirmHostAccess() async {
    guard let action = pendingHostAccessAction, hostAccessPolicy() != .never else { return }
    hostAccessGate.approve(hostID: accessHostID, sessionID: effectiveSessionID)
    denyHostAccess()
    await action()
  }

  func denyHostAccess() {
    showHostAccessPrompt = false
    pendingHostAccessAction = nil
  }

  func bindRDPSession(_ session: RdpEmbeddedSessionModel) {
    boundRDPSession = session
    sessionMode = .rdp
    sessionID = session.rdpSessionToken
    session.onCaptureSessionReset = { [weak self, weak session] in
      guard let self, let session, boundRDPSession === session, sessionMode == .rdp else { return }
      if sessionID != session.rdpSessionToken { sessionID = session.rdpSessionToken }
      else { handleRDPSessionReset() }
    }
  }

  func handleRDPSessionReset() {
    cancelGeneration()
    hostAccessGate.clear()
    denyHostAccess()
    attachedScreen = nil
    selectedCropRegion = nil
    clipboardBlock = nil
    liveAssistantBlocks = []
    onDeviceRefusal = nil
    turns = []
    draft = ""
    errorMessage = nil
    invalidatePayload()
  }

  func sendRDPMessage(captureProvider: RDPCaptureProvider? = nil, resolutionDescription: String? = nil,
                      connectionStateLabel: String = "Connected", clipboardProvider: (() -> String?)? = nil) async {
    await sendRDPMessage(captureProvider: captureProvider, resolutionDescription: resolutionDescription,
      connectionStateLabel: connectionStateLabel, clipboardProvider: clipboardProvider, fallback: false)
  }

  private func sendRDPMessage(captureProvider: RDPCaptureProvider?, resolutionDescription: String?,
                              connectionStateLabel: String, clipboardProvider: (() -> String?)?, fallback: Bool) async {
    let question = AIPromptDefense.stripLeakedDelimiters(AIRedactionFilter.preview(prompt))
      .trimmingCharacters(in: .whitespacesAndNewlines)
    guard sessionMode == .rdp, !isGenerating, pendingCloudSend == nil, !question.isEmpty else { return }
    let slash = AISlashCommand.parse(question)
    if slash?.command == .help {
      finishRDPTurn(question: question, blocks: [.text(question)],
        response: AppLocalization.string("/screen reads the screen. /table extracts tables. /count counts matching rows. /explain explains an error. /powershell drafts a command for review."))
      return
    }
    let session = effectiveSessionID
    guard hostAccessGate.allows(hostID: accessHostID, sessionID: session) else {
      if hostAccessPolicy() == .never {
        errorMessage = AppLocalization.string("AI access is disabled for this host.")
      } else {
        showHostAccessPrompt = true
        pendingHostAccessAction = { [weak self] in
          await self?.sendRDPMessage(captureProvider: captureProvider, resolutionDescription: resolutionDescription,
            connectionStateLabel: connectionStateLabel, clipboardProvider: clipboardProvider, fallback: fallback)
        }
      }
      return
    }
    let crop = selectedCropRegion
    let vision = includeImageForVision && canAttachVisionImage
    let maskPII = redactScreenPII
    let isScreenCommand = slash.map { [.screen, .table, .count, .explain].contains($0.command) } ?? false
    startRDPTurn()
    await runRDPGeneration { [self] id in
      if let captureProvider, attachedScreen == nil,
         isScreenCommand || (autoCaptureScreenOnSend && !isCloudProvider) {
        try checkRDPGeneration(id, session: session)
        let bundle = try await captureProvider(crop, vision, maskPII)
        try checkRDPGeneration(id, session: session)
        guard bundle.regionOfInterest == crop, bundle.document.regionOfInterest == crop else {
          throw AIProviderError.invalidInput
        }
        attachRDPScreen(bundle)
      }
      if isScreenCommand, attachedScreen == nil {
        errorMessage = AppLocalization.string("Capture screen context before using this command.")
        return
      }
      let term = slash?.body.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
      if slash?.command == .count, term.isEmpty {
        errorMessage = AppLocalization.string("Enter a search term after /count.")
        return
      }
      var blocks: [AIChatContentBlock] = [.text(rdpQuestion(question, command: slash?.command, body: term))]
      if let screen = attachedScreen {
        blocks.append(.attachment(.rdpScreen(summary: screen.document.compactSummary(maxCharacters: 16_384),
          tableCount: screen.tableCount, rowCount: screen.totalRowCount, region: crop,
          hadRedactions: screen.hadRedactions, hadPIIMasking: screen.hadPIIMasking, wasTruncated: screen.wasTruncated)))
        if vision, let image = screen.image { blocks.append(.image(image)) }
        if slash?.command == .count {
          let matches = RdpScreenLayoutParser.query(tables: screen.tables, query: .init(contains: term))
          let response = matches.isEmpty ? AppLocalization.string("No screen tables found.") :
            matches.map { match in
              AppLocalization.format("Table %@: %@ of %@ rows matched",
                String(match.tableIndex), String(match.matchCount), String(match.totalRowsScanned))
            }.joined(separator: "\n")
          finishRDPTurn(question: question, blocks: blocks, response: response)
          return
        }
      }
      if let clipboardBlock { blocks.append(clipboardBlock) }

      let freshCapture: (@Sendable (CGRect?) async throws -> RdpScreenDocument)?
      if let captureProvider {
        freshCapture = { region in
          let bundle = try await captureProvider(region, false, maskPII)
          guard bundle.regionOfInterest == region, bundle.document.regionOfInterest == region else {
            throw AIProviderError.invalidInput
          }
          return bundle.document
        }
      } else { freshCapture = nil }
      let context = AIRDPToolSessionContext(sessionID: session, hostDisplayName: host?.displayName ?? "",
        environmentLabel: host?.environment.title ?? "", resolutionDescription: resolutionDescription ?? attachedScreen?.resolutionDescription,
        connectionStateLabel: connectionStateLabel, allowedRegion: crop, approvedDocument: attachedScreen?.document,
        clipboardRedactedSummary: clipboardProvider?().map { Self.sanitizeTerminalTail($0) },
        allowLiveCapture: freshCapture != nil, captureFreshDocument: freshCapture)
      let turn = RDPTurn(prompt: question, blocks: blocks, context: context, fallback: fallback)
      let history = turns.flatMap { previous -> [AIChatTurnWire] in
        let userBlocks = previous.userBlocks.filter {
          if case .image = $0 { return vision }
          return true
        }
        let assistantBlocks = previous.assistantBlocks.filter {
          if case .toolUse = $0 { return false }
          if case .toolResult = $0 { return false }
          return true
        }
        return [.init(role: .user, blocks: userBlocks), .init(role: .assistant, blocks: assistantBlocks)]
      }
      let request = AIChatRequest(turns: history + [.init(role: .user, blocks: blocks)],
        tools: activeCapabilities.supportsToolUse ? AIChatToolDispatcher.toolSpecs : [], sessionID: session,
        maxOutputTokens: activeCapabilities.maxOutputTokens, rdpScreenDocument: attachedScreen?.document)
      if isCloudProvider {
        try prepareCloudSend(request, turn: turn)
      } else {
        try await streamRDPTurn(request, turn: turn, provider: provider, generation: id)
      }
    }
  }

  private func rdpQuestion(_ question: String, command: AISlashCommand?, body: String) -> String {
    switch command {
    case .screen: body.isEmpty ? AppLocalization.string("Read and summarize the visible screen.") : body
    case .table: AppLocalization.string("Extract the visible tables as Markdown.") + " " + body
    case .explain: AppLocalization.string("Explain what is visible on the screen.") + " " + body
    case .powershell: AppLocalization.string("Draft a PowerShell command for explicit review.") + " " + body
    default: question
    }
  }

  private func startRDPTurn() {
    draft = ""
    liveAssistantBlocks = []
    onDeviceRefusal = nil
    errorMessage = nil
  }

  private func runRDPGeneration(_ operation: @escaping @MainActor (UUID) async throws -> Void) async {
    let id = UUID()
    generationID = id
    let question = AIPromptDefense.stripLeakedDelimiters(AIRedactionFilter.preview(prompt))
    isGenerating = true
    let task = Task { @MainActor in
      defer {
        if generationID == id {
          generationTask = nil
          isGenerating = false
          allowCloudOnProduction = false
          if pendingCloudSend == nil {
            hostAccessGate.finishTurn(hostID: accessHostID, sessionID: effectiveSessionID)
          }
        }
      }
      do {
        try await operation(id)
      } catch {
        guard !Task.isCancelled, generationID == id, !(error is CancellationError) else { return }
        let providerError = error as? AIProviderError
        if isOnDeviceProvider, error is OnDeviceRefusal || error is AIChatPreflight.Rejection
          || providerError == .contextWindowExceeded || providerError == .visionUnsupported {
          let reason: String
          switch error as? AIChatPreflight.Rejection {
          case .systemPrompt: reason = Self.preflightMessage("Screen instructions exceed the on-device context window.", vietnamese: "Hướng dẫn đọc màn hình vượt quá giới hạn ngữ cảnh của mô hình trên thiết bị.")
          case .message: reason = Self.preflightMessage("The message or attached screen is too large for the on-device model.", vietnamese: "Tin nhắn hoặc nội dung màn hình đính kèm quá dài đối với mô hình trên thiết bị.")
          case .history: reason = Self.preflightMessage("The conversation history is too large for the on-device model.", vietnamese: "Lịch sử hội thoại quá dài đối với mô hình trên thiết bị.")
          case nil: reason = AppLocalization.string(error.localizedDescription)
          }
          let candidates = savedProfiles.filter { $0.isEnabled && $0.kind != .appleFoundationModels }
          onDeviceRefusal = .init(reason: reason, userPrompt: question,
            fallbackProfile: candidates.first { !$0.kind.isCloud } ?? candidates.first)
          errorMessage = reason
        } else if error as? RdpFrameOCRError == .noFrameAvailable {
          errorMessage = AppLocalization.string("No screen frame available.")
        } else {
          errorMessage = Self.cliErrorMessage(error) ?? AppLocalization.string(providerError?.localizedDescription ?? "Could not complete the RDP AI request.")
        }
      }
    }
    generationTask = task
    await withTaskCancellationHandler { await task.value } onCancel: { task.cancel() }
  }

  func fallbackFromOnDeviceToConfiguredProvider() async {
    guard !isGenerating, let refusal = onDeviceRefusal, let fallback = refusal.fallbackProfile else { return }
    do {
      try apply(fallback)
      prompt = refusal.userPrompt
      await sendRDPMessage(captureProvider: nil, resolutionDescription: nil,
        connectionStateLabel: "Connected", clipboardProvider: nil, fallback: true)
    } catch {
      errorMessage = AppLocalization.string("AI settings unavailable.")
    }
  }

  private func prepareCloudSend(_ request: AIChatRequest, turn: RDPTurn) throws {
    guard let profile else { throw AIProviderError.invalidProfile }
    let model = profile.modelName ?? ""
    let payload = try AICloudApprovalHasher.serializedPayload(request: request, providerKind: profile.kind, modelName: model)
    let approval = try AICloudApprovedRequest(request: request, providerKind: profile.kind, modelName: model,
      productionApproved: allowCloudOnProduction)
    let images: [AIImageAttachment] = request.turns.flatMap(\.blocks).compactMap {
      if case .image(let image) = $0 { return image }
      return nil
    }
    let preview = String(decoding: payload, as: UTF8.self)
    pendingCloudSend = .init(request: request, approval: approval, previewText: preview, images: images,
      isToolContinuation: turn.round > 0, isFromOnDeviceFallback: turn.fallback)
    rdpTurn = turn
    redactionPreview = preview
  }

  func confirmAndSendCloudRequest() async {
    guard !isGenerating, let pending = pendingCloudSend, let turn = rdpTurn, let profile,
          pending.approval.sessionID == effectiveSessionID, pending.approval.providerKind == profile.kind,
          pending.approval.modelName == (profile.modelName ?? ""),
          hostAccessGate.allows(hostID: accessHostID, sessionID: effectiveSessionID) else { return }
    guard !environmentPolicy.isProduction || allowCloudOnProduction else {
      errorMessage = AppLocalization.string("Allow cloud AI for this production payload")
      return
    }
    let preview = pending.approval
    let approval = AICloudApprovedRequest(serializedPayloadSHA256: preview.serializedPayloadSHA256,
      imageSHA256s: preview.imageSHA256s, providerKind: preview.providerKind, modelName: preview.modelName,
      sessionID: preview.sessionID, productionApproved: allowCloudOnProduction)
    let policy = environmentPolicy
    pendingCloudSend = nil
    rdpTurn = nil
    redactionPreview = ""
    errorMessage = nil
    await runRDPGeneration { [self] id in
      try checkRDPGeneration(id, session: turn.context.sessionID)
      let requestProvider = try cloudProvider(profile, policy: policy, approval: approval)
      #if DEBUG
      if !profile.kind.isCLIAgent, let chatProviderOverride {
        try await streamRDPTurn(pending.request, turn: turn, provider: chatProviderOverride, generation: id)
        return
      }
      #endif
      try await streamRDPTurn(pending.request, turn: turn, provider: requestProvider, generation: id)
    }
  }

  private func checkRDPGeneration(_ id: UUID, session: String) throws {
    try Task.checkCancellation()
    guard generationID == id, effectiveSessionID == session,
          hostAccessGate.allows(hostID: accessHostID, sessionID: session) else { throw CancellationError() }
  }

  private func streamRDPTurn(_ initial: AIChatRequest, turn initialTurn: RDPTurn,
                             provider: any AIProviderService, generation: UUID) async throws {
    var request = initial
    var turn = initialTurn
    let session = turn.context.sessionID
    while true {
      try checkRDPGeneration(generation, session: session)
      if !isOnDeviceProvider || request.rdpScreenDocument == nil {
        try preflightRDPRequest(request)
      }
      var filter = AIPromptDefense.StreamingTagFilter()
      var calls: [AIToolUseBlock] = []
      var text = ""
      let firstBlock = liveAssistantBlocks.count
      for try await event in provider.streamChat(request: request) {
        try checkRDPGeneration(generation, session: session)
        switch event {
        case .textDelta(let chunk):
          appendRDPText(filter.push(chunk), text: &text, index: firstBlock)
        case .toolCall(let call):
          guard request.tools.contains(where: { $0.name == call.name }), calls.count < 8,
                !calls.contains(where: { $0.id == call.id }) else { throw AIProviderError.invalidResponse }
          calls.append(call)
          liveAssistantBlocks.append(.toolUse(call))
        case .finished: break
        }
      }
      try checkRDPGeneration(generation, session: session)
      appendRDPText(filter.finish(), text: &text, index: firstBlock)
      if calls.isEmpty {
        finishRDPTurn(question: turn.prompt, blocks: turn.blocks, response: draft, assistant: liveAssistantBlocks)
        return
      }
      guard AIChatToolDispatcher.allows(round: turn.round) else {
        errorMessage = AppLocalization.string("The screen tool round limit was reached.")
        finishRDPTurn(question: turn.prompt, blocks: turn.blocks, response: draft, assistant: liveAssistantBlocks)
        return
      }
      let uses = calls.map(AIChatContentBlock.toolUse)
      var results: [AIChatContentBlock] = []
      for call in calls {
        try checkRDPGeneration(generation, session: session)
        let result = await AIChatToolDispatcher().execute(call, expectedSessionID: session, context: turn.context, round: turn.round)
        try checkRDPGeneration(generation, session: session)
        results.append(.toolResult(result))
        liveAssistantBlocks.append(.toolResult(result))
      }
      let textBlocks: [AIChatContentBlock] = text.isEmpty ? [] : [.text(text)]
      request = AIChatRequest(turns: request.turns + [.init(role: .assistant, blocks: textBlocks + uses),
        .init(role: .user, blocks: results)], systemPrompt: request.systemPrompt, tools: request.tools,
        sessionID: session, maxOutputTokens: request.maxOutputTokens, rdpScreenDocument: request.rdpScreenDocument)
      turn.round += 1
      if isCloudProvider {
        allowCloudOnProduction = false
        try prepareCloudSend(request, turn: turn)
        return
      }
    }
  }

  private func appendRDPText(_ chunk: String, text: inout String, index: Int) {
    guard !chunk.isEmpty else { return }
    text += chunk
    draft += chunk
    if index < liveAssistantBlocks.count, case .text = liveAssistantBlocks[index] {
      liveAssistantBlocks[index] = .text(text)
    } else {
      liveAssistantBlocks.insert(.text(text), at: index)
    }
  }

  private static func preflightMessage(_ key: String, vietnamese: String) -> String {
    let translated = AppLocalization.string(key)
    let language = (AppLanguage.current.locale ?? Locale.current).language.languageCode?.identifier
    return translated == key && language == "vi" ? vietnamese : translated
  }

  private func preflightRDPRequest(_ request: AIChatRequest) throws {
    guard let limit = activeCapabilities.contextWindow else { return }
    let text = request.turns.map { turn in
      turn.blocks.compactMap { block -> String? in
        switch block {
        case .text(let text): text
        case .attachment(let item): String(describing: item)
        case .toolUse(let call): call.name + call.argumentsJSON
        case .toolResult(let result): result.content
        case .image: nil
        }
      }.joined(separator: "\n")
    }
    let tools = request.tools.map { $0.inputSchema.compactText }.joined(separator: "\n")
    if let rejection = AIChatPreflight.rejection(systemPrompt: request.systemPrompt, message: text.last ?? "",
      history: text.dropLast().joined(separator: "\n"), tools: tools, tokenLimit: limit) {
      throw rejection
    }
  }

  private func finishRDPTurn(question: String, blocks: [AIChatContentBlock], response: String,
                             assistant: [AIChatContentBlock]? = nil) {
    let response = AIPromptDefense.stripLeakedDelimiters(response)
    turns.append(.init(prompt: question, response: response, userBlocks: blocks,
      assistantBlocks: assistant ?? [.text(response)], providerLabel: assistant == nil ? nil : providerName))
    turns = Array(turns.suffix(10))
    draft = response
    liveAssistantBlocks = []
    invalidatePayload()
  }

  public func applyQuickAction(_ action: AIQuickAction, terminalOutput: String? = nil) {
    prompt = action.promptPrefix
    if let terminalOutput, !terminalOutput.isEmpty { attachTerminalContext(terminalOutput) }
  }

  public func loadProfiles() { loadSettings() }

  public func selectProfile(id: String) {
    guard let profile = savedProfiles.first(where: { $0.id == id && $0.isEnabled }) else { return }
    do {
      try apply(profile)
      UserDefaults.standard.set(profile.id, forKey: Self.selectedProfileKey)
      errorMessage = nil
    }
    catch { errorMessage = AppLocalization.string("AI settings unavailable.") }
  }

  public func selectActiveProfile(id: String) { selectProfile(id: id) }

  public func createNewProfile() {
    clearConversation()
    selectedProfileID = UUID().uuidString.lowercased()
    profile = nil
    provider = AppleFoundationModelProvider()
    providerName = "On-device"
    connectionTestID = UUID()
    connectionTestState = .idle
  }

  func addProfile(_ profile: AIProviderProfile, trustCustomExecutable: Bool = false) throws {
    guard let repository, try !repository.listProfiles().contains(where: { $0.id == profile.id }) else {
      throw AIProviderError.invalidProfile
    }
    try saveProfile(profile, trustCustomExecutable: trustCustomExecutable, select: self.profile == nil)
  }

  func updateProfile(_ profile: AIProviderProfile, trustCustomExecutable: Bool = false) throws {
    guard let repository, try repository.listProfiles().contains(where: { $0.id == profile.id }) else {
      throw AIProviderError.invalidProfile
    }
    try saveProfile(profile, trustCustomExecutable: trustCustomExecutable, select: self.profile?.id == profile.id)
  }

  private func saveProfile(_ profile: AIProviderProfile, trustCustomExecutable: Bool, select: Bool) throws {
    guard let repository else { throw AIProviderError.storageFailure }
    if profile.kind.isAPIKeyCloud {
      guard credentials.contains(where: { $0.id == profile.credentialRefID }) else { throw AIProviderError.invalidProfile }
    }
    let old = try repository.listProfiles().first { $0.id == profile.id }
    let key = Self.cliTrustKey(profile.id)
    let canonical = if trustCustomExecutable, profile.cliExecutablePath != nil {
      try AgentCLIDiscovery().resolve(profile: profile, trustCustomExecutable: true).path
    } else { nil as String? }
    if old?.cliExecutablePath != profile.cliExecutablePath || old?.kind != profile.kind {
      UserDefaults.standard.removeObject(forKey: key)
    }
    try repository.saveProfile(profile)
    if let canonical, let path = profile.cliExecutablePath {
      UserDefaults.standard.set(["path": path, "canonical": canonical, "kind": profile.kind.rawValue], forKey: key)
    }
    savedProfiles = try repository.listProfiles()
    errorMessage = nil
    if select, profile.isEnabled { selectProfile(id: profile.id) }
    else if select { selectFallbackProfile() }
  }

  func deleteProfile(id: String) throws {
    guard let repository else { throw AIProviderError.storageFailure }
    try repository.deleteProfile(id: id)
    UserDefaults.standard.removeObject(forKey: Self.cliTrustKey(id))
    savedProfiles = try repository.listProfiles()
    if profile?.id == id || selectedProfileID == id { selectFallbackProfile() }
  }

  private func selectFallbackProfile() {
    createNewProfile()
    UserDefaults.standard.removeObject(forKey: Self.selectedProfileKey)
    if let first = savedProfiles.first(where: \.isEnabled) { selectProfile(id: first.id) }
  }

  public func deleteSelectedProfile() {
    do { try deleteProfile(id: selectedProfileID) }
    catch { errorMessage = AppLocalization.string("AI settings unavailable.") }
  }

  func fetchLocalModels(endpoint: URL) async throws -> [String] {
    try await LocalOpenAICompatibleProvider(endpoint: endpoint, model: "default").fetchModels()
  }

  func probeCLIAgents() async -> [AIProviderKind: AICLIAgentStatus] {
    async let claude = try? ClaudeAgentProvider(profile: .init(name: "Claude Code", kind: .claudeAgent)).status()
    async let codex = try? CodexAgentProvider(profile: .init(name: "Codex CLI", kind: .codexCLI)).status()
    var statuses: [AIProviderKind: AICLIAgentStatus] = [:]
    statuses[.claudeAgent] = await claude
    statuses[.codexCLI] = await codex
    return statuses
  }

  private enum CLITrustError: Error { case confirmationRequired }

  private static func cliTrustKey(_ id: String) -> String { "ai.cliTrustedPath." + id }

  private func verifiedCLIProfile(_ profile: AIProviderProfile, explicitTrust: Bool = false) throws -> AIProviderProfile {
    guard let path = profile.cliExecutablePath else { return profile }
    let stored = UserDefaults.standard.dictionary(forKey: Self.cliTrustKey(profile.id)) as? [String: String]
    let trustedPath = stored?["canonical"]
    let matchesSavedOverride = stored?["path"] == path && stored?["kind"] == profile.kind.rawValue && trustedPath != nil
    guard explicitTrust || matchesSavedOverride else { throw CLITrustError.confirmationRequired }
    let canonical = try AgentCLIDiscovery().resolve(profile: profile, trustCustomExecutable: true).path
    guard explicitTrust || canonical == trustedPath else { throw CLITrustError.confirmationRequired }
    return .init(id: profile.id, name: profile.name, kind: profile.kind, modelName: profile.modelName,
      isEnabled: profile.isEnabled, cliExecutablePath: canonical)
  }

  private func cloudProvider(_ profile: AIProviderProfile, policy: AIEnvironmentPolicy,
                             approval: AICloudApprovedRequest) throws -> any AIProviderService {
    try policy.validate(providerKind: profile.kind)
    if profile.kind.isCLIAgent {
      let verified = try verifiedCLIProfile(profile)
      if profile.kind == .claudeAgent {
        return try ClaudeAgentProvider(profile: verified, policy: policy, approvedChatRequest: approval,
          trustCustomExecutable: verified.cliExecutablePath != nil)
      }
      return try CodexAgentProvider(profile: verified, policy: policy, approvedChatRequest: approval,
        trustCustomExecutable: verified.cliExecutablePath != nil)
    }
    guard let credential = credentials.first(where: { $0.id == profile.credentialRefID }) else {
      throw AIProviderError.invalidProfile
    }
    return try BYOKCloudProvider(profile: profile, credential: credential, policy: policy, approvedChatRequest: approval)
  }

  private static func cliErrorMessage(_ error: Error) -> String? {
    if error is CLITrustError {
      return preflightMessage("Confirm trust for this custom CLI executable.",
        vietnamese: "Hãy xác nhận tin cậy tệp thực thi CLI tùy chỉnh này.")
    }
    if case .unverifiedRelease(let version)? = error as? CodexAgentProvider.ContainmentError {
      return codexContainmentMessage(version)
    }
    return nil
  }

  private static func codexContainmentMessage(_ version: String) -> String {
    let message = CodexAgentProvider.ContainmentError.unverifiedRelease(version).localizedDescription
    return preflightMessage(message, vietnamese: version == "0.172.0"
      ? "Codex CLI 0.172.0 không thể tắt công cụ thực thi cục bộ (unified_exec) nên đã bị chặn."
      : "Codex CLI phiên bản \(version) chưa được xác minh để chạy ở chế độ chỉ văn bản.")
  }

  public func testConnection(profile editedProfile: AIProviderProfile? = nil, trustCustomExecutable: Bool = false, tester: (@Sendable () async throws -> AIProviderConnectionCheckResult)? = nil) async {
    guard connectionTestState != .testing else { return }
    let profile = editedProfile ?? self.profile
    connectionTestState = .testing
    let selected = selectedProfileID
    let testID = UUID()
    connectionTestID = testID
    do {
      let result: AIProviderConnectionCheckResult
      if let profile, profile.kind.isCLIAgent {
        let verified = try verifiedCLIProfile(profile, explicitTrust: trustCustomExecutable)
        let start = ContinuousClock.now
        let status = try await profile.kind == .claudeAgent
          ? ClaudeAgentProvider(profile: verified, trustCustomExecutable: verified.cliExecutablePath != nil).status()
          : CodexAgentProvider(profile: verified, trustCustomExecutable: verified.cliExecutablePath != nil).status()
        guard status.isAuthenticated else {
          guard selectedProfileID == selected, connectionTestID == testID else { return }
          if profile.kind == .codexCLI, let version = status.version,
             !CodexAgentProvider.verifiedContainmentVersions.contains(version) {
            connectionTestState = .failed(Self.codexContainmentMessage(version))
          } else {
            connectionTestState = .failed(Self.preflightMessage(status.detail ?? "Sign in to the CLI in Terminal.",
              vietnamese: "Hãy đăng nhập vào CLI trong Terminal."))
          }
          return
        }
        let elapsed = start.duration(to: .now).components
        result = .init(latencyMs: Int(elapsed.seconds * 1000 + elapsed.attoseconds / 1_000_000_000_000_000))
      } else if let tester { result = try await tester() }
      else if let profile, profile.kind.isAPIKeyCloud {
        guard let credential = credentials.first(where: { $0.id == profile.credentialRefID }) else { throw AIProviderError.invalidProfile }
        result = try await BYOKCloudProvider.testConnection(profile: profile, credential: credential)
      } else if let profile, profile.kind == .localOpenAICompatible {
        guard let endpoint = profile.endpointURL, let model = profile.modelName else { throw AIProviderError.invalidProfile }
        result = try await LocalOpenAICompatibleProvider(endpoint: endpoint, model: model).testConnection()
      } else {
        #if canImport(FoundationModels)
        if #available(macOS 26.0, *), SystemLanguageModel.default.isAvailable {
          result = AIProviderConnectionCheckResult(latencyMs: 0)
        } else { throw AIProviderError.unavailable }
        #else
        throw AIProviderError.unavailable
        #endif
      }
      guard selectedProfileID == selected, connectionTestID == testID else { return }
      connectionTestState = .succeeded(latencyMs: result.latencyMs, modelCount: result.modelCount)
    } catch {
      guard selectedProfileID == selected, connectionTestID == testID else { return }
      connectionTestState = .failed(Self.cliErrorMessage(error) ?? (profile?.kind.isCLIAgent == true
        ? Self.preflightMessage("The CLI executable is unavailable or could not be verified.",
          vietnamese: "Tệp thực thi CLI không khả dụng hoặc không thể xác minh.")
        : AppLocalization.string("Connection failed. Check provider availability and credentials.")))
    }
  }

  var environmentPolicy: AIEnvironmentPolicy {
    // Missing host context must not permit an unreviewed production cloud request.
    AIEnvironmentPolicy(environment: host?.environment ?? .production, tags: host?.tags ?? [],
      allowCloudAIOnProduction: allowCloudOnProduction)
  }

  private func invalidatePayload() {
    payloadRevision = UUID()
    sshCLIPreview = nil
    if pendingCloudSend != nil {
      hostAccessGate.finishTurn(hostID: accessHostID, sessionID: effectiveSessionID)
    }
    pendingCloudSend = nil
    rdpTurn = nil
    denyHostAccess()
    redactionPreview = ""
    invalidateConfirmation()
    allowCloudOnProduction = false
  }

  func confirmInsertion(sessionID: String?) { confirmedSessionID = sessionID }
  func invalidateConfirmation() { confirmedSessionID = nil; riskAcknowledged = false }

  func insert(targetSessionID: String?, currentSessionID: String?, isAtShellPrompt: Bool,
              confirmed: Bool, send: (String) -> Void) throws {
    guard sessionMode == .ssh else { invalidateConfirmation(); throw AITerminalInsertionGate.Rejection.confirmationRequired }
    let hasConfirmation = confirmedSessionID != nil && confirmedSessionID == targetSessionID
    let acknowledged = riskAcknowledged
    invalidateConfirmation()
    let text = try AITerminalInsertionGate().validate(command: draft, targetSessionID: targetSessionID,
      currentSessionID: currentSessionID, isAtShellPrompt: isAtShellPrompt, confirmed: confirmed && hasConfirmation,
      isProduction: environmentPolicy.isProduction, riskAcknowledged: acknowledged)
    send(text)
  }
}
