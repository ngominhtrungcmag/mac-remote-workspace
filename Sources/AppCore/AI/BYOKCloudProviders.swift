import Foundation

/// Draft-only adapters. The confirmed payload and responses remain in memory (US-028, SEC-T02/07).
public struct BYOKCloudProvider: AIProviderService {
  public let profile: AIProviderProfile
  private let credentialReference: KeychainCredentialReference
  private let credentialStore: any CredentialSecretStore
  private let policy: AIEnvironmentPolicy
  private let confirmedPayload: String?
  private let approvedChatRequest: AICloudApprovedRequest?
  // Internal injection preserves the production configuration while allowing network-free tests.
  var protocolClasses: [AnyClass] = []

  public init(profile: AIProviderProfile, credential: CredentialRefRecord,
              credentialStore: any CredentialSecretStore = KeychainCredentialStore(),
              policy: AIEnvironmentPolicy, confirmedPayload: String) throws {
    try self.init(profile: profile, credential: credential, credentialStore: credentialStore,
      policy: policy, confirmedPayload: AIRedactionFilter.cloudPreview(confirmedPayload), approvedChatRequest: nil)
  }

  public init(profile: AIProviderProfile, credential: CredentialRefRecord,
              credentialStore: any CredentialSecretStore = KeychainCredentialStore(),
              policy: AIEnvironmentPolicy, approvedChatRequest: AICloudApprovedRequest?) throws {
    try self.init(profile: profile, credential: credential, credentialStore: credentialStore,
      policy: policy, confirmedPayload: nil, approvedChatRequest: approvedChatRequest)
  }

  private init(profile: AIProviderProfile, credential: CredentialRefRecord,
               credentialStore: any CredentialSecretStore, policy: AIEnvironmentPolicy,
               confirmedPayload: String?, approvedChatRequest: AICloudApprovedRequest?) throws {
    try Self.validateProfile(profile)
    guard profile.isEnabled, credential.id == profile.credentialRefID,
          let reference = KeychainCredentialReference.decode(credential.keychainItemID) else {
      throw AIProviderError.invalidProfile
    }
    self.profile = profile
    self.credentialReference = reference
    self.credentialStore = credentialStore
    self.policy = policy
    self.confirmedPayload = confirmedPayload
    self.approvedChatRequest = approvedChatRequest
  }

