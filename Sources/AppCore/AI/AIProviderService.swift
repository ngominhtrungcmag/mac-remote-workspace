import Foundation

/// US-028: providers return in-memory drafts only and have no terminal access.
public protocol AIProviderService: Sendable {
  func generateDraft(prompt: String) async throws -> String
  func streamDraft(prompt: String) -> AsyncThrowingStream<String, Error>
  func streamChat(request: AIChatRequest) -> AsyncThrowingStream<AIChatStreamEvent, Error>
}

public enum AIProviderError: LocalizedError, Equatable, Sendable {
  case unavailable
  case invalidEndpoint
  case invalidInput
  case invalidResponse
  case requestFailed
  case responseTooLarge
  case invalidProfile
  case storageFailure
  case contextWindowExceeded
  case visionUnsupported
  case cloudApprovalRequired
}

public extension AIProviderService {
  func streamChat(request: AIChatRequest) -> AsyncThrowingStream<AIChatStreamEvent, Error> {
    guard request.images.isEmpty else { return .failure(AIProviderError.visionUnsupported) }
    let prompt = request.turns.enumerated().flatMap { index, turn in
      turn.blocks.compactMap { request.text(for: $0, history: index < request.turns.count - 1 || turn.role == .assistant) }
    }.joined(separator: "\n")
    return AsyncThrowingStream { continuation in
      let task = Task {
        var filter = AIPromptDefense.StreamingTagFilter()
        do {
          for try await chunk in streamDraft(prompt: prompt) {
            let text = filter.push(chunk)
            if !text.isEmpty { continuation.yield(.textDelta(text)) }
          }
          let tail = filter.finish()
          if !tail.isEmpty { continuation.yield(.textDelta(tail)) }
          continuation.yield(.finished(stopReason: nil))
          continuation.finish()
        } catch { continuation.finish(throwing: error) }
      }
      continuation.onTermination = { _ in task.cancel() }
    }
  }

  func streamDraft(prompt: String) -> AsyncThrowingStream<String, Error> {
    AsyncThrowingStream { continuation in
      let task = Task {
        do {
          let draft = try await generateDraft(prompt: prompt)
          try Task.checkCancellation()
          continuation.yield(draft)
          continuation.finish()
        } catch { continuation.finish(throwing: error) }
      }
      continuation.onTermination = { _ in task.cancel() }
    }
  }
}

public struct AIProviderConnectionCheckResult: Equatable, Sendable {
  public let latencyMs: Int
  public let modelCount: Int?
  public init(latencyMs: Int, modelCount: Int? = nil) {
    self.latencyMs = latencyMs
    self.modelCount = modelCount
  }
}

public extension AIProviderError {
  var errorDescription: String? {
    switch self {
    case .unavailable: "The AI provider is unavailable."
    case .invalidEndpoint: "Use a valid local AI server address."
    case .invalidInput: "Enter a prompt of at most 64 KiB."
    case .invalidResponse: "The AI provider returned an invalid or empty response."
    case .requestFailed: "The AI request failed. Check the connection and credentials."
    case .responseTooLarge: "The AI response exceeded the 1 MiB limit."
    case .invalidProfile: "The AI provider settings are invalid."
    case .contextWindowExceeded: "The AI request exceeds the model’s context window."
    case .visionUnsupported: "This model does not accept image attachments."
    case .cloudApprovalRequired: "Preview and approve this request before sending it to a cloud provider."
    case .storageFailure: "AI provider settings could not be read or saved."
    }
  }
}

/// Shared in-memory transport: count raw bytes before buffering, including unterminated lines.
enum AIProviderHTTP {
  static func stream(request: URLRequest, session: URLSession,
                     parse: @escaping @Sendable (Data) throws -> String) -> AsyncThrowingStream<String, Error> {
    AsyncThrowingStream { continuation in
      let task = Task {
        defer { session.invalidateAndCancel() }
        do {
          var yielded = false
          _ = try await consumeSSE(request: request, session: session) { data in
            let text = try parse(data)
            if !text.isEmpty {
              yielded = true
              continuation.yield(text)
            }
          }
          guard yielded else { throw AIProviderError.invalidResponse }
          continuation.finish()
        } catch {
          continuation.finish(throwing: safeError(error))
        }
      }
      continuation.onTermination = { _ in
        task.cancel()
        session.invalidateAndCancel()
      }
    }
  }

