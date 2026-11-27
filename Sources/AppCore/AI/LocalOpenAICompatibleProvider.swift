import Foundation

public struct LocalOpenAICompatibleProvider: AIProviderService {
  public let endpoint: URL
  public let model: String
  var protocolClasses: [AnyClass] = []

  /// endpoint is the server's OpenAI API base URL, for example http://localhost:11434/v1.
  public init(endpoint: URL, model: String) throws {
    try Self.validateEndpoint(endpoint)
    guard !model.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, model.utf8.count <= 256,
          model.rangeOfCharacter(from: .controlCharacters) == nil else { throw AIProviderError.invalidInput }
    self.endpoint = endpoint
    self.model = model
  }

  public static func validateEndpoint(_ url: URL) throws {
    guard let parts = URLComponents(url: url, resolvingAgainstBaseURL: false),
          parts.scheme == "http", let host = parts.host?.lowercased(),
          ["127.0.0.1", "localhost"].contains(host),
          parts.user == nil, parts.password == nil, parts.query == nil, parts.fragment == nil,
          parts.port.map({ (1...65535).contains($0) }) ?? true else { throw AIProviderError.invalidEndpoint }
  }

  static func sessionConfiguration() -> URLSessionConfiguration {
    let configuration = URLSessionConfiguration.ephemeral
    configuration.urlCache = nil
    configuration.requestCachePolicy = .reloadIgnoringLocalCacheData
    configuration.httpCookieStorage = nil
    configuration.httpShouldSetCookies = false
    configuration.urlCredentialStorage = nil
    configuration.connectionProxyDictionary = [:]
    configuration.timeoutIntervalForRequest = 30
    configuration.timeoutIntervalForResource = 60
    return configuration
  }

  // No redirect is needed by either local server; rejecting all avoids forwarding payloads.
  static func allowsRedirect(to url: URL) -> Bool { false }

  private final class PrivacyDelegate: NSObject, URLSessionTaskDelegate, URLSessionDataDelegate, Sendable {
    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest, completionHandler: @escaping @Sendable (URLRequest?) -> Void) {
      if let url = request.url, LocalOpenAICompatibleProvider.allowsRedirect(to: url) {
        completionHandler(request)
      } else {
        completionHandler(nil)
      }
    }
    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, willCacheResponse proposedResponse: CachedURLResponse,
                    completionHandler: @escaping @Sendable (CachedURLResponse?) -> Void) {
      completionHandler(nil)
    }
  }

  private func draftRequest(prompt: String, streaming: Bool) throws -> URLRequest {
    guard !prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, prompt.utf8.count <= 65536 else {
      throw AIProviderError.invalidInput
    }
    var request = try chatHTTPRequest()
    request.httpBody = try JSONSerialization.data(withJSONObject: [
      "model": model, "stream": streaming,
      "messages": [["role": "system", "content": AIPromptDefense.systemGuardrailInstruction], ["role": "user", "content": AIRedactionFilter.preview(prompt)]],
    ])
    return request
  }

  private func chatHTTPRequest() throws -> URLRequest {
    // Pin localhost to the literal IPv4 loopback, avoiding resolver and proxy changes.
    var parts = URLComponents(url: endpoint, resolvingAgainstBaseURL: false)!
    parts.host = "127.0.0.1"
    guard let baseURL = parts.url else { throw AIProviderError.invalidEndpoint }
    let url = baseURL.appendingPathComponent("chat/completions")
    try Self.validateEndpoint(url)
    var request = URLRequest(url: url)
    request.httpMethod = "POST"
    request.setValue("application/json", forHTTPHeaderField: "Content-Type")
    request.setValue("no-store", forHTTPHeaderField: "Cache-Control")
    return request
  }

  public func streamChat(request: AIChatRequest) -> AsyncThrowingStream<AIChatStreamEvent, Error> {
    do {
      try AIChatWireJSON.validate(request,
        profile: AIProviderProfile(name: model, kind: .localOpenAICompatible, modelName: model))
      let body = try AIChatWireJSON.encode(AIChatWireJSON.openAIChat(request, model: model, cloud: false))
      try AIChatWireJSON.cap(body, request: request)
      var outbound = try chatHTTPRequest()
      outbound.httpBody = body
      return AIProviderHTTP.streamChat(request: outbound, session: session(), kind: .localOpenAICompatible)
    } catch { return .failure(error) }
  }

  private func session() -> URLSession {
    let configuration = Self.sessionConfiguration()
    if !protocolClasses.isEmpty { configuration.protocolClasses = protocolClasses }
    return URLSession(configuration: configuration, delegate: PrivacyDelegate(), delegateQueue: nil)
  }

  public func streamDraft(prompt: String) -> AsyncThrowingStream<String, Error> {
    do {
      return AIProviderHTTP.stream(request: try draftRequest(prompt: prompt, streaming: true), session: session()) { data in
        guard let json = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
              json["error"] == nil else {
          throw AIProviderError.invalidResponse
        }
        let choice = (json["choices"] as? [[String: Any]])?.first
        return (choice?["delta"] as? [String: Any])?["content"] as? String ?? ""
      }
    } catch { return AsyncThrowingStream { $0.finish(throwing: error) } }
  }

  private func modelsRequest() throws -> URLRequest {
    var parts = URLComponents(url: endpoint, resolvingAgainstBaseURL: false)!
    parts.host = "127.0.0.1"
    guard let base = parts.url else { throw AIProviderError.invalidEndpoint }
    let url = base.appendingPathComponent("models")
    try Self.validateEndpoint(url)
    var request = URLRequest(url: url)
    request.httpMethod = "GET"
    request.setValue("no-store", forHTTPHeaderField: "Cache-Control")
    return request
  }

  public func testConnection() async throws -> AIProviderConnectionCheckResult {
    try await AIProviderHTTP.check(request: modelsRequest(), session: session())
  }

  public func fetchModels() async throws -> [String] {
    struct Response: Decodable {
      struct Model: Decodable { let id: String }
      let data: [Model]
    }

    let session = session()
    defer { session.invalidateAndCancel() }
    do {
      let (bytes, response) = try await session.bytes(for: modelsRequest())
      try AIProviderHTTP.validate(response)
      var data = Data()
      for try await byte in bytes {
        try Task.checkCancellation()
        guard data.count < 1024 * 1024 else { throw AIProviderError.responseTooLarge }
        data.append(byte)
      }
      guard let models = try? JSONDecoder().decode(Response.self, from: data) else {
        throw AIProviderError.invalidResponse
      }
      return models.data.map(\.id)
    } catch { throw AIProviderHTTP.safeError(error) }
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
      struct Response: Decodable {
        struct Choice: Decodable { struct Message: Decodable { let content: String }; let message: Message }
        let choices: [Choice]
      }
      guard let draft = try JSONDecoder().decode(Response.self, from: data).choices.first?.message.content,
            !draft.isEmpty else { throw AIProviderError.invalidResponse }
      return draft
    } catch is CancellationError { throw CancellationError() }
    catch let error as AIProviderError { throw error }
    catch {
      if Task.isCancelled { throw CancellationError() }
      throw AIProviderError.requestFailed
    }
  }
}
