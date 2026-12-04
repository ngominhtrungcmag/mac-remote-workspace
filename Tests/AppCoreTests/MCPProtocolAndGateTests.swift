import Foundation
import Testing
@testable import AppCore

struct MCPProtocolAndGateTests {
  @Test func strictJSONAndJSONC() throws {
    let input = #"{"z":1.200e+2,"a":-0}"#
    let parsed = try MCPJSONValue.parse(Data(input.utf8))
    #expect(parsed.value.compactText == input)
    #expect(parsed.value.objectValue?.map(\.key) == ["z", "a"])
    #expect(!parsed.usesJSONCExtensions)
    let jsonc = try MCPJSONValue.parse(Data("{/* block */\"a\": [1,], // line\n}".utf8), allowJSONC: true)
    #expect(jsonc.usesJSONCExtensions)
    #expect(jsonc.value == ["a": [1]])
    for invalid in [#"{"a":1,"\u0061":2}"#, "1e999", "01", "true false", "\"\u{1f}\"",
                    String(repeating: "[", count: 129) + String(repeating: "]", count: 129)] {
      #expect(throws: MCPJSONValue.ParseError.self) {
        try MCPJSONValue.parse(Data(invalid.utf8))
      }
    }
    #expect(throws: MCPJSONValue.ParseError.self) {
      try MCPJSONValue.parse(Data([0x22, 0xFF, 0x22]))
    }
    #expect(jsonc.value.prettyText == "{\n  \"a\": [\n    1\n  ]\n}\n")
  }

  @Test func sessionHandshakeAndDispatch() async {
    let session = MCPSession(executablePath: "/test/client", host: Host(), serverVersion: "1")
    let initialized = Data(#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#.utf8)
    let listRequest = Data(#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#.utf8)
    let callRequest = Data(#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"access_status"}}"#.utf8)
    #expect(await session.handle(initialized) == nil)
    for request in [listRequest, callRequest] {
      let response = await session.handle(request)
      #expect(response?["error"]?["code"] == -32002)
    }
    let batch = await session.handle(Data("[]".utf8))
    #expect(batch?["error"]?["code"] == -32600)
    let malformed = await session.handle(Data(#"{"id":1,"id":2}"#.utf8))
    #expect(malformed?["error"]?["code"] == -32700)
    let name = String(repeating: "x", count: 100)
    let initialize = await session.handle(Data(#"{"jsonrpc":"2.0","id":"init","method":"initialize","params":{"protocolVersion":"future","capabilities":{},"clientInfo":{"name":"\n\u001b\#(name)","version":"1"}}}"#.utf8))
    #expect(initialize?["id"] == "init")
    #expect(initialize?["result"]?["protocolVersion"] == "2025-06-18")
    let identity = await session.identity
    #expect(!identity.isInitialized)
    #expect(identity.reportedName == String(name.prefix(80)))
    for request in [listRequest, callRequest] {
      let response = await session.handle(request)
      #expect(response?["error"]?["code"] == -32002)
    }
    #expect(await session.handle(initialized) == nil)
    #expect(await session.identity.isInitialized)
    let list = await session.handle(listRequest)
    #expect(list?["result"]?["tools"]?.arrayValue?.first?["name"] == "access_status")
    let unknown = await session.handle(Data(#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"connect"}}"#.utf8))
    #expect(unknown?["error"]?["code"] == -32602)
    let allowed = await session.handle(callRequest)
    #expect(allowed?["result"]?["isError"] == false)
  }

  @Test func permissions() {
    let expected: [(String, Set<MCPCapability>)] = [
      ("access_status", []),
      ("sessions_list", [.sessionMetadata]), ("sessions_status", [.sessionMetadata]),
      ("ssh_propose_command", [.sessionMetadata, .sshPropose]),
      ("ssh_proposal_status", [.sessionMetadata, .sshPropose]),
      ("ssh_proposal_cancel", [.sessionMetadata, .sshPropose]),
      ("rdp_screenshot", [.sessionMetadata, .rdpSnapshot]),
    ] + ["rdp_lease_acquire", "rdp_lease_status", "rdp_lease_release", "rdp_click", "rdp_move_mouse", "rdp_scroll", "rdp_drag", "rdp_key", "rdp_type"].map {
      ($0, [.sessionMetadata, .rdpSnapshot, .rdpInput])
    }
    var enabled = GlobalPermissions(isEnabled: true, allowSSHPropose: true, allowRDPSnapshot: true, allowRDPInput: true)
    for (tool, capabilities) in expected {
      #expect(MCPToolGate.requiredCapabilities(for: tool) == capabilities)
      #expect(MCPToolGate.refusal(tool: tool, permissions: .init()) != nil)
      #expect(MCPToolGate.refusal(tool: tool, permissions: enabled) == nil)
      if capabilities.contains(.rdpInput) {
        #expect(MCPToolGate.category(for: tool) == .rdpInput)
        #expect(MCPToolGate.refusal(tool: tool, permissions: .init(isEnabled: true, allowRDPSnapshot: true)) != nil)
        #expect(MCPToolGate.refusal(tool: tool, permissions: .init(isEnabled: true, allowRDPInput: true)) != nil)
      }
      let ordinary = MCPToolGate.refusal(tool: tool, permissions: .init(isEnabled: true))
      #expect((ordinary == nil) == capabilities.isSubset(of: [.sessionMetadata]))
    }
    enabled.isEmergencyStopped = true
    for (tool, _) in expected {
      #expect((MCPToolGate.refusal(tool: tool, permissions: enabled) == nil) == (tool == "access_status"))
    }
    enabled.isEmergencyStopped = false
    for tool in ["connect", "ssh_exec", "unknown"] {
      #expect(MCPToolGate.requiredCapabilities(for: tool) == nil)
      #expect(MCPToolGate.refusal(tool: tool, permissions: enabled) != nil)
    }
  }

  @Test func supervisedRDPToolsAdvertiseStrictSchemas() async throws {
    let service = MCPAgentService(socketPath: "")
    let tools = await service.toolDefinitions().filter { MCPToolGate.category(for: $0.name) == .rdpInput }
    #expect(tools.count == 9)
    for tool in tools {
      let leaseOperation = tool.name.hasPrefix("rdp_lease_")
      let required = try #require(tool.inputSchema["required"]?.arrayValue)
      #expect(["sessionId", "epoch", "grantId"].allSatisfy { required.contains(.string($0)) })
      #expect(tool.inputSchema["additionalProperties"] == false)
      #expect(tool.annotations?.destructiveHint == !leaseOperation)
      #expect(tool.annotations?.readOnlyHint == (tool.name == "rdp_lease_status"))
      if !leaseOperation {
        #expect(["actionId", "leaseId", "observationId", "geometryGeneration", "contentGeneration"]
          .allSatisfy { required.contains(.string($0)) })
      }
    }
    let key = try #require(tools.first { $0.name == "rdp_key" })
    #expect(key.inputSchema["properties"]?["key"]?["enum"]?.arrayValue?.compactMap(\.stringValue)
      == MCPRDPKeyMapper.supportedKeyNames)
  }

  @Test func approvalsAreFIFOAndBoundToID() {
    var queue = MCPApprovalQueue<String>()
    let first = UUID()
    let second = UUID()
    let a = queue.enqueue(peerID: first, request: "a")
    let b = queue.enqueue(peerID: second, request: "b")
    let c = queue.enqueue(peerID: first, request: "c")
    let d = queue.enqueue(peerID: second, request: "d")
    #expect(queue.resolve(b) == nil)
    #expect(queue.resolve(a)?.request == "a")
    #expect(queue.resolve(a) == nil)
    #expect(queue.pending?.id == b)
    #expect(queue.cancel(peerID: first) == [c])
    #expect(queue.cancelAll() == [b, d])
    #expect(queue.pending == nil)
  }

  private struct Host: MCPToolHost {
    func toolDefinitions() async -> [MCPToolDefinition] {
      [.init(name: "access_status", description: "Status", inputSchema: ["type": "object"])]
    }

    func serverInstructions() async -> String { "Test host" }

    func callTool(_ name: String, arguments: MCPJSONValue, client: MCPClientIdentity) async -> MCPToolResult {
      .text("Ready")
    }
  }
}
