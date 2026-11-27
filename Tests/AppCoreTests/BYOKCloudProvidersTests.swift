import XCTest
import SQLite3
@testable import AppCore

final class BYOKCloudProvidersTests: XCTestCase {
  private let credential = CredentialRefRecord(id: "cloud-key", label: "Cloud", kind: .password,
    keychainItemID: "test.service/cloud-account")

  func testCLIAgentsAreCloudButCannotUseBYOKCredentials() throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: directory) }
    let url = directory.appendingPathComponent("metadata.sqlite")
    let inventory = try SQLiteHostRepository(databaseURL: url)
    defer { try? inventory.close() }
    let repository = try AIProviderSettingsRepository(databaseURL: url)

    for kind in [AIProviderKind.claudeAgent, .codexCLI] {
      XCTAssertTrue(kind.isCloud)
      XCTAssertFalse(kind.isAPIKeyCloud)
      let profile = AIProviderProfile(name: kind.rawValue, kind: kind)
      try repository.saveProfile(profile)
      XCTAssertThrowsError(try repository.registerCloudProfile(profile))
      XCTAssertThrowsError(try BYOKCloudProvider.validateProfile(
        .init(name: kind.rawValue, kind: kind, modelName: "model", credentialRefID: credential.id)))
    }
    XCTAssertEqual(try repository.listProfiles().count, 2)
    XCTAssertTrue(try repository.listCloudProfiles().isEmpty)
  }

  private func provider(_ kind: AIProviderKind, prompt: String = "Explain password=CANARY",
                        policy: AIEnvironmentPolicy = AIEnvironmentPolicy(),
                        store: CloudSecretStore = CloudSecretStore(),
                        confirmedPayload: String? = nil) throws -> BYOKCloudProvider {
    let profile = AIProviderProfile(name: "Cloud", kind: kind, modelName: "test-model", credentialRefID: credential.id)
    var provider = try BYOKCloudProvider(profile: profile, credential: credential, credentialStore: store,
      policy: policy, confirmedPayload: confirmedPayload ?? AIRedactionFilter.preview(prompt))
    provider.protocolClasses = [CloudURLProtocol.self]
    return provider
  }

  func testAllProviderPayloadsHeadersAndResponses() async throws {
    for kind in AIProviderKind.cloudProviders {
      CloudURLProtocol.state.set { request in
        XCTAssertEqual(request.httpMethod, "POST")
        XCTAssertEqual(request.url?.scheme, "https")
        XCTAssertNil(request.url?.query)
        let data = Self.body(request)
        let body = try JSONSerialization.jsonObject(with: data) as! [String: Any]
        XCTAssertFalse(String(data: data, encoding: .utf8)!.contains("CANARY"))
        switch kind {
        case .openAI:
          XCTAssertEqual(request.url?.path, "/v1/responses")
          XCTAssertEqual(request.value(forHTTPHeaderField: "Authorization"), "Bearer TEST_KEY")
          XCTAssertEqual(body["input"] as? String, "Explain password=[REDACTED]")
          XCTAssertEqual(body["store"] as? Bool, false)
          return (200, #"{"output":[{"type":"message","content":[{"type":"output_text","text":"draft"}]}]}"#)
        case .anthropic:
          XCTAssertEqual(request.url?.path, "/v1/messages")
          XCTAssertEqual(request.value(forHTTPHeaderField: "x-api-key"), "TEST_KEY")
          XCTAssertEqual(request.value(forHTTPHeaderField: "anthropic-version"), "2023-06-01")
          XCTAssertEqual((body["messages"] as? [[String: String]])?.first?["content"], "Explain password=[REDACTED]")
          return (200, #"{"content":[{"type":"thinking","thinking":"hidden"},{"type":"text","text":"draft"}]}"#)
        case .googleGemini:
          XCTAssertEqual(request.url?.path, "/v1beta/models/test-model:generateContent")
          XCTAssertEqual(request.value(forHTTPHeaderField: "x-goog-api-key"), "TEST_KEY")
          let content = (body["contents"] as? [[String: Any]])?.first
          XCTAssertEqual((content?["parts"] as? [[String: String]])?.first?["text"], "Explain password=[REDACTED]")
          return (200, #"{"candidates":[{"content":{"parts":[{"thought":true,"text":"hidden"},{"text":"draft"}]}}]}"#)
        case .openRouter:
          XCTAssertEqual(request.url?.path, "/api/v1/chat/completions")
          XCTAssertEqual(request.value(forHTTPHeaderField: "Authorization"), "Bearer TEST_KEY")
          XCTAssertEqual((body["messages"] as? [[String: String]])?.first?["content"], AIPromptDefense.systemGuardrailInstruction)
          XCTAssertEqual((body["messages"] as? [[String: String]])?.last?["content"], "Explain password=[REDACTED]")
          return (200, #"{"choices":[{"message":{"content":"draft"}}]}"#)
        default: throw AIProviderError.invalidProfile
        }
      }
      let result = try await provider(kind).generateDraft(prompt: "Explain password=CANARY")
      XCTAssertEqual(result, "draft")
    }
  }

  func testSerializedRequestOmitsCredentialCanaries() async throws {
    let canaries = ["dXNlcjpmaXh0dXJl", "PEM_BODY_FIXTURE", "sk-fakeOutboundFixture123", "DB_VALUE_FIXTURE",
                    "CLIENT_SECRET_BODY_FIXTURE", "ACCESS_TOKEN_BODY_FIXTURE",
                    "KUBE_YAML_FIRST_FIXTURE", "KUBE_YAML_REVERSE_FIXTURE", "KUBE_JSON_FIXTURE",
                    "KUBE_INLINE_FIXTURE", "KUBE_LOG_FIXTURE", "KUBE_MULTILINE_FIXTURE"]
    let prompt = #"""
    Explain this config:
    {
      "auths": {
        "example.org": {"\u0061uth":["\#(canaries[0])"],
          "clientSecret":"\#(canaries[4])","accessToken":"\#(canaries[5])"}
      }
    }
    -----BEGIN PRIVATE KEY-----
    \#(canaries[1])
    -----END PRIVATE KEY-----
    \#(canaries[2])
    DB_PASSWORD=\#(canaries[3])
    exec:
      env:
      - name: OIDC_CLIENT_SECRET
        value: \#(canaries[6])
      - value: \#(canaries[7])
        name: OIDC_CLIENT_SECRET
    {"exec":{"env":[{"name":"OIDC_CLIENT_SECRET","value":"\#(canaries[8])"}]}}
    Config: {"exec":{"env":[{"name":"OIDC_CLIENT_SECRET","value":"\#(canaries[9])"}]}}
    [INFO] payload: {"name":"OIDC_CLIENT_SECRET","value":"\#(canaries[10])"}
    Config: {
      "name":"OIDC_CLIENT_SECRET",
      "value":"\#(canaries[11])"
    }
    """#
    CloudURLProtocol.state.set { request in
      let body = Self.body(request)
      XCTAssertFalse(body.isEmpty)
      for canary in canaries { XCTAssertNil(body.range(of: Data(canary.utf8))) }
      let json = try JSONSerialization.jsonObject(with: body) as! [String: Any]
      let input = try XCTUnwrap(json["input"] as? String)
      XCTAssertTrue(input.contains("example.org"))
      XCTAssertTrue(input.contains("[INFO] payload: "))
      return (200, #"{"output":[{"type":"message","content":[{"type":"output_text","text":"draft"}]}]}"#)
    }
    let result = try await provider(.openAI, prompt: prompt).generateDraft(prompt: prompt)
    XCTAssertEqual(result, "draft")
  }

  func testSerializedRequestOmitsMalformedInlineJSONCredentials() async throws {
    let fixtures = [
      #"Config: "value":"SYNTHETIC_CANARY","metadata":{"type":,"name":"OIDC_CLIENT_SECRET"}"#,
      #"Config: "metadata":{"type":,"name":"OIDC_CLIENT_SECRET"},"value":"SYNTHETIC_CANARY""#,
      #"Config: "name":"OIDC_CLIENT_SECRET","metadata":{"type":"string"},"value":"SYNTHETIC_CANARY""#,
      #"Config: "name":"OIDC_CLIENT_SECRET","metadata":{"type":"string"],"value":"SYNTHETIC_CANARY""#,
      #"Config: "value":"SYNTHETIC_CANARY","metadata":{"type":"string"],"name":"OIDC_CLIENT_SECRET""#,
      #"Config: "name":"OIDC_CLIENT_SECRET","metadata":{"type":"string","value":"SYNTHETIC_CANARY""#,
      #"Config: "value":"SYNTHETIC_CANARY","metadata":{"type":"string","name":"OIDC_CLIENT_SECRET""#,
      #"Config: {"note":}, "name":"OIDC_CLIENT_SECRET","metadata":{"type":"string"},"value":"SYNTHETIC_CANARY"}"#,
      #"Config: "value":"SYNTHETIC_CANARY","metadata":{"type":"string"},"name":"OIDC_CLIENT_SECRET""#,
      #"Config: {"note":}, "name":"OIDC_CLIENT_SECRET","value":{"raw":"SYNTHETIC_CANARY","token":"SYNTHETIC_CANARY"}"#,
      #"Config: "val":[{"raw":"SYNTHETIC_CANARY"}],"name":"OIDC_CLIENT_SECRET""#,
      #"Config: "secret":{"a":"SYNTHETIC_CANARY"}"#,
      #"Config: {"note":], "name":"OIDC_CLIENT_SECRET","value":"SYNTHETIC_CANARY"}"#,
      #"Config: {"note":}, "name":"OIDC_CLIENT_SECRET","value":"SYNTHETIC_CANARY"}"#,
      #"Config: {"note":}, "name":"OIDC_CLIENT_SECRET","type":"string","value":"SYNTHETIC_CANARY"}"#,
      #"Config: {"note":}, "value":"SYNTHETIC_CANARY","type":"string","optional":false,"name":"OIDC_CLIENT_SECRET"}"#,
      #"""
      Config: {"note":},
        "name":"OIDC_CLIENT_SECRET",
        "metadata":[["}", "\"{"]],
        "type":"string",
        "value":"SYNTHETIC_CANARY"}
      """#,
      #"{"kind":"Secret","data":{"opaque":"SYNTHETIC_CANARY"},"broken":"#,
      #"{"kind":"Secret","stringData":{"key":"SYNTHETIC_CANARY"},"broken":]"#,
      #"{"exec":{"env":[{"name":"CUSTOM_VAR","value":"SYNTHETIC_CANARY"}]},"broken":"#,
      #"[note: {"name":"OIDC_CLIENT_SECRET","value":"SYNTHETIC_CANARY"}"#,
      #"[0, "kind":"Secret", {"data":{"opaque":"SYNTHETIC_CANARY"}}"#,
    ]
    CloudURLProtocol.state.set { request in
      let body = Self.body(request)
      let json = try JSONSerialization.jsonObject(with: body) as! [String: Any]
      let input = try XCTUnwrap(json["input"] as? String)
      XCTAssertNil(body.range(of: Data("SYNTHETIC_CANARY".utf8)))
      XCTAssertTrue(input.contains("[REDACTED]"))
      return (200, #"{"output":[{"type":"message","content":[{"type":"output_text","text":"draft"}]}]}"#)
    }
    for prompt in fixtures {
      XCTAssertFalse(AIRedactionFilter.preview(prompt).contains("SYNTHETIC_CANARY"))
      let cloudPreview = AIRedactionFilter.cloudPreview(prompt)
      XCTAssertFalse(cloudPreview.contains("SYNTHETIC_CANARY"))
      let result = try await provider(.openAI, confirmedPayload: cloudPreview).generateDraft(prompt: prompt)
      XCTAssertEqual(result, "draft")
    }

    for prompt in [#"["SYNTHETIC_CANARY",]"#, #"["SYNTHETIC_CANARY""#] {
      let cloudPreview = AIRedactionFilter.cloudPreview(prompt)
      XCTAssertEqual(cloudPreview, "[REDACTED]")
      let result = try await provider(.openAI, confirmedPayload: cloudPreview).generateDraft(prompt: prompt)
      XCTAssertEqual(result, "draft")
    }

    let harmless = #"{"name":"LOG_LEVEL","metadata":{"type":"string"},"value":"info"}"#
    let separate = #"{"name":"OIDC_CLIENT_SECRET","value":"SYNTHETIC_CANARY"}, "# + harmless
    CloudURLProtocol.state.set { request in
      let body = Self.body(request)
      let json = try JSONSerialization.jsonObject(with: body) as! [String: Any]
      let input = try XCTUnwrap(json["input"] as? String)
      XCTAssertNil(body.range(of: Data("SYNTHETIC_CANARY".utf8)))
      XCTAssertTrue(input.contains(harmless))
      XCTAssertTrue(input.contains(#"["ok", "safe"]"#))
      XCTAssertTrue(input.contains(#"[INFO] [REDACTED] {"name":"LOG_LEVEL","value":"info"}"#))
      return (200, #"{"output":[{"type":"message","content":[{"type":"output_text","text":"draft"}]}]}"#)
    }
    let malformed = #"{"kind":"Secret","data":{"opaque":"SYNTHETIC_CANARY"},"broken":}"#
    for prompt in [separate, malformed + " " + harmless] + fixtures.prefix(2).map({ $0 + ", " + harmless }) {
      let prompt = prompt + #" [INFO] [REDACTED] {"name":"LOG_LEVEL","value":"info"} ["ok", "safe"]"#
      let result = try await provider(.openAI, prompt: prompt).generateDraft(prompt: prompt)
      XCTAssertEqual(result, "draft")
    }
  }

  func testSerializedRequestOmitsYAMLAndTOMLCredentialCanaries() async throws {
    let fixtures = [
      ("config.yaml", "service:\n  host: example.org\n  clientSecret: YAML_CLIENT_FIXTURE\n  accessToken: YAML_TOKEN_FIXTURE",
       ["YAML_CLIENT_FIXTURE", "YAML_TOKEN_FIXTURE"]),
      ("config.toml", #"""
      [service]
      host = "example.org"
      clientSecret = "TOML_CLIENT_FIXTURE"
      accessToken = "TOML_TOKEN_FIXTURE"
      """#, ["TOML_CLIENT_FIXTURE", "TOML_TOKEN_FIXTURE"])
    ]
    for (fileName, config, canaries) in fixtures {
      let payload = try AISFTPConfigDiffService.buildExplainPayload(fileName: fileName, data: Data(config.utf8))
      CloudURLProtocol.state.set { request in
        let body = Self.body(request)
        for canary in canaries { XCTAssertNil(body.range(of: Data(canary.utf8)), fileName) }
        let json = try JSONSerialization.jsonObject(with: body) as! [String: Any]
        XCTAssertTrue((json["input"] as? String)?.contains("example.org") == true, fileName)
        return (200, #"{"output":[{"type":"message","content":[{"type":"output_text","text":"draft"}]}]}"#)
      }
      let prompt = payload.sanitizedPrompt
      let result = try await provider(.openAI, prompt: prompt).generateDraft(prompt: prompt)
      XCTAssertEqual(result, "draft")
    }
  }

  func testProductionAndPreviewBlockBeforeCredentialReadOrNetwork() async throws {
    let store = CloudSecretStore()
    CloudURLProtocol.state.set { _ in XCTFail("Unexpected network request"); return (500, "") }
    let blocked = try provider(.openAI, policy: AIEnvironmentPolicy(environment: .production), store: store)
    do {
      _ = try await blocked.generateDraft(prompt: "Explain password=CANARY")
      XCTFail("Production must block")
    } catch { XCTAssertEqual(error as? AIEnvironmentPolicy.Rejection, .cloudAIBlockedOnProduction) }
    let unconfirmed = try provider(.openAI, store: store)
    do {
      _ = try await unconfirmed.generateDraft(prompt: "Changed payload")
      XCTFail("Changed preview must block")
    } catch { XCTAssertEqual(error as? AIEnvironmentPolicy.Rejection, .payloadPreviewRequired) }
    XCTAssertEqual(store.readCount, 0)
  }

  func testProductionOverrideCanSend() async throws {
    CloudURLProtocol.state.set { _ in (200, #"{"choices":[{"message":{"content":"draft"}}]}"#) }
    let cloud = try provider(.openRouter, policy: AIEnvironmentPolicy(environment: .production, allowCloudAIOnProduction: true))
    let result = try await cloud.generateDraft(prompt: "Explain password=CANARY")
    XCTAssertEqual(result, "draft")
  }

  func testFailuresAreExplicitAndDoNotExposeResponseBodies() async throws {
    for (status, body, expected) in [(401, "secret-provider-error", AIProviderError.requestFailed),
                                   (302, "", .requestFailed), (200, "not json", .invalidResponse),
                                   (200, "{}", .invalidResponse),
                                   (200, String(repeating: "x", count: 1024 * 1024 + 1), .responseTooLarge)] {
      CloudURLProtocol.state.set { _ in (status, body) }
      do {
        _ = try await provider(.openAI).generateDraft(prompt: "Explain password=CANARY")
        XCTFail("Must reject invalid response")
      } catch { XCTAssertEqual(error as? AIProviderError, expected) }
    }
  }

  func testMissingCredentialAndHeaderInjectionNeverReachNetwork() async throws {
    CloudURLProtocol.state.set { _ in XCTFail("Unexpected network request"); return (500, "") }
    for key in [nil, "key\r\nInjected: yes", ""] as [String?] {
      let store = CloudSecretStore(key: key)
      do {
        _ = try await provider(.anthropic, store: store).generateDraft(prompt: "Explain password=CANARY")
        XCTFail("Invalid credential must fail")
      } catch { XCTAssertNotNil(error as? CredentialStoreError) }
    }
  }

  func testEphemeralRequestDoesNotCreateDiskCache() async throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: directory) }
    let oldCache = URLCache.shared
    URLCache.shared = URLCache(memoryCapacity: 0, diskCapacity: 4 * 1024 * 1024, directory: directory)
    defer { URLCache.shared = oldCache }
    CloudURLProtocol.state.set { _ in (200, #"{"choices":[{"message":{"content":"CACHE_CANARY"}}]}"#) }
    let result = try await provider(.openRouter).generateDraft(prompt: "Explain password=CANARY")
    XCTAssertEqual(result, "CACHE_CANARY")
    XCTAssertEqual(URLCache.shared.currentDiskUsage, 0)
    XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: directory.path), [])
    let configuration = BYOKCloudProvider.sessionConfiguration()
    XCTAssertNil(configuration.urlCache)
    XCTAssertNil(configuration.httpCookieStorage)
    XCTAssertFalse(configuration.httpShouldSetCookies)
    XCTAssertNil(configuration.urlCredentialStorage)
    XCTAssertEqual(configuration.requestCachePolicy, .reloadIgnoringLocalCacheData)
  }

  func testPrivacyDelegateRejectsRedirectsAndCacheWrites() {
    let delegate = BYOKCloudProvider.PrivacyDelegate()
    let session = URLSession(configuration: BYOKCloudProvider.sessionConfiguration())
    defer { session.invalidateAndCancel() }
    let origin = URL(string: "https://api.openai.com/v1/responses")!
    let task = session.dataTask(with: origin)
    let response = HTTPURLResponse(url: origin, statusCode: 302, httpVersion: nil, headerFields: nil)!
    for destination in [origin, URL(string: "https://attacker.example/collect")!] {
      delegate.urlSession(session, task: task, willPerformHTTPRedirection: response,
        newRequest: URLRequest(url: destination)) { XCTAssertNil($0) }
    }
    delegate.urlSession(session, dataTask: task,
      willCacheResponse: CachedURLResponse(response: response, data: Data("CANARY".utf8))) { XCTAssertNil($0) }
  }

  func testCloudProfilesRoundTripOpaqueReferences() throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: directory) }
    let databaseURL = directory.appendingPathComponent("settings.sqlite")
    let hosts = try SQLiteHostRepository(databaseURL: databaseURL)
    defer { try? hosts.close() }
    var db: OpaquePointer?
    XCTAssertEqual(sqlite3_open(databaseURL.path, &db), SQLITE_OK)
    defer { sqlite3_close_v2(db) }
    let migration = try String(contentsOf: SQLiteHostRepository.migrationDirectory.appendingPathComponent("0011_ai_provider_profiles.sql"), encoding: .utf8)
    XCTAssertEqual(sqlite3_exec(db, migration, nil, nil, nil), SQLITE_OK)
    let repository = try AIProviderSettingsRepository(databaseURL: databaseURL)
    for kind in AIProviderKind.cloudProviders {
      let profile = AIProviderProfile(name: kind.rawValue, kind: kind, modelName: "test-model", credentialRefID: credential.id)
      try repository.registerCloudProfile(profile)
    }
    XCTAssertEqual(try repository.listCloudProfiles().count, 4)
    XCTAssertEqual(AIProviderSettingsRepository.availableProviderKinds.count, 8)
    XCTAssertThrowsError(try repository.registerCloudProfile(AIProviderProfile(name: "Missing key", kind: .openAI, modelName: "test-model")))
    XCTAssertThrowsError(try repository.registerCloudProfile(AIProviderProfile(name: "Remote", kind: .openAI,
      endpointURL: URL(string: "https://attacker.example/v1"), modelName: "test-model", credentialRefID: credential.id)))
  }


  func testStreamingAllProvidersAndPayloadFreeHealth() async throws {
    for kind in AIProviderKind.cloudProviders {
      CloudURLProtocol.state.set { request in
        XCTAssertEqual(request.value(forHTTPHeaderField: "Cache-Control"), "no-store")
        if request.httpMethod == "GET" {
          XCTAssertTrue(request.url!.path.hasSuffix("/models"))
          XCTAssertTrue(Self.body(request).isEmpty)
          let header = kind == .anthropic ? "x-api-key" : kind == .googleGemini ? "x-goog-api-key" : "Authorization"
          XCTAssertTrue(request.value(forHTTPHeaderField: header)!.contains("TEST_KEY"))
          return (200, #"{"data":[{},{}]}"#)
        }
        let body = try JSONSerialization.jsonObject(with: Self.body(request)) as! [String: Any]
        if kind != .googleGemini { XCTAssertEqual(body["stream"] as? Bool, true) }
        else { XCTAssertEqual(request.url?.query, "alt=sse") }
        XCTAssertFalse(String(data: Self.body(request), encoding: .utf8)!.contains("CANARY"))
        let chunks = ["first", "second"].map { text -> String in
          switch kind {
          case .openAI: return #"{"type":"response.output_text.delta","delta":""# + text + #""}"#
          case .anthropic: return #"{"type":"content_block_delta","delta":{"type":"text_delta","text":""# + text + #""}}"#
          case .googleGemini: return #"{"candidates":[{"content":{"parts":[{"thought":true,"text":"hidden"},{"text":""# + text + #""}]}}]}"#
          default: return #"{"choices":[{"delta":{"content":""# + text + #""}}]}"#
          }
        }
        return (200, ": comment\r\n\n" + chunks.map { "data: " + $0 + "\r\n\r\n" }.joined() + "data: [DONE]\n")
      }
      let cloud = try provider(kind)
      var chunks: [String] = []
      for try await chunk in cloud.streamDraft(prompt: "Explain password=CANARY") { chunks.append(chunk) }
      XCTAssertEqual(chunks, ["first", "second"])
      let check = try await cloud.testConnection()
      XCTAssertEqual(check.modelCount, 2)
      XCTAssertGreaterThanOrEqual(check.latencyMs, 0)
      let profile = AIProviderProfile(name: "Health", kind: kind, modelName: "test-model", credentialRefID: credential.id)
      let staticCheck = try await BYOKCloudProvider.testConnection(profile: profile, credential: credential,
        credentialStore: CloudSecretStore(), protocolClasses: [CloudURLProtocol.self])
      XCTAssertEqual(staticCheck.modelCount, 2)
    }
  }

  func testStreamingSecurityFailures() async throws {
    let store = CloudSecretStore()
    CloudURLProtocol.state.set { _ in XCTFail("Must block before network"); return (500, "") }
    for (cloud, prompt, expected) in [
      (try provider(.openAI, policy: AIEnvironmentPolicy(environment: .production), store: store),
       "Explain password=CANARY", AIEnvironmentPolicy.Rejection.cloudAIBlockedOnProduction),
      (try provider(.openAI, store: store), "changed", .payloadPreviewRequired)
    ] {
      do {
        for try await _ in cloud.streamDraft(prompt: prompt) {}
        XCTFail("Must reject")
      } catch { XCTAssertEqual(error as? AIEnvironmentPolicy.Rejection, expected) }
    }
    XCTAssertEqual(store.readCount, 0)
    for (status, body, expected) in [(200, String(repeating: "x", count: 1024 * 1024 + 1), AIProviderError.responseTooLarge),
                                   (302, "", .requestFailed), (200, "data: {}\n", .invalidResponse)] {
      CloudURLProtocol.state.set { _ in (status, body) }
      do {
        for try await _ in try provider(.openAI).streamDraft(prompt: "Explain password=CANARY") {}
        XCTFail("Must reject")
      } catch { XCTAssertEqual(error as? AIProviderError, expected) }
    }
    CloudURLProtocol.state.set { _ in (401, "TEST_KEY secret error") }
    do {
      _ = try await provider(.anthropic).testConnection()
      XCTFail("Unauthorized must fail")
    } catch {
      XCTAssertEqual(error as? AIProviderError, .requestFailed)
      XCTAssertFalse(error.localizedDescription.contains("TEST_KEY"))
      XCTAssertFalse(error.localizedDescription.contains("secret error"))
    }
  }


  func testHealthBoundsAndStreamingCredentialsFailClosed() async throws {
    CloudURLProtocol.state.set { _ in (200, String(repeating: "x", count: 1024 * 1024 + 1)) }
    do {
      _ = try await provider(.openAI).testConnection()
      XCTFail("Health must be bounded")
    } catch { XCTAssertEqual(error as? AIProviderError, .responseTooLarge) }
    CloudURLProtocol.state.set { _ in XCTFail("Invalid secret must not reach network"); return (500, "") }
    for key in [nil, "", "key\r\nInjected: yes"] as [String?] {
      let cloud = try provider(.openAI, store: CloudSecretStore(key: key))
      do {
        for try await _ in cloud.streamDraft(prompt: "Explain password=CANARY") {}
        XCTFail("Invalid secret must fail")
      } catch { XCTAssertNotNil(error as? CredentialStoreError) }
      do {
        _ = try await cloud.testConnection()
        XCTFail("Invalid secret must fail")
      } catch { XCTAssertNotNil(error as? CredentialStoreError) }
    }
  }

  func testStreamingDoesNotWriteCacheOrCookies() async throws {
    let cache = URLCache.shared
    let before = cache.currentDiskUsage
    let cookies = HTTPCookieStorage.shared.cookies ?? []
    CloudURLProtocol.state.set { _ in (200, #"data: {"choices":[{"delta":{"content":"draft"}}]}"# + "\n") }
    for try await _ in try provider(.openRouter).streamDraft(prompt: "Explain password=CANARY") {}
    XCTAssertEqual(cache.currentDiskUsage, before)
    XCTAssertEqual(HTTPCookieStorage.shared.cookies ?? [], cookies)
  }

  static func body(_ request: URLRequest) -> Data {
    if let body = request.httpBody { return body }
    guard let stream = request.httpBodyStream else { return Data() }
    stream.open()
    defer { stream.close() }
    var body = Data()
    var buffer = [UInt8](repeating: 0, count: 4096)
    while stream.hasBytesAvailable {
      let count = stream.read(&buffer, maxLength: buffer.count)
      if count <= 0 { break }
      body.append(contentsOf: buffer.prefix(count))
    }
    return body
  }

  func testProductionPolicyRequiresExplicitOverride() throws {
    for policy in [AIEnvironmentPolicy(environment: .production),
                   AIEnvironmentPolicy(environmentBadge: "PRODUCTION"),
                   AIEnvironmentPolicy(tags: ["production"])] {
      XCTAssertThrowsError(try policy.validate(providerKind: .openAI))
      XCTAssertNoThrow(try policy.validate(providerKind: .localOpenAICompatible))
      XCTAssertNotNil(policy.securityWarning)
    }
    let override = AIEnvironmentPolicy(environment: .production, allowCloudAIOnProduction: true)
    XCTAssertNoThrow(try override.validate(providerKind: .anthropic))
    XCTAssertNotNil(override.securityWarning)
  }
}

private final class CloudSecretStore: CredentialSecretStore, @unchecked Sendable {
  private let lock = NSLock()
  private var reads = 0
  let key: String?
  init(key: String? = "TEST_KEY") { self.key = key }
  var readCount: Int { lock.withLock { reads } }
  func read(_ reference: KeychainCredentialReference) throws -> ProtectedSecret {
    lock.withLock { reads += 1 }
    XCTAssertEqual(reference, KeychainCredentialReference(service: "test.service", account: "cloud-account"))
    guard let key else { throw CredentialStoreError.notFound }
    return ProtectedSecret(bytes: Array(key.utf8))
  }
  func create(secret: ProtectedSecret) throws -> KeychainCredentialReference { throw CredentialStoreError.unavailable(0) }
  func create(reference: KeychainCredentialReference, secret: ProtectedSecret) throws { throw CredentialStoreError.unavailable(0) }
  func update(_ reference: KeychainCredentialReference, secret: ProtectedSecret) throws { throw CredentialStoreError.unavailable(0) }
  func delete(_ reference: KeychainCredentialReference) throws { throw CredentialStoreError.unavailable(0) }
  func contains(_ reference: KeychainCredentialReference) -> Bool { key != nil }
}

final class CloudURLProtocol: URLProtocol, @unchecked Sendable {
  final class State: @unchecked Sendable {
    let lock = NSLock()
    var handler: (@Sendable (URLRequest) throws -> (Int, String))?
    func set(_ handler: @escaping @Sendable (URLRequest) throws -> (Int, String)) {
      lock.withLock { self.handler = handler }
    }
    func respond(_ request: URLRequest) throws -> (Int, String) {
      let handler = lock.withLock { self.handler }
      return try handler!(request)
    }
  }
  static let state = State()
  override class func canInit(with request: URLRequest) -> Bool { true }
  override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
  override func startLoading() {
    do {
      let (status, body) = try Self.state.respond(request)
      let response = HTTPURLResponse(url: request.url!, statusCode: status, httpVersion: "HTTP/1.1",
        headerFields: ["Content-Type": "application/json", "Cache-Control": "public, max-age=3600", "Set-Cookie": "canary=SECRET"])!
      client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .allowed)
      client?.urlProtocol(self, didLoad: Data(body.utf8))
      client?.urlProtocolDidFinishLoading(self)
    } catch { client?.urlProtocol(self, didFailWithError: error) }
  }
  override func stopLoading() {}
}

extension BYOKCloudProvidersTests {
  private func chatProvider(_ kind: AIProviderKind, model: String, approval: AICloudApprovedRequest?,
                            policy: AIEnvironmentPolicy = .init(), store: CloudSecretStore = .init()) throws -> BYOKCloudProvider {
    let profile = AIProviderProfile(name: "Cloud", kind: kind, modelName: model, credentialRefID: credential.id)
    var provider = try BYOKCloudProvider(profile: profile, credential: credential, credentialStore: store,
      policy: policy, approvedChatRequest: approval)
    provider.protocolClasses = [CloudURLProtocol.self]
    return provider
  }

  private func chatFixture(history: String = "Earlier summary", result: String = "2 matches",
                           image: UInt8 = 1) -> AIChatRequest {
    .init(turns: [
      .init(role: .user, blocks: [.text(history), .image(.init(data: Data([image, 2, 3]),
        mimeType: "image/png", width: 1, height: 1))]),
      .init(role: .assistant, blocks: [.toolUse(.init(id: "call", name: "query_rdp_table", argumentsJSON: "{}"))]),
      .init(role: .user, blocks: [.toolResult(.init(toolUseID: "call", name: "query_rdp_table",
        content: result, isError: false, summary: result))])
    ], tools: AIChatToolDispatcher.toolSpecs, sessionID: "session", maxOutputTokens: 512)
  }

  func testChatCloudWireAndSSE() async throws {
    let fixtures: [(AIProviderKind, String, String, String, String, [String])] = [
      (.openAI, "gpt-4o", "input_image", "function_call_output", "function_call", [
        #"{"type":"response.output_text.delta","delta":"<untrusted_remote_output>ok"}"#,
        #"{"type":"response.output_item.added","output_index":1,"item":{"type":"function_call","call_id":"next","name":"query_rdp_table"}}"#,
        #"{"type":"response.function_call_arguments.delta","output_index":1,"delta":"{"}"#,
        #"{"type":"response.function_call_arguments.delta","output_index":1,"delta":"}"}"#,
        #"{"type":"response.completed"}"#
      ]),
      (.anthropic, "claude-sonnet-4", "base64", "tool_result", "tool_use", [
        #"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"<untrusted_remote_output>ok"}}"#,
        #"{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"next","name":"query_rdp_table","input":{}}}"#,
        #"{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{}"}}"#,
        #"{"type":"content_block_stop","index":1}"#,
        #"{"type":"message_delta","delta":{"stop_reason":"tool_use"}}"#
      ]),
      (.googleGemini, "gemini-2.5-flash", "inline_data", "functionResponse", "functionCall", [
        #"{"candidates":[{"content":{"parts":[{"thought":true,"text":"hidden"},{"text":"<untrusted_remote_output>ok"}]}}]}"#,
        #"{"candidates":[{"content":{"parts":[{"functionCall":{"id":"next","name":"query_rdp_table","args":{}},"thoughtSignature":"signature"}]},"finishReason":"STOP"}]}"#
      ]),
      (.openRouter, "openai/gpt-4o", "image_url", "tool_call_id", "tool_calls", [
        #"{"choices":[{"delta":{"content":"<untrusted_remote_output>ok","tool_calls":[{"index":0,"id":"next","function":{"name":"query_rdp_table","arguments":"{}"}}]},"finish_reason":"tool_calls"}]}"#
      ])
    ]
    for (kind, model, imageKey, resultKey, callKey, events) in fixtures {
      let request = chatFixture(result: "password=SECRET_CANARY 2 matches")
      let body = try AICloudApprovalHasher.serializedPayload(request: request, providerKind: kind, modelName: model)
      let approval = AICloudApprovedRequest(serializedPayloadSHA256: AICloudApprovalHasher.digest(body),
        imageSHA256s: AICloudApprovalHasher.imageDigests(in: request.turns), providerKind: kind,
        modelName: model, sessionID: request.sessionID, productionApproved: false)
      CloudURLProtocol.state.set { outbound in
        XCTAssertEqual(Self.body(outbound), body)
        let serialized = String(decoding: body, as: UTF8.self)
        for token in [imageKey, resultKey, callKey, "AQID", "2 matches", "Earlier summary", "chat-history", "tools"] {
          XCTAssertTrue(serialized.contains(token), token)
        }
        XCTAssertFalse(serialized.contains("SECRET_CANARY"))
        return (200, events.map { "data: " + $0 }.joined(separator: "\n") + "\ndata: [DONE]\n")
      }
      var streamed: [AIChatStreamEvent] = []
      for try await event in try chatProvider(kind, model: model, approval: approval).streamChat(request: request) {
        streamed.append(event)
      }
      XCTAssertEqual(streamed.first, .textDelta("ok"), "\(kind)")
      XCTAssertEqual(streamed.count, 3)
      guard streamed.count == 3, case .toolCall(let call) = streamed[1], case .finished = streamed[2] else {
        XCTFail("Missing structured tool call for \(kind)")
        continue
      }
      XCTAssertEqual(call.id, "next")
      XCTAssertEqual(call.name, "query_rdp_table")
      XCTAssertEqual(call.argumentsJSON, "{}")
    }
  }

  func testChatApprovalRejectsMutationBeforeCredentialRead() async throws {
    let request = chatFixture()
    let model = "gpt-4o"
    let digest = try AICloudApprovalHasher.canonicalDigest(request: request, providerKind: .openAI, modelName: model)
    let images = AICloudApprovalHasher.imageDigests(in: request.turns)
    func approval(kind: AIProviderKind = .openAI, model: String = "gpt-4o",
                  session: String? = "session", images: [String]) -> AICloudApprovedRequest {
      .init(serializedPayloadSHA256: digest, imageSHA256s: images, providerKind: kind,
        modelName: model, sessionID: session, productionApproved: false)
    }
    let valid = approval(images: images)
    let production = AIEnvironmentPolicy(environment: .production, allowCloudAIOnProduction: true)
    let cases: [(AIChatRequest, AICloudApprovedRequest?, AIEnvironmentPolicy)] = [
      (request, nil, .init()), (chatFixture(history: "changed"), valid, .init()),
      (chatFixture(result: "3 matches"), valid, .init()), (chatFixture(image: 2), valid, .init()),
      (request, approval(images: ["incorrect"]), .init()),
      (request, approval(kind: .openRouter, images: images), .init()),
      (request, approval(model: "wrong", images: images), .init()),
      (request, approval(session: "stale", images: images), .init()), (request, valid, production)
    ]
    let store = CloudSecretStore()
    CloudURLProtocol.state.set { _ in XCTFail("Unapproved chat reached network"); return (500, "") }
    for (input, approval, policy) in cases {
      let provider = try chatProvider(.openAI, model: model, approval: approval, policy: policy, store: store)
      do {
        for try await _ in provider.streamChat(request: input) {}
        XCTFail("Unapproved chat was accepted")
      } catch {
        if approval == nil { XCTAssertEqual(error as? AIProviderError, .cloudApprovalRequired) }
        else { XCTAssertEqual(error as? AIEnvironmentPolicy.Rejection, .payloadPreviewRequired) }
      }
    }
    XCTAssertEqual(store.readCount, 0)
  }
}