  static func consumeSSE(request: URLRequest, session: URLSession,
                         consume: (Data) throws -> Void) async throws -> Bool {
    let (bytes, response) = try await session.bytes(for: request)
    try validate(response)
    var totalBytesRead = 0
    var line = Data()
    func consumeLine() throws -> Bool {
      defer { line.removeAll(keepingCapacity: true) }
      if line.last == 0x0D { line.removeLast() }
      guard let text = String(data: line, encoding: .utf8) else { throw AIProviderError.invalidResponse }
      guard text.hasPrefix("data:") else { return false }
      var payload = text.dropFirst(5)
      if payload.first == " " { payload = payload.dropFirst() }
      if payload == "[DONE]" { return true }
      if !payload.isEmpty { try consume(Data(payload.utf8)) }
      return false
    }
    for try await byte in bytes {
      try Task.checkCancellation()
      totalBytesRead += 1
      guard totalBytesRead <= 1024 * 1024 else { throw AIProviderError.responseTooLarge }
      if byte == 0x0A {
        if try consumeLine() { return true }
      } else {
        line.append(byte)
      }
    }
    try Task.checkCancellation()
    return try !line.isEmpty && consumeLine()
  }

  static func streamChat(request: URLRequest, session: URLSession,
                         kind: AIProviderKind) -> AsyncThrowingStream<AIChatStreamEvent, Error> {
    AsyncThrowingStream { continuation in
      let task = Task {
        defer { session.invalidateAndCancel() }
        var parser = AIChatSSEParser(kind: kind)
        do {
          let sawDone = try await consumeSSE(request: request, session: session) { data in
            for event in try parser.consume(data) { continuation.yield(event) }
          }
          for event in try parser.finish(sawDone: sawDone) { continuation.yield(event) }
          continuation.finish()
        } catch { continuation.finish(throwing: safeError(error)) }
      }
      continuation.onTermination = { _ in
        task.cancel()
        session.invalidateAndCancel()
      }
    }
  }

  static func validate(_ response: URLResponse) throws {
    guard let response = response as? HTTPURLResponse, (200...299).contains(response.statusCode) else {
      throw AIProviderError.requestFailed
    }
  }

  static func safeError(_ error: Error) -> Error {
    if Task.isCancelled || error is CancellationError { return CancellationError() }
    return (error as? AIProviderError) ?? AIProviderError.requestFailed
  }

  static func check(request: URLRequest, session: URLSession) async throws -> AIProviderConnectionCheckResult {
    defer { session.invalidateAndCancel() }
    let start = ContinuousClock.now
    do {
      let (bytes, response) = try await session.bytes(for: request)
      try validate(response)
      var data = Data()
      for try await byte in bytes {
        try Task.checkCancellation()
        guard data.count < 1024 * 1024 else { throw AIProviderError.responseTooLarge }
        data.append(byte)
      }
      let json = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any]
      let count = (json?["data"] as? [Any])?.count ?? (json?["models"] as? [Any])?.count
      let duration = start.duration(to: .now).components
      return AIProviderConnectionCheckResult(
        latencyMs: max(0, Int(duration.seconds * 1000 + duration.attoseconds / 1_000_000_000_000_000)),
        modelCount: count)
    } catch { throw safeError(error) }
  }
}


extension AsyncThrowingStream where Failure == Error {
  static func failure(_ error: Error) -> Self { Self { $0.finish(throwing: error) } }
}

private struct AIChatSSEParser {
  private struct Call {
    var id = ""
    var name = ""
    var arguments = ""
    var signature: String?
  }

  let kind: AIProviderKind
  private var calls: [Int: Call] = [:]
  private var filter = AIPromptDefense.StreamingTagFilter()
  private var stopReason: String?
  private var hasText = false

  init(kind: AIProviderKind) { self.kind = kind }