  public static func validateProfile(_ profile: AIProviderProfile) throws {
    guard profile.kind.isAPIKeyCloud, profile.cliExecutablePath == nil, let model = profile.modelName,
          !model.isEmpty, model.utf8.count <= 256,
          model.unicodeScalars.allSatisfy({ CharacterSet(charactersIn: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-._:/").contains($0) }),
          let ref = profile.credentialRefID, !ref.isEmpty,
          ref.utf8.count <= 256, ref.rangeOfCharacter(from: .controlCharacters) == nil,
          profile.endpointURL == nil || profile.endpointURL == endpoint(kind: profile.kind, model: model) else {
      throw AIProviderError.invalidProfile
    }
    if profile.kind == .googleGemini && model.contains("/") { throw AIProviderError.invalidProfile }
  }

  static func endpoint(kind: AIProviderKind, model: String) -> URL? {
    switch kind {
    case .openAI: URL(string: "https://api.openai.com/v1/responses")
    case .anthropic: URL(string: "https://api.anthropic.com/v1/messages")
    case .googleGemini: URL(string: "https://generativelanguage.googleapis.com/v1beta/models/\(model):generateContent")
    case .openRouter: URL(string: "https://openrouter.ai/api/v1/chat/completions")
    default: nil
    }
  }

  static func sessionConfiguration() -> URLSessionConfiguration {
    LocalOpenAICompatibleProvider.sessionConfiguration()
  }

  final class PrivacyDelegate: NSObject, URLSessionTaskDelegate, URLSessionDataDelegate, Sendable {
    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest, completionHandler: @escaping @Sendable (URLRequest?) -> Void) {
      completionHandler(nil)
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, willCacheResponse proposedResponse: CachedURLResponse,
                    completionHandler: @escaping @Sendable (CachedURLResponse?) -> Void) {
      completionHandler(nil)
    }
  }

  private func draftRequest(prompt: String, streaming: Bool) throws -> URLRequest {
    try policy.validate(providerKind: profile.kind)
    guard !prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, prompt.utf8.count <= 65536 else {
      throw AIProviderError.invalidInput
    }
    let payload = AIRedactionFilter.cloudPreview(prompt)
    guard payload == confirmedPayload else { throw AIEnvironmentPolicy.Rejection.payloadPreviewRequired }
    try Task.checkCancellation()
    let model = profile.modelName!
    var request = URLRequest(url: (streaming ? Self.streamingEndpoint(kind: profile.kind, model: model) : Self.endpoint(kind: profile.kind, model: model))!)
    request.httpMethod = "POST"
    request.setValue("application/json", forHTTPHeaderField: "Content-Type")
    request.setValue("no-store", forHTTPHeaderField: "Cache-Control")
    try Self.authenticate(&request, kind: profile.kind, reference: credentialReference, store: credentialStore)
    let body: [String: Any]
    switch profile.kind {
    case .openAI:
      body = ["model": model, "input": payload, "instructions": AIPromptDefense.systemGuardrailInstruction, "store": false, "stream": streaming]
    case .anthropic:
      body = ["model": model, "max_tokens": 2048, "system": AIPromptDefense.systemGuardrailInstruction, "stream": streaming,
              "messages": [["role": "user", "content": payload]]]
    case .googleGemini:
      body = ["systemInstruction": ["parts": [["text": AIPromptDefense.systemGuardrailInstruction]]], "contents": [["role": "user", "parts": [["text": payload]]]]]
    case .openRouter:
      body = ["model": model, "stream": streaming, "messages": [["role": "system", "content": AIPromptDefense.systemGuardrailInstruction], ["role": "user", "content": payload]]]
    default: throw AIProviderError.invalidProfile
    }
    request.httpBody = try JSONSerialization.data(withJSONObject: body)
    return request
  }

  public func streamChat(request: AIChatRequest) -> AsyncThrowingStream<AIChatStreamEvent, Error> {
    do {
      try policy.validate(providerKind: profile.kind)
      guard let approval = approvedChatRequest else { throw AIProviderError.cloudApprovalRequired }
      guard let model = profile.modelName,
            approval.providerKind == profile.kind, approval.modelName == model,
            approval.sessionID == request.sessionID, !policy.isProduction || approval.productionApproved else {
        throw AIEnvironmentPolicy.Rejection.payloadPreviewRequired
      }
      try AIChatWireJSON.validate(request, profile: profile)
      let body = try AICloudApprovalHasher.serializedPayload(request: request, providerKind: profile.kind, modelName: model)
      guard approval.serializedPayloadSHA256 == AICloudApprovalHasher.digest(body),
            approval.imageSHA256s == AICloudApprovalHasher.imageDigests(in: request.turns) else {
        throw AIEnvironmentPolicy.Rejection.payloadPreviewRequired
      }
      try Task.checkCancellation()
      guard let endpoint = Self.streamingEndpoint(kind: profile.kind, model: model) else {
        throw AIProviderError.invalidProfile
      }
      var outbound = URLRequest(url: endpoint)
      outbound.httpMethod = "POST"
      outbound.setValue("application/json", forHTTPHeaderField: "Content-Type")
      outbound.setValue("no-store", forHTTPHeaderField: "Cache-Control")
      outbound.httpBody = body
      try Self.authenticate(&outbound, kind: profile.kind, reference: credentialReference, store: credentialStore)
      return AIProviderHTTP.streamChat(request: outbound, session: session(), kind: profile.kind)
    } catch { return .failure(error) }
  }

  private func session() -> URLSession {
    let configuration = Self.sessionConfiguration()
    if !protocolClasses.isEmpty { configuration.protocolClasses = protocolClasses }
    return URLSession(configuration: configuration, delegate: PrivacyDelegate(), delegateQueue: nil)
  }

  public func generateDraft(prompt: String) async throws -> String {
    let request = try draftRequest(prompt: prompt, streaming: false)
    let session = session()
    defer { session.invalidateAndCancel() }
    do {
      let (bytes, response) = try await session.bytes(for: request)
      guard let response = response as? HTTPURLResponse, (200...299).contains(response.statusCode) else {
        throw AIProviderError.requestFailed
      }
      var data = Data()
      for try await byte in bytes {
        guard data.count < 1024 * 1024 else { throw AIProviderError.responseTooLarge }
        data.append(byte)
      }
      return try Self.parse(data, kind: profile.kind)
    } catch is CancellationError { throw CancellationError() }
    catch let error as AIProviderError { throw error }
    catch {
      if Task.isCancelled { throw CancellationError() }
      throw AIProviderError.requestFailed
    }
  }

  static func streamingEndpoint(kind: AIProviderKind, model: String) -> URL? {
    if kind == .googleGemini {
      return URL(string: "https://generativelanguage.googleapis.com/v1beta/models/\(model):streamGenerateContent?alt=sse")
    }
    return endpoint(kind: kind, model: model)
  }

  static func modelsEndpoint(kind: AIProviderKind) -> URL? {
    switch kind {
    case .openAI: URL(string: "https://api.openai.com/v1/models")
    case .anthropic: URL(string: "https://api.anthropic.com/v1/models")
    case .googleGemini: URL(string: "https://generativelanguage.googleapis.com/v1beta/models")
    case .openRouter: URL(string: "https://openrouter.ai/api/v1/models")
    default: nil
    }
  }

  private static func authenticate(_ request: inout URLRequest, kind: AIProviderKind,
                                   reference: KeychainCredentialReference, store: any CredentialSecretStore) throws {
    let secret = try store.read(reference)
    guard let key = secret.withBytes({ String(bytes: $0, encoding: .utf8) }) ?? nil,
          !key.isEmpty, key.utf8.count <= 4096,
          key.unicodeScalars.allSatisfy({ (33...126).contains($0.value) }) else {
      throw CredentialStoreError.invalidSecret
    }
    switch kind {
    case .openAI, .openRouter: request.setValue("Bearer \(key)", forHTTPHeaderField: "Authorization")
    case .anthropic:
      request.setValue(key, forHTTPHeaderField: "x-api-key")
      request.setValue("2023-06-01", forHTTPHeaderField: "anthropic-version")
    case .googleGemini: request.setValue(key, forHTTPHeaderField: "x-goog-api-key")
    default: throw AIProviderError.invalidProfile
    }
  }

  public func testConnection() async throws -> AIProviderConnectionCheckResult {
    guard let url = Self.modelsEndpoint(kind: profile.kind) else { throw AIProviderError.invalidProfile }
    var request = URLRequest(url: url)
    request.httpMethod = "GET"
    request.setValue("no-store", forHTTPHeaderField: "Cache-Control")
    try Self.authenticate(&request, kind: profile.kind, reference: credentialReference, store: credentialStore)
    return try await AIProviderHTTP.check(request: request, session: session())
  }

  public static func testConnection(profile: AIProviderProfile, credential: CredentialRefRecord,
                                   credentialStore: any CredentialSecretStore = KeychainCredentialStore(),
                                   protocolClasses: [AnyClass] = []) async throws -> AIProviderConnectionCheckResult {
    var provider = try BYOKCloudProvider(profile: profile, credential: credential,
      credentialStore: credentialStore, policy: AIEnvironmentPolicy(), confirmedPayload: "")
    provider.protocolClasses = protocolClasses
    return try await provider.testConnection()
  }

  public func streamDraft(prompt: String) -> AsyncThrowingStream<String, Error> {
    do {
      let request = try draftRequest(prompt: prompt, streaming: true)
      let kind = profile.kind
      return AIProviderHTTP.stream(request: request, session: session()) { data in
        guard let json = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
              json["error"] == nil else { throw AIProviderError.invalidResponse }
        switch kind {
        case .openAI:
          if ["response.failed", "response.incomplete", "error"].contains(json["type"] as? String ?? "") {
            throw AIProviderError.invalidResponse
          }
          guard json["type"] as? String == "response.output_text.delta" else { return "" }
          return json["delta"] as? String ?? ""
        case .anthropic:
          guard json["type"] as? String == "content_block_delta",
                let delta = json["delta"] as? [String: Any], delta["type"] as? String == "text_delta" else { return "" }
          return delta["text"] as? String ?? ""
        case .googleGemini:
          let candidate = (json["candidates"] as? [[String: Any]])?.first
          let content = candidate?["content"] as? [String: Any]
          return (content?["parts"] as? [[String: Any]] ?? []).filter { $0["thought"] as? Bool != true }
            .compactMap { $0["text"] as? String }.joined()
        case .openRouter:
          let choice = (json["choices"] as? [[String: Any]])?.first
          return (choice?["delta"] as? [String: Any])?["content"] as? String ?? ""
        default: throw AIProviderError.invalidProfile
        }
      }
    } catch { return AsyncThrowingStream { $0.finish(throwing: error) } }
  }

  private static func parse(_ data: Data, kind: AIProviderKind) throws -> String {
    guard let json = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] else {
      throw AIProviderError.invalidResponse
    }
    let texts: [String]
    switch kind {
    case .openAI:
      texts = (json["output"] as? [[String: Any]] ?? []).filter { $0["type"] as? String == "message" }
        .flatMap { $0["content"] as? [[String: Any]] ?? [] }
        .filter { $0["type"] as? String == "output_text" }.compactMap { $0["text"] as? String }
    case .anthropic:
      texts = (json["content"] as? [[String: Any]] ?? []).filter { $0["type"] as? String == "text" }
        .compactMap { $0["text"] as? String }
    case .googleGemini:
      let first = (json["candidates"] as? [[String: Any]])?.first
      let content = first?["content"] as? [String: Any]
      texts = (content?["parts"] as? [[String: Any]] ?? []).filter { $0["thought"] as? Bool != true }
        .compactMap { $0["text"] as? String }
    case .openRouter:
      let first = (json["choices"] as? [[String: Any]])?.first
      let message = first?["message"] as? [String: Any]
      texts = (message?["content"] as? String).map { [$0] } ?? []
    default: throw AIProviderError.invalidProfile
    }
    let text = texts.joined(separator: "\n")
    guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { throw AIProviderError.invalidResponse }
    return text
  }
}
