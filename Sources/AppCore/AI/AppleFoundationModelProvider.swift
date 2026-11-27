import Foundation
#if canImport(FoundationModels)
import FoundationModels
#endif

public struct AppleFoundationModelProvider: AIProviderService {
  public init() {}

  public func generateDraft(prompt: String) async throws -> String {
    guard !prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, prompt.utf8.count <= 65536 else {
      throw AIProviderError.invalidInput
    }
    #if canImport(FoundationModels)
    if #available(macOS 26.0, *) {
      guard SystemLanguageModel.default.isAvailable else { throw AIProviderError.unavailable }
      let session = LanguageModelSession(instructions: AIPromptDefense.systemGuardrailInstruction)
      do {
        return try await session.respond(to: AIRedactionFilter.preview(prompt)).content
      } catch {
        if Task.isCancelled { throw CancellationError() }
        throw AIProviderError.requestFailed
      }
    }
    #endif
    throw AIProviderError.unavailable
  }
}

/// The caller can offer another provider after an on-device refusal.
public struct OnDeviceRefusal: LocalizedError, Equatable, Sendable {
  public init() {}
  public var errorDescription: String? { "The on-device model declined this request." }
}

extension AppleFoundationModelProvider {
  public func streamChat(request: AIChatRequest) -> AsyncThrowingStream<AIChatStreamEvent, Error> {
    guard request.images.isEmpty else { return .failure(AIProviderError.visionUnsupported) }
    #if canImport(FoundationModels)
    if #available(macOS 26.0, *) {
      return AsyncThrowingStream { continuation in
        let task = Task {
          do {
            try await Self.generateChat(request, continuation: continuation)
            continuation.finish()
          } catch {
            continuation.finish(throwing: Self.chatError(error))
          }
        }
        continuation.onTermination = { _ in task.cancel() }
      }
    }
    #endif
    return .failure(AIProviderError.unavailable)
  }

  static func candidates(for request: AIChatRequest) -> [(message: String, history: String)] {
    func render(_ compact: Bool) -> (message: String, history: String) {
      let turns = request.turns.enumerated().map { index, turn in
        let isHistory = index < request.turns.count - 1 || turn.role == .assistant
        return turn.blocks.compactMap { block -> String? in
          if compact, !isHistory, case .attachment(.rdpScreen) = block,
             let document = scopedDocument(for: request) {
            return request.renderedText(document.compactSummary(maxCharacters: 720), source: "rdp-screen")
          }
          if case .toolUse(let call) = block {
            return request.renderedText("\(call.name) \(call.argumentsJSON)", source: "tool-call")
          }
          return request.text(for: block, history: isHistory)
        }.joined(separator: "\n")
      }
      if request.turns.last?.role == .user {
        return (turns.last ?? "", turns.dropLast().joined(separator: "\n"))
      }
      return ("", turns.joined(separator: "\n"))
    }
    let full = render(false)
    let compact = render(true)
    return full == compact ? [full] : [full, compact]
  }

  private static func scopedDocument(for request: AIChatRequest) -> RdpScreenDocument? {
    guard let document = request.rdpScreenDocument else { return nil }
    for block in request.turns.reversed().lazy.flatMap({ $0.blocks.reversed() }) {
      if case .attachment(.rdpScreen(_, _, _, let crop, _, _, _)) = block {
        guard let crop else { return document }
        guard let actual = document.regionOfInterest, actual.size.width > 0, actual.size.height > 0,
              crop.contains(actual) else { return nil }
        return document
      }
    }
    return document
  }

  #if canImport(FoundationModels)
  @available(macOS 26.0, *)
  private static func generateChat(_ request: AIChatRequest,
    continuation: AsyncThrowingStream<AIChatStreamEvent, Error>.Continuation) async throws {
    let model = SystemLanguageModel.default
    guard model.isAvailable else { throw AIProviderError.unavailable }
    guard request.maxOutputTokens.map({ $0 > 0 }) ?? true else { throw AIProviderError.invalidInput }

    let reserve = min(request.maxOutputTokens ?? 1024, 1024)
    let tools: [any Tool]
    if let doc = scopedDocument(for: request), !doc.tables.isEmpty, let sessionID = request.sessionID {
      tools = [QueryScreenTableTool(sessionID: sessionID, document: doc)]
    } else {
      tools = []
    }
    let instructions = Instructions(request.systemPrompt)
    // Bound internal query rounds and leave space for their result and transcript overhead.
    let toolRoundReserve = tools.isEmpty ? 0 : AIChatToolDispatcher.maxToolRounds * 320
    let toolSchema = tools.isEmpty ? "" : AIChatToolDispatcher.toolSpecs.first { $0.name == "query_rdp_table" }?.inputSchema.compactText ?? ""
    let fits: String?
    if #available(macOS 26.4, *) {
      let fixed = try await model.tokenCount(for: instructions) + model.tokenCount(for: tools)
      let budget = model.contextSize - reserve - toolRoundReserve - fixed - 32
      var candidate: String?
      for parts in candidates(for: request) {
        let input = [parts.history, parts.message].filter { !$0.isEmpty }.joined(separator: "\n\n")
        if try await model.tokenCount(for: Prompt(input)) <= budget {
          candidate = input
          break
        }
      }
      fits = candidate
    } else {
      fits = candidates(for: request).first { parts in
        AIChatPreflight.rejection(systemPrompt: request.systemPrompt, message: parts.message,
          history: parts.history, tools: toolSchema, replyReserve: reserve + toolRoundReserve + 64) == nil
      }.map { [$0.history, $0.message].filter { !$0.isEmpty }.joined(separator: "\n\n") }
    }
    guard let fits else { throw AIProviderError.contextWindowExceeded }
    guard !fits.isEmpty else { throw AIProviderError.invalidInput }
    let session = LanguageModelSession(model: model, tools: tools, instructions: instructions)
    var emitted = ""
    var filter = AIPromptDefense.StreamingTagFilter()
    for try await snapshot in session.streamResponse(to: Prompt(fits), options: .init(maximumResponseTokens: reserve)) {
      try Task.checkCancellation()
      let text = snapshot.content
      guard text.utf8.starts(with: emitted.utf8) else { continue }
      let delta = filter.push(String(decoding: text.utf8.dropFirst(emitted.utf8.count), as: UTF8.self))
      emitted = text
      if !delta.isEmpty { continuation.yield(.textDelta(delta)) }
    }
    let tail = filter.finish()
    if !tail.isEmpty { continuation.yield(.textDelta(tail)) }
    continuation.yield(.finished(stopReason: nil))
  }

  @available(macOS 26.0, *)
  private static func chatError(_ error: Error) -> Error {
    #if compiler(>=6.4)
    if #available(macOS 27.0, *), let error = error as? LanguageModelError {
      switch error {
      case .contextSizeExceeded: return AIProviderError.contextWindowExceeded
      case .refusal, .guardrailViolation, .unsupportedLanguageOrLocale: return OnDeviceRefusal()
      default: break
      }
    }
    #endif
    return legacyChatError(error)
  }

  @available(macOS 26.0, *)
  private static func legacyChatError(_ error: Error) -> Error {
    if let generationError = error as? LanguageModelSession.GenerationError {
      switch generationError {
      case .exceededContextWindowSize: return AIProviderError.contextWindowExceeded
      case .refusal, .guardrailViolation, .unsupportedLanguageOrLocale: return OnDeviceRefusal()
      default: break
      }
    }
    return AIProviderHTTP.safeError(error)
  }
  #endif
}

