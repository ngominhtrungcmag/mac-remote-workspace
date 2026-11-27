import CryptoKit
import Foundation

public enum AIModality: String, Codable, Hashable, Sendable { case text, image }

public struct AIModelCapabilities: Equatable, Sendable {
  public let modalities: Set<AIModality>
  public let supportsToolUse: Bool
  public let contextWindow: Int?
  public let maxOutputTokens: Int?
  public var supportsImages: Bool { modalities.contains(.image) }

  public static func resolve(for profile: AIProviderProfile?) -> Self {
    if profile == nil || profile?.kind == .appleFoundationModels {
      return .init(modalities: [.text], supportsToolUse: true, contextWindow: 4096, maxOutputTokens: 1024)
    }
    if profile?.kind.isCLIAgent == true {
      return .init(modalities: [.text], supportsToolUse: false, contextWindow: nil, maxOutputTokens: nil)
    }
    let model = profile?.modelName?.lowercased().split(separator: "/").last.map(String.init) ?? ""
    func matches(_ families: [String]) -> Bool {
      families.contains { model == $0 || model.hasPrefix($0 + "-") || model.hasPrefix($0 + ":") }
    }
    let tools = matches(["gpt-4o", "gpt-4.1", "gpt-5", "o3", "o4", "claude-3", "claude-sonnet-4",
      "claude-opus-4", "claude-haiku-4", "gemini-1.5", "gemini-2", "gemini-2.0", "gemini-2.5",
      "gemini-3", "gemini-3.1", "qwen2.5vl", "qwen2.5-vl", "qwen3-vl", "qwen3vl"])
    let vision = tools || matches(["gemma3", "llava", "minicpm-v", "llama3.2-vision", "pixtral", "fastvlm", "ui-tars"])
    return .init(modalities: vision ? [.text, .image] : [.text], supportsToolUse: tools,
      contextWindow: nil, maxOutputTokens: nil)
  }
}

public struct AIImageAttachment: Identifiable, Equatable, Sendable {
  public let id: UUID
  public let data: Data
  public let mimeType: String
  public let width: Int
  public let height: Int
  public let sha256Hex: String
  public var byteCount: Int { data.count }
  public var base64Data: String { data.base64EncodedString() }
  public var dataURLString: String { "data:\(mimeType);base64,\(base64Data)" }

  public init(id: UUID = UUID(), data: Data, mimeType: String, width: Int, height: Int) {
    self.id = id
    self.data = data
    self.mimeType = mimeType
    self.width = width
    self.height = height
    self.sha256Hex = AICloudApprovalHasher.digest(data)
  }

  public init(encoded: RdpEncodedFrameImage) {
    self.init(data: encoded.data, mimeType: encoded.mimeType, width: encoded.width, height: encoded.height)
  }
}

public enum AIContextItem: Equatable, Sendable {
  case rdpScreen(summary: String, tableCount: Int, rowCount: Int, region: CGRect?,
                 hadRedactions: Bool, hadPIIMasking: Bool, wasTruncated: Bool)
  case clipboard(preview: String)
  case terminal(preview: String)
  case diagnostics(preview: String)

  var sourceAndText: (String, String) {
    switch self {
    case .rdpScreen(let summary, let tables, let rows, let region, let redacted, let masked, let truncated):
      return ("rdp-screen", """
        Tables: \(tables), rows: \(rows), crop: \(region.map { "\($0)" } ?? "full screen").
        Secrets redacted: \(redacted), best-effort text PII masked: \(masked), truncated: \(truncated).
        \(summary)
        """)
    case .clipboard(let preview): return ("clipboard", preview)
    case .terminal(let preview): return ("terminal", preview)
    case .diagnostics(let preview): return ("diagnostics", preview)
    }
  }
}

