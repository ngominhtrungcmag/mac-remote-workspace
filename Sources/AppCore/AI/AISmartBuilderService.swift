import Foundation

public enum AISmartBuilderError: Error, Equatable, Sendable {
  case emptyPrompt
  case invalidResponseFormat
  case invalidEndpoint
  case containsSecret
  case invalidSnippet(String)
}

public struct AISmartHostDraft: Sendable, Equatable {
  public var name: String
  public var address: String
  public var environment: String
  public var tags: [String]
  public var protocols: [String]
  public var sshUsername: String?
  public var sshPort: Int
  public var proxyJump: String?
  public var rdpPort: Int
  public var rdpUsername: String?

  public init(name: String, address: String, environment: String, tags: [String], protocols: [String],
              sshUsername: String? = nil, sshPort: Int = 22, proxyJump: String? = nil,
              rdpPort: Int = 3389, rdpUsername: String? = nil) {
    self.name = name
    self.address = address
    self.environment = environment
    self.tags = tags
    self.protocols = protocols
    self.sshUsername = sshUsername
    self.sshPort = sshPort
    self.proxyJump = proxyJump
    self.rdpPort = rdpPort
    self.rdpUsername = rdpUsername
  }
}

public struct AISmartSnippetDraft: Sendable, Equatable {
  public var title: String
  public var command: String {
    didSet { riskAssessment = AIDestructiveCommandClassifier.assess(command) }
  }
  public var riskAssessment: AIDestructiveCommandClassifier.RiskAssessment

  public init(title: String, command: String) {
    self.title = title
    self.command = command
    riskAssessment = AIDestructiveCommandClassifier.assess(command)
  }
}

/// US-028 / SEC-T01: prepares prompts and validates in-memory drafts for explicit review.
public enum AISmartBuilderService {
  public static func buildHostPrompt(naturalLanguage: String) throws -> String {
    try buildPrompt(naturalLanguage, instruction: """
      Draft a host for user review. Return only a strict JSON object with these keys:
      name, address, environment, tags, protocols, sshUsername, sshPort, proxyJump, rdpPort, rdpUsername.
      Use development, staging, or production for environment, and ssh or rdp for entries in protocols.
      Use string arrays for tags and protocols, integer ports (22 and 3389 by default), and null for unknown optional fields.
      """)
  }

  public static func buildSnippetPrompt(naturalLanguage: String) throws -> String {
    try buildPrompt(naturalLanguage, instruction: """
      Draft a command snippet for user review. Return only a strict JSON object: {"title": "...", "command": "..."}.
      """)
  }