#if canImport(FoundationModels)
@available(macOS 26.0, *)
private struct QueryScreenTableTool: Tool {
  let name = "query_rdp_table"
  let description = "Count matches in the attached screen tables using optional exact or substring filters."
  let sessionID: String
  let document: RdpScreenDocument
  private let rounds = QueryToolRounds()

  @Generable
  struct Arguments: Encodable {
    var table_index: Int?
    var column: String?
    var contains: String?
    var equals: String?
  }

  func call(arguments: Arguments) async throws -> String {
    let round = await rounds.next()
    guard AIChatToolDispatcher.allows(round: round) else { throw AIProviderError.contextWindowExceeded }
    let json = String(decoding: try JSONEncoder().encode(arguments), as: UTF8.self)
    let context = AIRDPToolSessionContext(sessionID: sessionID, hostDisplayName: "", environmentLabel: "",
      connectionStateLabel: "", allowedRegion: document.regionOfInterest, approvedDocument: document)
    let result = await AIChatToolDispatcher().execute(.init(id: UUID().uuidString, name: name, argumentsJSON: json),
      expectedSessionID: sessionID, context: context, round: round)
    let content = AIPromptDefense.stripLeakedDelimiters(result.content)
    let bounded = String(decoding: content.utf8.prefix(160), as: UTF8.self)
    return AIPromptDefense.wrapUntrustedContext(source: "rdp-tool-result", content: bounded)
  }
}

private actor QueryToolRounds {
  private var round = 0
  func next() -> Int {
    defer { round += 1 }
    return round
  }
}
#endif