public struct AIToolUseBlock: Identifiable, Equatable, Sendable {
  public let id: String
  public let name: String
  public let argumentsJSON: String
  let geminiThoughtSignature: String?
  public init(id: String, name: String, argumentsJSON: String, geminiThoughtSignature: String? = nil) {
    self.id = id
    self.name = name
    self.argumentsJSON = argumentsJSON
    self.geminiThoughtSignature = geminiThoughtSignature
  }
}

public struct AIToolResultBlock: Identifiable, Equatable, Sendable {
  public let id: String
  public let toolUseID: String
  public let name: String
  public let content: String
  public let isError: Bool
  public let summary: String
  public init(id: String = UUID().uuidString, toolUseID: String, name: String, content: String,
              isError: Bool, summary: String) {
    self.id = id
    self.toolUseID = toolUseID
    self.name = name
    self.content = content
    self.isError = isError
    self.summary = summary
  }
}

public enum AIChatContentBlock: Equatable, Sendable {
  case text(String), attachment(AIContextItem), image(AIImageAttachment)
  case toolUse(AIToolUseBlock), toolResult(AIToolResultBlock)
}

public enum AIChatRole: String, Codable, Equatable, Sendable { case user, assistant }

public struct AIChatTurnWire: Identifiable, Equatable, Sendable {
  public let id: UUID
  public let role: AIChatRole
  public let blocks: [AIChatContentBlock]
  public init(id: UUID = UUID(), role: AIChatRole, blocks: [AIChatContentBlock]) {
    self.id = id
    self.role = role
    self.blocks = blocks
  }
}

public struct AIChatToolSpec: Equatable, Sendable {
  public let name: String
  public let description: String
  public let inputSchema: MCPJSONValue
  public init(name: String, description: String, inputSchema: MCPJSONValue) {
    self.name = name
    self.description = description
    self.inputSchema = inputSchema
  }

  func definition(schemaKey: String) throws -> [String: Any] {
    ["name": name, "description": description,
     schemaKey: try JSONSerialization.jsonObject(with: Data(inputSchema.compactText.utf8))]
  }
}

public enum AIChatStreamEvent: Equatable, Sendable {
  case textDelta(String), toolCall(AIToolUseBlock), finished(stopReason: String?)
}

public struct AIChatRequest: Equatable, Sendable {
  public let turns: [AIChatTurnWire]
  public let systemPrompt: String
  public let tools: [AIChatToolSpec]
  public let sessionID: String?
  public let maxOutputTokens: Int?
  public let rdpScreenDocument: RdpScreenDocument?
  public init(turns: [AIChatTurnWire], systemPrompt: String = AIPromptDefense.rdpScreenSystemInstruction,
              tools: [AIChatToolSpec] = [], sessionID: String? = nil, maxOutputTokens: Int? = nil,
              rdpScreenDocument: RdpScreenDocument? = nil) {
    self.turns = turns
    self.systemPrompt = systemPrompt
    self.tools = tools
    self.sessionID = sessionID
    self.maxOutputTokens = maxOutputTokens
    self.rdpScreenDocument = rdpScreenDocument
  }

  var images: [AIImageAttachment] {
    turns.flatMap(\.blocks).compactMap { if case .image(let image) = $0 { image } else { nil } }
  }

  func renderedText(_ text: String, source: String? = nil, cloud: Bool = false) -> String {
    let safe = cloud ? AIRedactionFilter.cloudPreview(text) : AIRedactionFilter.preview(text)
    guard let source else { return safe }
    return AIPromptDefense.wrapUntrustedContext(source: source, content: safe)
  }

  func text(for block: AIChatContentBlock, history: Bool, cloud: Bool = false) -> String? {
    switch block {
    case .text(let text): return renderedText(text, source: history ? "chat-history" : nil, cloud: cloud)
    case .attachment(let item):
      let (source, text) = item.sourceAndText
      return renderedText(text, source: source, cloud: cloud)
    case .toolResult(let result):
      return renderedText(result.content, source: "tool-result", cloud: cloud)
    default: return nil
    }
  }
}

