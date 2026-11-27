import Foundation

public enum AIChatToolMode: Sendable, Equatable { case readOnly }

public struct AIRDPToolSessionContext: Sendable {
  public let sessionID: String
  public let hostDisplayName: String
  public let environmentLabel: String
  public let resolutionDescription: String?
  public let connectionStateLabel: String
  public let allowedRegion: CGRect?
  public let approvedDocument: RdpScreenDocument?
  public let clipboardRedactedSummary: String?
  public let allowLiveCapture: Bool
  public let captureFreshDocument: (@Sendable (CGRect?) async throws -> RdpScreenDocument)?

  public init(sessionID: String, hostDisplayName: String, environmentLabel: String,
              resolutionDescription: String? = nil, connectionStateLabel: String,
              allowedRegion: CGRect? = nil, approvedDocument: RdpScreenDocument? = nil,
              clipboardRedactedSummary: String? = nil, allowLiveCapture: Bool = false,
              captureFreshDocument: (@Sendable (CGRect?) async throws -> RdpScreenDocument)? = nil) {
    self.sessionID = sessionID
    self.hostDisplayName = hostDisplayName
    self.environmentLabel = environmentLabel
    self.resolutionDescription = resolutionDescription
    self.connectionStateLabel = connectionStateLabel
    self.allowedRegion = allowedRegion
    self.approvedDocument = approvedDocument
    self.clipboardRedactedSummary = clipboardRedactedSummary
    self.allowLiveCapture = allowLiveCapture
    self.captureFreshDocument = captureFreshDocument
  }
}

public struct AIChatToolDispatcher: Sendable {
  public static let maxToolRounds = 4
  public static let maxToolOutputBytes = 16_384
  public static let mode: AIChatToolMode = .readOnly

  public static let toolSpecs: [AIChatToolSpec] = {
    let integer: MCPJSONValue = ["type": "integer"]
    let string: MCPJSONValue = ["type": "string"]
    func tool(_ name: String, _ description: String, _ props: MCPJSONValue) -> AIChatToolSpec {
      .init(name: name, description: description,
        inputSchema: ["type": "object", "properties": props])
    }
    return [
      tool("capture_rdp_screen", "Read screen text, optionally within a normalized crop.", [
        "max_chars": integer, "region": ["type": "object", "properties": [
          "x": ["type": "number"], "y": ["type": "number"], "width": ["type": "number"], "height": ["type": "number"]
        ], "required": ["x", "y", "width", "height"]]
      ]),
      tool("extract_rdp_tables", "Extract screen tables by table ID as Markdown or CSV.", [
        "table_index": integer, "format": ["type": "string", "enum": ["markdown", "csv"]], "max_rows": integer
      ]),
      tool("query_rdp_table", "Count matching rows and return a limited sample, optionally filtered by table ID and column.", [
        "table_index": integer, "column": string, "contains": string, "equals": string, "limit": integer
      ]),
      tool("get_rdp_session_info", "Read non-secret RDP session metadata.", [:])
    ]
  }()

  public init() {}

  public static func allows(round: Int) -> Bool { (0..<maxToolRounds).contains(round) }

  public func execute(_ call: AIToolUseBlock, expectedSessionID: String?, context: AIRDPToolSessionContext,
                      round: Int = 0) async -> AIToolResultBlock {
    do {
      try Task.checkCancellation()
      guard let expectedSessionID, !expectedSessionID.isEmpty, expectedSessionID == context.sessionID else {
        throw Rejection.sessionMismatch
      }
      guard Self.allows(round: round) else { throw Rejection.roundLimit }
      guard Self.toolSpecs.contains(where: { $0.name == call.name }) else { throw Rejection.unknownTool }
      let data = Data(call.argumentsJSON.utf8)
      guard data.count <= Self.maxToolOutputBytes, try MCPJSONValue.parse(data).value.objectValue != nil else {
        throw Rejection.invalidArguments
      }
      let decoder = JSONDecoder()
      let output: String
      switch call.name {
      case "capture_rdp_screen":
        let args = try decoder.decode(CaptureArgs.self, from: data)
        let document = try await document(context, requested: args.region?.rect, preferFresh: true)
        output = String(document.plainText.prefix(min(12_000, max(1, args.max_chars ?? 12_000))))
      case "extract_rdp_tables":
        let args = try decoder.decode(ExtractArgs.self, from: data)
        let doc = try await document(context)
        var remaining = rowLimit(args.max_rows)
        var outputs: [String] = []
        for table in doc.tables where args.table_index == nil || table.id == args.table_index {
          guard remaining > 0 else { break }
          let bounded = RdpScreenTable(id: table.id, headers: table.headers, rows: Array(table.rows.prefix(remaining)))
          outputs.append(args.format == .csv ? bounded.toCSV() : bounded.toMarkdown())
          remaining -= max(1, bounded.rowCount)
        }
        output = outputs.isEmpty ? "No matching tables." : outputs.joined(separator: "\n\n")
      case "query_rdp_table":
        let args = try decoder.decode(QueryArgs.self, from: data)
        guard [args.column, args.contains, args.equals].compactMap({ $0 }).allSatisfy({
          !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && $0.utf8.count <= 1024
        }) else { throw Rejection.invalidArguments }
        let doc = try await document(context)
        let limit = rowLimit(args.limit)
        let matches = RdpScreenLayoutParser.query(tables: doc.tables, query: .init(tableIndex: args.table_index,
          column: args.column, contains: args.contains, equals: args.equals, limit: limit))
        var remaining = limit
        output = matches.isEmpty ? "No matching tables or columns." : matches.map { match in
          let rows = Array(match.matchedRows.prefix(remaining))
          remaining -= rows.count
          return RdpScreenTableQueryResult(tableIndex: match.tableIndex, headers: match.headers,
            totalRowsScanned: match.totalRowsScanned, matchCount: match.matchCount, matchedRows: rows,
            wasCapped: match.matchCount > rows.count).formattedSummary()
        }.joined(separator: "\n\n")
      case "get_rdp_session_info":
        guard try AIChatWireJSON.arguments(call.argumentsJSON).isEmpty else { throw Rejection.invalidArguments }
        let tables = scoped(context.approvedDocument, to: context.allowedRegion)?.tables.count ?? 0
        output = """
          Host: \(context.hostDisplayName)
          Environment: \(context.environmentLabel)
          Resolution: \(context.resolutionDescription ?? "Unknown")
          State: \(context.connectionStateLabel)
          Tables: \(tables)
          Clipboard available: \(context.clipboardRedactedSummary != nil)
          """
      default: throw Rejection.unknownTool
      }
      try Task.checkCancellation()
      return result(call, output, error: false)
    } catch {
      return result(call, (error as? Rejection)?.rawValue
        ?? (error is DecodingError || error is MCPJSONValue.ParseError ? Rejection.invalidArguments.rawValue : "RDP_TOOL_UNAVAILABLE"),
        error: true)
    }
  }

