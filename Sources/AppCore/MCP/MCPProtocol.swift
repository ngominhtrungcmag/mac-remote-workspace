import Foundation

public struct MCPClientIdentity: Equatable, Sendable {
  public let peerID: UUID
  public var reportedName: String {
    didSet { reportedName = Self.sanitized(reportedName) }
  }
  public var reportedVersion: String? {
    didSet { reportedVersion = reportedVersion.map(Self.sanitized) }
  }
  public let executablePath: String
  public var isInitialized: Bool

  public init(
    peerID: UUID = UUID(), reportedName: String = "", reportedVersion: String? = nil,
    executablePath: String, isInitialized: Bool = false
  ) {
    self.peerID = peerID
    self.reportedName = Self.sanitized(reportedName)
    self.reportedVersion = reportedVersion.map(Self.sanitized)
    self.executablePath = executablePath
    self.isInitialized = isInitialized
  }

  private static func sanitized(_ label: String) -> String {
    String(String.UnicodeScalarView(label.unicodeScalars.lazy.filter {
      !CharacterSet.controlCharacters.contains($0) && !CharacterSet.newlines.contains($0)
    }.prefix(80)))
  }
}

public struct MCPToolAnnotations: Equatable, Sendable {
  public var readOnlyHint: Bool
  public var destructiveHint: Bool
  public var openWorldHint: Bool

  public init(readOnlyHint: Bool, destructiveHint: Bool, openWorldHint: Bool) {
    self.readOnlyHint = readOnlyHint
    self.destructiveHint = destructiveHint
    self.openWorldHint = openWorldHint
  }

  public var jsonValue: MCPJSONValue {
    ["readOnlyHint": .bool(readOnlyHint), "destructiveHint": .bool(destructiveHint), "openWorldHint": .bool(openWorldHint)]
  }
}

public struct MCPToolDefinition: Equatable, Sendable {
  public var name: String
  public var description: String
  public var inputSchema: MCPJSONValue
  public var annotations: MCPToolAnnotations?

  public init(name: String, description: String, inputSchema: MCPJSONValue, annotations: MCPToolAnnotations? = nil) {
    self.name = name
    self.description = description
    self.inputSchema = inputSchema
    self.annotations = annotations
  }

  public var jsonValue: MCPJSONValue {
    let tool: MCPJSONValue = ["name": .string(name), "description": .string(description), "inputSchema": inputSchema]
    guard let annotations else { return tool }
    return tool.setting("annotations", to: annotations.jsonValue)
  }
}

public struct MCPToolResult: Equatable, Sendable {
  public var content: [MCPJSONValue]
  public var isError: Bool

  public init(content: [MCPJSONValue], isError: Bool = false) {
    self.content = content
    self.isError = isError
  }

  public static func text(_ text: String) -> Self {
    .init(content: [["type": "text", "text": .string(text)]])
  }

  public static func error(_ message: String) -> Self {
    var result = text(message)
    result.isError = true
    return result
  }

  public var jsonValue: MCPJSONValue { ["content": .array(content), "isError": .bool(isError)] }
}

public protocol MCPToolHost: Sendable {
  func toolDefinitions() async -> [MCPToolDefinition]
  func serverInstructions() async -> String
  func callTool(_ name: String, arguments: MCPJSONValue, client: MCPClientIdentity) async -> MCPToolResult
}

public actor MCPSession {
  public static let supportedProtocolVersions = ["2025-06-18", "2025-03-26", "2024-11-05"]

  public private(set) var identity: MCPClientIdentity
  private let host: any MCPToolHost
  private let serverVersion: String
  private var isInitializing = false
  private var hasCompletedInitializeRequest = false

  public init(
    peerID: UUID = UUID(), executablePath: String, host: any MCPToolHost, serverVersion: String = "1.0.0"
  ) {
    identity = .init(peerID: peerID, executablePath: executablePath)
    self.host = host
    self.serverVersion = serverVersion
  }

  /// Await each reply before submitting the next frame on the attachment.
  public func handle(_ line: Data) async -> MCPJSONValue? {
    guard let request = try? MCPJSONValue.parse(line).value else {
      return Self.failure(id: .null, code: -32700, message: "Parse error")
    }
    if request.arrayValue != nil {
      return Self.failure(id: .null, code: -32600, message: "Batch requests are not supported")
    }
    let id = request["id"]
    guard request["jsonrpc"] == "2.0", let method = request["method"]?.stringValue,
          id == nil || id == .null || id?.stringValue != nil || id?.doubleValue != nil else {
      return Self.failure(id: .null, code: -32600, message: "Invalid Request")
    }
    guard let id else {
      if method == "notifications/initialized", hasCompletedInitializeRequest,
         request["params"] == nil || request["params"]?.objectValue != nil {
        identity.isInitialized = true
      }
      return nil
    }
    if let params = request["params"], params.objectValue == nil, params.arrayValue == nil {
      return Self.failure(id: id, code: -32602, message: "Invalid params")
    }

    switch method {
    case "initialize":
      guard !hasCompletedInitializeRequest, !isInitializing else {
        return Self.failure(id: id, code: -32002, message: "Already initialized")
      }
      guard let params = request["params"],
            let version = params["protocolVersion"]?.stringValue, !version.isEmpty,
            let name = params["clientInfo"]?["name"]?.stringValue, !name.isEmpty,
            let clientVersion = params["clientInfo"]?["version"]?.stringValue,
            params["capabilities"]?.objectValue != nil else {
        return Self.failure(id: id, code: -32602, message: "Invalid initialization parameters")
      }
      isInitializing = true
      let instructions = await host.serverInstructions()
      identity.reportedName = name
      identity.reportedVersion = clientVersion
      hasCompletedInitializeRequest = true
      isInitializing = false
      let negotiated = Self.supportedProtocolVersions.contains(version) ? version : Self.supportedProtocolVersions[0]
      return Self.success(id: id, result: [
        "protocolVersion": .string(negotiated),
        "capabilities": ["tools": ["listChanged": true]],
        "serverInfo": ["name": "mac-remote-workspace", "title": "Mac Remote Workspace", "version": .string(serverVersion)],
        "instructions": .string(instructions),
      ])
    case "ping":
      return Self.success(id: id, result: .object([]))
    case "tools/list", "tools/call":
      guard identity.isInitialized else {
        return Self.failure(id: id, code: -32002, message: "Server not initialized")
      }
      let tools = await host.toolDefinitions()
      if method == "tools/list" {
        return Self.success(id: id, result: ["tools": .array(tools.map(\.jsonValue))])
      }
      let params = request["params"]
      let arguments = params?["arguments"] ?? .object([])
      guard let name = params?["name"]?.stringValue, arguments.objectValue != nil,
            tools.contains(where: { $0.name == name }) else {
        return Self.failure(id: id, code: -32602, message: "Invalid tool name or arguments")
      }
      let result = await host.callTool(name, arguments: arguments, client: identity)
      return Self.success(id: id, result: result.jsonValue)
    default:
      return Self.failure(id: id, code: -32601, message: "Method not found")
    }
  }

  private static func success(id: MCPJSONValue, result: MCPJSONValue) -> MCPJSONValue {
    ["jsonrpc": "2.0", "id": id, "result": result]
  }

  private static func failure(id: MCPJSONValue, code: Int, message: String) -> MCPJSONValue {
    ["jsonrpc": "2.0", "id": id, "error": ["code": .number(String(code)), "message": .string(message)]]
  }
}