  mutating func consume(_ data: Data) throws -> [AIChatStreamEvent] {
    guard let json = try JSONSerialization.jsonObject(with: data) as? [String: Any],
          json["error"] == nil else { throw AIProviderError.invalidResponse }
    let type = json["type"] as? String
    var text = ""
    switch kind {
    case .openAI:
      let index = json["output_index"] as? Int ?? 0
      switch type {
      case "response.output_text.delta": text = json["delta"] as? String ?? ""
      case "response.output_item.added", "response.output_item.done":
        if let item = json["item"] as? [String: Any], item["type"] as? String == "function_call" {
          var call = calls[index] ?? Call()
          call.id = item["call_id"] as? String ?? call.id
          call.name = item["name"] as? String ?? call.name
          if let args = item["arguments"] as? String, !args.isEmpty { call.arguments = args }
          calls[index] = call
        }
      case "response.function_call_arguments.delta":
        calls[index, default: Call()].arguments += json["delta"] as? String ?? ""
      case "response.function_call_arguments.done":
        if let args = json["arguments"] as? String { calls[index, default: Call()].arguments = args }
      case "response.completed": stopReason = "completed"
      case "response.failed", "response.incomplete", "error": throw AIProviderError.invalidResponse
      default: break
      }
    case .anthropic:
      let index = json["index"] as? Int ?? 0
      let delta = json["delta"] as? [String: Any]
      switch type {
      case "content_block_start":
        if let block = json["content_block"] as? [String: Any] {
          if block["type"] as? String == "tool_use" {
            let input = block["input"] as? [String: Any] ?? [:]
            calls[index] = Call(id: block["id"] as? String ?? "", name: block["name"] as? String ?? "",
              arguments: input.isEmpty ? "" : String(decoding: try AIChatWireJSON.encode(input), as: UTF8.self))
          } else if block["type"] as? String == "text" { text = block["text"] as? String ?? "" }
        }
      case "content_block_delta":
        if delta?["type"] as? String == "text_delta" { text = delta?["text"] as? String ?? "" }
        if delta?["type"] as? String == "input_json_delta" {
          calls[index, default: Call()].arguments += delta?["partial_json"] as? String ?? ""
        }
      case "message_delta": stopReason = delta?["stop_reason"] as? String
      case "message_stop": if stopReason == nil { stopReason = "completed" }
      default: break
      }
    case .googleGemini:
      let candidate = (json["candidates"] as? [[String: Any]])?.first
      let content = candidate?["content"] as? [String: Any]
      if let reason = candidate?["finishReason"] as? String { stopReason = reason }
      for part in content?["parts"] as? [[String: Any]] ?? [] {
        if let function = part["functionCall"] as? [String: Any] {
          let index = calls.count
          let args = function["args"] as? [String: Any] ?? [:]
          calls[index] = Call(id: function["id"] as? String ?? "mrw-gemini-\(UUID().uuidString)",
            name: function["name"] as? String ?? "",
            arguments: String(decoding: try AIChatWireJSON.encode(args), as: UTF8.self),
            signature: part["thoughtSignature"] as? String)
        } else if part["thought"] as? Bool != true { text += part["text"] as? String ?? "" }
      }
    case .localOpenAICompatible, .openRouter:
      let choice = (json["choices"] as? [[String: Any]])?.first
      let delta = choice?["delta"] as? [String: Any]
      if let reason = choice?["finish_reason"] as? String { stopReason = reason }
      text = delta?["content"] as? String ?? ""
      for chunk in delta?["tool_calls"] as? [[String: Any]] ?? [] {
        let index = chunk["index"] as? Int ?? 0
        let function = chunk["function"] as? [String: Any]
        calls[index, default: Call()].id += chunk["id"] as? String ?? ""
        calls[index, default: Call()].name += function?["name"] as? String ?? ""
        calls[index, default: Call()].arguments += function?["arguments"] as? String ?? ""
      }
    default: throw AIProviderError.invalidProfile
    }
    let safe = filter.push(text)
    if safe.isEmpty { return [] }
    hasText = true
    return [.textDelta(safe)]
  }

  mutating func finish(sawDone: Bool) throws -> [AIChatStreamEvent] {
    var events: [AIChatStreamEvent] = []
    let tail = filter.finish()
    if !tail.isEmpty { events.append(.textDelta(tail)) }
    guard calls.isEmpty || stopReason != nil || sawDone else { throw AIProviderError.invalidResponse }
    for index in calls.keys.sorted() {
      guard let call = calls[index], !call.id.isEmpty, !call.name.isEmpty else { throw AIProviderError.invalidResponse }
      let arguments = call.arguments.isEmpty ? "{}" : call.arguments
      guard (try? AIChatWireJSON.arguments(arguments)) != nil else { throw AIProviderError.invalidResponse }
      events.append(.toolCall(.init(id: call.id, name: call.name, argumentsJSON: arguments,
        geminiThoughtSignature: call.signature)))
    }
    guard hasText || !events.isEmpty else { throw AIProviderError.invalidResponse }
    events.append(.finished(stopReason: stopReason))
    return events
  }
}