public struct AICloudApprovedRequest: Equatable, Sendable {
  public let serializedPayloadSHA256: String
  public let imageSHA256s: [String]
  public let providerKind: AIProviderKind
  public let modelName: String
  public let sessionID: String?
  public let productionApproved: Bool

  public init(serializedPayloadSHA256: String, imageSHA256s: [String], providerKind: AIProviderKind,
              modelName: String, sessionID: String?, productionApproved: Bool) {
    self.serializedPayloadSHA256 = serializedPayloadSHA256
    self.imageSHA256s = imageSHA256s
    self.providerKind = providerKind
    self.modelName = modelName
    self.sessionID = sessionID
    self.productionApproved = productionApproved
  }

  public init(request: AIChatRequest, providerKind: AIProviderKind, modelName: String,
              productionApproved: Bool) throws {
    try self.init(serializedPayloadSHA256: AICloudApprovalHasher.canonicalDigest(request: request,
      providerKind: providerKind, modelName: modelName), imageSHA256s: AICloudApprovalHasher.imageDigests(in: request.turns),
      providerKind: providerKind, modelName: modelName, sessionID: request.sessionID,
      productionApproved: productionApproved)
  }
}

public enum AICloudApprovalHasher {
  public static func digest(_ data: Data) -> String {
    SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
  }

  public static func imageDigests(in turns: [AIChatTurnWire]) -> [String] {
    turns.flatMap(\.blocks).compactMap {
      if case .image(let image) = $0 { return image.sha256Hex }
      return nil
    }
  }

  public static func canonicalDigest(request: AIChatRequest, providerKind: AIProviderKind,
                                     modelName: String) throws -> String {
    try digest(serializedPayload(request: request, providerKind: providerKind, modelName: modelName))
  }

  /// Canonical outbound payload shared by preview and the cloud send boundary.
  public static func serializedPayload(request: AIChatRequest, providerKind: AIProviderKind,
                                       modelName: String) throws -> Data {
    guard providerKind.isCloud else { throw AIProviderError.invalidProfile }
    if providerKind.isCLIAgent {
      let prompt = try renderedCLIPrompt(request: request)
      let body = try AIChatWireJSON.encode(["prompt": prompt, "model": modelName])
      guard body.count <= 65536 else { throw AIProviderError.invalidInput }
      return body
    }
    let body = try AIChatWireJSON.encode(AIChatWireJSON.cloud(request, kind: providerKind, model: modelName))
    try AIChatWireJSON.cap(body, request: request)
    return body
  }

  public static func renderedCLIPrompt(request: AIChatRequest) throws -> String {
    guard request.images.isEmpty else { throw AIProviderError.visionUnsupported }
    guard request.tools.isEmpty else { throw AIProviderError.invalidInput }
    let turns = request.turns.enumerated().flatMap { index, turn in
      turn.blocks.compactMap {
        request.text(for: $0, history: index < request.turns.count - 1 || turn.role == .assistant, cloud: true)
      }
    }
    return ([AIRedactionFilter.cloudPreview(request.systemPrompt)] + turns).joined(separator: "\n")
  }

  public static func canonicalDigest(turns: [AIChatTurnWire], systemPrompt: String,
                                     tools: [AIChatToolSpec]) throws -> String {
    let request = AIChatRequest(turns: turns, systemPrompt: systemPrompt, tools: tools)
    return try digest(AIChatWireJSON.encode(AIChatWireJSON.openAIChat(request, model: "", cloud: true)))
  }
}

public enum AISlashCommand: String, CaseIterable, Identifiable, Sendable {
  case screen, table, count, explain, powershell, help
  public var id: String { rawValue }

  public static func parse(_ text: String) -> (command: Self, body: String)? {
    let words = text.split(maxSplits: 1, whereSeparator: \.isWhitespace)
    guard let first = words.first, first.hasPrefix("/"),
          let command = Self(rawValue: first.dropFirst().lowercased()) else { return nil }
    return (command, words.count == 2 ? String(words[1]) : "")
  }