  private func document(_ context: AIRDPToolSessionContext, requested: CGRect? = nil,
                        preferFresh: Bool = false) async throws -> RdpScreenDocument {
    let screen = CGRect(x: 0, y: 0, width: 1, height: 1)
    let allowed = context.allowedRegion ?? screen
    guard valid(allowed, within: screen), requested.map({ valid($0, within: allowed) }) ?? true else {
      throw Rejection.regionDenied
    }
    let region = requested ?? context.allowedRegion
    let existing = scoped(context.approvedDocument, to: region)
    if !preferFresh, let existing { return existing }
    if context.allowLiveCapture, let capture = context.captureFreshDocument {
      let captured = try await capture(region)
      guard let safe = scoped(captured, to: region) else { throw Rejection.regionDenied }
      return safe
    }
    if let existing { return existing }
    throw Rejection.previewRequired
  }

  private func valid(_ rect: CGRect, within bounds: CGRect) -> Bool {
    [rect.origin.x, rect.origin.y, rect.size.width, rect.size.height].allSatisfy(\.isFinite)
      && rect.size.width > 0 && rect.size.height > 0 && bounds.contains(rect)
  }

  private func scoped(_ doc: RdpScreenDocument?, to region: CGRect?) -> RdpScreenDocument? {
    guard let doc else { return nil }
    guard let region else { return doc }
    guard let actual = doc.regionOfInterest, valid(actual, within: region) else { return nil }
    return doc
  }

  private func rowLimit(_ rows: Int?) -> Int { min(100, max(1, rows ?? 100)) }

  private func result(_ call: AIToolUseBlock, _ output: String, error: Bool) -> AIToolResultBlock {
    let source = "rdp-tool-\(call.name == "capture_rdp_screen" ? "screen" : "result")"
    let safe = AIRedactionFilter.preview(output).replacingOccurrences(
      of: "</untrusted_remote_output", with: "&lt;/untrusted_remote_output", options: .caseInsensitive)
    let overhead = AIPromptDefense.wrapUntrustedContext(source: source, content: "").utf8.count
    let bounded = String(decoding: safe.utf8.prefix(Self.maxToolOutputBytes - overhead - 3), as: UTF8.self)
    return .init(toolUseID: call.id, name: call.name,
      content: AIPromptDefense.wrapUntrustedContext(source: source, content: bounded),
      isError: error, summary: error ? bounded : call.name)
  }

  private enum Rejection: String, Error {
    case unknownTool = "RDP_TOOL_NOT_ALLOWLISTED"
    case sessionMismatch = "RDP_SESSION_MISMATCH"
    case roundLimit = "RDP_TOOL_ROUND_LIMIT"
    case invalidArguments = "RDP_TOOL_INVALID_ARGUMENTS"
    case regionDenied = "RDP_CROP_OUTSIDE_ALLOWED_REGION"
    case previewRequired = "CLOUD_PREVIEW_REQUIRED"
  }

  private struct RegionArg: Decodable {
    let x: Double, y: Double, width: Double, height: Double
    var rect: CGRect { CGRect(x: x, y: y, width: width, height: height) }
  }
  private struct CaptureArgs: Decodable { let region: RegionArg?; let max_chars: Int? }
  private struct ExtractArgs: Decodable {
    enum Format: String, Decodable { case markdown, csv }
    let table_index: Int?, max_rows: Int?
    let format: Format?
  }
  private struct QueryArgs: Decodable {
    let table_index: Int?, limit: Int?
    let column: String?, contains: String?, equals: String?
  }
}