  private static func buildPrompt(_ input: String, instruction: String) throws -> String {
    guard !input.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
      throw AISmartBuilderError.emptyPrompt
    }
    return [
      AIPromptDefense.systemGuardrailInstruction, instruction,
      "Never output passwords, private keys, tokens, or other secrets.",
      AIPromptDefense.wrapUntrustedContext(source: "builder-request", content: AIRedactionFilter.preview(input)),
    ].joined(separator: "\n")
  }

  public static func parseHostDraft(from rawResponse: String) throws -> AISmartHostDraft {
    let response: HostResponse = try decode(rawResponse, allowedKeys: [
      "name", "address", "environment", "tags", "protocols",
      "sshUsername", "sshPort", "proxyJump", "rdpPort", "rdpUsername",
    ])
    let fields = [response.name, response.address, response.environment] + response.tags + response.protocols
      + [response.sshUsername, response.proxyJump, response.rdpUsername].compactMap { $0 }
    for field in fields { try rejectSecret(field) }

    let name = response.name.trimmingCharacters(in: .whitespacesAndNewlines)
    let environment = normalize(response.environment)
    var seen: Set<String> = []
    let protocols = response.protocols.map(normalize).filter { seen.insert($0).inserted }
    guard fields.allSatisfy({ $0.rangeOfCharacter(from: .controlCharacters) == nil }),
          !name.isEmpty, ["development", "staging", "production"].contains(environment),
          !protocols.isEmpty, protocols.allSatisfy({ $0 == "ssh" || $0 == "rdp" })
    else { throw AISmartBuilderError.invalidResponseFormat }

    let sshPort = response.sshPort ?? 22
    let rdpPort = response.rdpPort ?? 3389
    do {
      try NativeSSHHostTrustService.validateEndpoint(host: response.address, port: sshPort)
      try NativeSSHHostTrustService.validateEndpoint(host: response.address, port: rdpPort)
      if let proxyJump = response.proxyJump { try SSHConnectionSettings.validateProxyJump(proxyJump) }
    } catch {
      throw AISmartBuilderError.invalidEndpoint
    }
    return AISmartHostDraft(name: name, address: response.address, environment: environment, tags: response.tags,
                            protocols: protocols, sshUsername: response.sshUsername, sshPort: sshPort,
                            proxyJump: response.proxyJump, rdpPort: rdpPort, rdpUsername: response.rdpUsername)
  }

  public static func parseSnippetDraft(from rawResponse: String) throws -> AISmartSnippetDraft {
    let response: SnippetResponse = try decode(rawResponse, allowedKeys: ["title", "command"])
    try rejectSecret(response.title)
    try rejectSecret(response.command)
    guard response.title.rangeOfCharacter(from: .controlCharacters) == nil else {
      throw AISmartBuilderError.invalidSnippet(CommandSnippetValidationError.invalidTitle.localizedDescription)
    }
    do {
      // The placeholder scope is used only by the existing validator. The draft carries no scope.
      let draft = try CommandSnippetDraft(title: response.title, commandText: response.command,
                                          scope: .host("ai-draft-validation")).validated()
      return AISmartSnippetDraft(title: draft.title, command: draft.commandText)
    } catch CommandSnippetValidationError.possibleSecret {
      throw AISmartBuilderError.containsSecret
    } catch {
      throw AISmartBuilderError.invalidSnippet(error.localizedDescription)
    }
  }

  private struct HostResponse: Decodable {
    let name: String
    let address: String
    let environment: String
    let tags: [String]
    let protocols: [String]
    let sshUsername: String?
    let sshPort: Int?
    let proxyJump: String?
    let rdpPort: Int?
    let rdpUsername: String?
  }

  private struct SnippetResponse: Decodable {
    let title: String
    let command: String
  }

  // The response schema is a flat object whose values are strings, string arrays, integers, or null.
  private static let jsonString = #""(?:[^"\\\x00-\x1f]|\\(?:["\\/bfnrt]|u[0-9a-fA-F]{4}))*+""#
  private static let jsonWhitespace = #"[ \t\r\n]*"#
  private static let jsonShape: NSRegularExpression = {
    let ws = jsonWhitespace
    let string = jsonString
    let array = "\\[\(ws)(?:\(string)(?:\(ws),\(ws)\(string))*\(ws))?\\]"
    let member = "\(string)\(ws):\(ws)(?:\(string)|\(array)|-?(?:0|[1-9][0-9]*)|null)"
    return try! NSRegularExpression(pattern: "\\A\\{\(ws)(?:\(member)(?:\(ws),\(ws)\(member))*\(ws))?\\}\\z")
  }()
  private static let jsonTokens = try! NSRegularExpression(pattern: "(\(jsonString))(\(jsonWhitespace):)?")

  private static func decode<T: Decodable>(_ rawResponse: String, allowedKeys: Set<String>) throws -> T {
    guard rawResponse.utf8.count <= 64 * 1024 else { throw AISmartBuilderError.invalidResponseFormat }
    try rejectSecret(rawResponse)
    let json = AISFTPConfigDiffService.extractProposedFileContent(from: rawResponse)
      .trimmingCharacters(in: CharacterSet(charactersIn: " \t\r\n"))
    let range = NSRange(json.startIndex..., in: json)
    let decoder = JSONDecoder()
    guard jsonShape.firstMatch(in: json, range: range) != nil else { throw AISmartBuilderError.invalidResponseFormat }
    var seen: Set<String> = []
    for token in jsonTokens.matches(in: json, range: range) where token.range(at: 2).location != NSNotFound {
      guard let keyRange = Range(token.range(at: 1), in: json),
            let key = try? decoder.decode(String.self, from: Data(json[keyRange].utf8)),
            allowedKeys.contains(key), seen.insert(key).inserted
      else { throw AISmartBuilderError.invalidResponseFormat }
    }
    guard let response = try? decoder.decode(T.self, from: Data(json.utf8)) else {
      throw AISmartBuilderError.invalidResponseFormat
    }
    return response
  }

  private static func normalize(_ value: String) -> String {
    value.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
  }

  private static func rejectSecret(_ text: String) throws {
    guard AIRedactionFilter.preview(text) == text else { throw AISmartBuilderError.containsSecret }
  }
}