  public static func match(prefix: String) -> [Self] {
    let term = prefix.hasPrefix("/") ? String(prefix.dropFirst()) : prefix
    return allCases.filter { $0.rawValue.hasPrefix(term.lowercased()) }
  }
}

enum AIChatWireJSON {
  static func encode(_ json: [String: Any]) throws -> Data {
    try JSONSerialization.data(withJSONObject: json, options: [.sortedKeys, .withoutEscapingSlashes])
  }

  static func arguments(_ json: String) throws -> [String: Any] {
    guard let value = try JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any],
          try MCPJSONValue.parse(Data(json.utf8)).value.objectValue != nil else {
      throw AIProviderError.invalidInput
    }
    return value
  }

  static func validate(_ request: AIChatRequest, profile: AIProviderProfile) throws {
    let capabilities = AIModelCapabilities.resolve(for: profile)
    if !request.images.isEmpty, !capabilities.supportsImages { throw AIProviderError.visionUnsupported }
    guard request.tools.isEmpty || capabilities.supportsToolUse,
          request.maxOutputTokens.map({ $0 > 0 }) ?? true,
          request.images.allSatisfy({ ["image/png", "image/jpeg"].contains($0.mimeType) && !$0.data.isEmpty
            && $0.byteCount <= RdpFrameImageEncoder.maxEncodedBytes && $0.width > 0 && $0.height > 0 }),
          request.images.reduce(0, { $0 + $1.byteCount }) <= 3 * 1024 * 1024 else {
      throw AIProviderError.invalidInput
    }
  }

  static func cap(_ body: Data, request: AIChatRequest) throws {
    guard body.count <= (request.images.isEmpty ? 65_536 : 4 * 1024 * 1024) else {
      throw AIProviderError.invalidInput
    }
  }

  static func openAIChat(_ request: AIChatRequest, model: String, cloud: Bool) throws -> [String: Any] {
    var messages: [[String: Any]] = [["role": "system", "content": request.renderedText(request.systemPrompt, cloud: cloud)]]
    for (index, turn) in request.turns.enumerated() {
      var content: [[String: Any]] = []
      var calls: [[String: Any]] = []
      func flush() {
        guard !content.isEmpty || !calls.isEmpty else { return }
        var message: [String: Any] = ["role": turn.role.rawValue]
        if !content.isEmpty {
          if content.allSatisfy({ $0["type"] as? String == "text" }) {
            message["content"] = content.compactMap { $0["text"] as? String }.joined(separator: "\n")
          } else { message["content"] = content }
        }
        if !calls.isEmpty { message["tool_calls"] = calls }
        messages.append(message)
        content.removeAll()
        calls.removeAll()
      }
      for block in turn.blocks {
        let text = request.text(for: block, history: index < request.turns.count - 1 || turn.role == .assistant, cloud: cloud)
        switch block {
        case .image(let image):
          content.append(["type": "image_url", "image_url": ["url": image.dataURLString]])
        case .toolUse(let call):
          let args = request.renderedText(call.argumentsJSON, cloud: cloud)
          _ = try arguments(args)
          calls.append(["id": call.id, "type": "function", "function": ["name": call.name, "arguments": args]])
        case .toolResult(let result):
          flush()
          messages.append(["role": "tool", "tool_call_id": result.toolUseID, "content": text ?? ""])
        default:
          if let text { content.append(["type": "text", "text": text]) }
        }
      }
      flush()
    }
    var body: [String: Any] = ["model": model, "stream": true, "messages": messages]
    if let max = request.maxOutputTokens { body["max_tokens"] = max }
    if !request.tools.isEmpty {
      body["tools"] = try request.tools.map { ["type": "function", "function": try $0.definition(schemaKey: "parameters")] }
    }
    return body
  }

  static func cloud(_ request: AIChatRequest, kind: AIProviderKind, model: String) throws -> [String: Any] {
    if kind == .openRouter { return try openAIChat(request, model: model, cloud: true) }
    let openAI = kind == .openAI
    let anthropic = kind == .anthropic
    var messages: [[String: Any]] = []
    for (index, turn) in request.turns.enumerated() {
      var content: [[String: Any]] = []
      func flush() {
        guard !content.isEmpty else { return }
        let role = !openAI && !anthropic && turn.role == .assistant ? "model" : turn.role.rawValue
        messages.append(["role": role, openAI || anthropic ? "content" : "parts": content])
        content.removeAll()
      }
      for block in turn.blocks {
        let text = request.text(for: block, history: index < request.turns.count - 1 || turn.role == .assistant, cloud: true)
        switch block {
        case .image(let image):
          if openAI {
            content.append(["type": "input_image", "image_url": image.dataURLString, "detail": "auto"])
          } else if anthropic {
            content.append(["type": "image", "source": ["type": "base64", "media_type": image.mimeType, "data": image.base64Data]])
          } else {
            content.append(["inline_data": ["mime_type": image.mimeType, "data": image.base64Data]])
          }
        case .toolUse(let call):
          let raw = request.renderedText(call.argumentsJSON, cloud: true)
          let args = try arguments(raw)
          if openAI {
            flush()
            messages.append(["type": "function_call", "call_id": call.id, "name": call.name, "arguments": raw])
          } else if anthropic {
            content.append(["type": "tool_use", "id": call.id, "name": call.name, "input": args])
          } else {
            var function: [String: Any] = ["name": call.name, "args": args]
            if !call.id.hasPrefix("mrw-gemini-") { function["id"] = call.id }
            var part: [String: Any] = ["functionCall": function]
            if let signature = call.geminiThoughtSignature { part["thoughtSignature"] = signature }
            content.append(part)
          }
        case .toolResult(let result):
          if openAI {
            flush()
            messages.append(["type": "function_call_output", "call_id": result.toolUseID, "output": text ?? ""])
          } else if anthropic {
            content.append(["type": "tool_result", "tool_use_id": result.toolUseID, "content": text ?? "", "is_error": result.isError])
          } else {
            var response: [String: Any] = ["name": result.name, "response": ["content": text ?? "", "isError": result.isError]]
            if !result.toolUseID.hasPrefix("mrw-gemini-") { response["id"] = result.toolUseID }
            content.append(["functionResponse": response])
          }
        default:
          if let text {
            if openAI {
              content.append(["type": "input_text", "text": text])
            } else if anthropic {
              content.append(["type": "text", "text": text])
            } else { content.append(["text": text]) }
          }
        }
      }
      flush()
    }
    let systemPrompt = request.renderedText(request.systemPrompt, cloud: true)
    var body: [String: Any]
    if openAI {
      body = ["model": model, "store": false, "stream": true, "instructions": systemPrompt, "input": messages]
      if let max = request.maxOutputTokens { body["max_output_tokens"] = max }
    } else if anthropic {
      body = ["model": model, "max_tokens": request.maxOutputTokens ?? 2048, "stream": true,
              "system": systemPrompt, "messages": messages]
    } else {
      body = ["systemInstruction": ["parts": [["text": systemPrompt]]], "contents": messages]
      if let max = request.maxOutputTokens { body["generationConfig"] = ["maxOutputTokens": max] }
    }
    if !request.tools.isEmpty {
      let definitions = try request.tools.map { try $0.definition(schemaKey: anthropic ? "input_schema" : "parameters") }
      if openAI {
        body["tools"] = definitions.map { $0.merging(["type": "function"]) { old, _ in old } }
      } else if anthropic {
        body["tools"] = definitions
      } else {
        body["tools"] = [["functionDeclarations": definitions]]
      }
    }
    return body
  }
}
