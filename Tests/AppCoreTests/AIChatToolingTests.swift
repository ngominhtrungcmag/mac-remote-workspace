import Foundation
import XCTest
@testable import AppCore

final class AIChatToolingTests: XCTestCase {
  func testSplitDelimiters() {
    let input = "a < b <Untrusted_Remote_Output source=\"rdp-ocr\">screen</untrusted_remote_output>!<untrusted_remote_output/><untrusted_remote_output source=\"rdp\"/>"
      + "<untrusted_remote_output\n  source=\"rdp\">\nSafe answer <untr"
    for size in [1, 3, 17] {
      var filter = AIPromptDefense.StreamingTagFilter()
      var output = ""
      var rest = input[...]
      while !rest.isEmpty {
        output += filter.push(String(rest.prefix(size)))
        rest = rest.dropFirst(size)
      }
      XCTAssertEqual(output + filter.finish(), "a < b screen!\nSafe answer <untr")
    }
  }

  func testDelimiterDiscardLimit() {
    let malformed = "<untrusted_remote_output\r\n" + String(repeating: "x", count: 256)
    var filter = AIPromptDefense.StreamingTagFilter()
    XCTAssertEqual(filter.push(malformed), "")
    XCTAssertEqual(filter.push("Kept reply") + filter.finish(), "Kept reply")
    XCTAssertEqual(AIPromptDefense.stripLeakedDelimiters("<untrusted_remote_output\n  source=\"rdp"), "")
  }

}

extension AIChatToolingTests {
  func testPreflightAndAccess() {
    XCTAssertGreaterThan(AIChatPreflight.estimatedTokens("Điều trị"), AIChatPreflight.estimatedTokens("Treatmen"))
    XCTAssertEqual(AIChatPreflight.rejection(systemPrompt: "long system", message: "", history: "",
      tokenLimit: 2, replyReserve: 0), .systemPrompt)
    XCTAssertEqual(AIChatPreflight.rejection(systemPrompt: "", message: "long message", history: "",
      tokenLimit: 2, replyReserve: 0), .message)
    XCTAssertEqual(AIChatPreflight.rejection(systemPrompt: "", message: "", history: "long history",
      tokenLimit: 2, replyReserve: 0), .history)
    var gate = AIHostAccessGate()
    XCTAssertFalse(gate.allows(hostID: "host", sessionID: "session"))
    gate.approve(hostID: "host", sessionID: "session")
    XCTAssertTrue(gate.allows(hostID: "host", sessionID: "session"))
    XCTAssertTrue(gate.allows(hostID: "host", sessionID: "session")) // Same-turn continuation.
    gate.finishTurn(hostID: "host", sessionID: "session")
    XCTAssertFalse(gate.allows(hostID: "host", sessionID: "session"))
    gate.setPolicy(.alwaysAllow, hostID: "host")
    XCTAssertTrue(gate.allows(hostID: "host", sessionID: "new"))
    gate.setPolicy(.never, hostID: "host")
    XCTAssertFalse(gate.allows(hostID: "host", sessionID: "new"))
  }

  func testToolScopeAndTableQuery() async {
    let region = CGRect(x: 0.1, y: 0.1, width: 0.5, height: 0.5)
    let table = RdpScreenTable(id: 0, headers: ["Khoa"], rows: [["Khoa Ngoại"], ["Khoa Nội"], ["Khoa Ngoại"]])
    let document = RdpScreenDocument(tables: [table], paragraphs: [], plainText: "Screen",
      regionOfInterest: region, wasTruncated: false, hadRedactions: false, hadPIIMasking: false, lineCount: 3)
    let context = AIRDPToolSessionContext(sessionID: "session", hostDisplayName: "Host",
      environmentLabel: "Test", connectionStateLabel: "Connected", allowedRegion: region, approvedDocument: document)
    let dispatcher = AIChatToolDispatcher()
    func call(_ name: String, _ json: String = "{}", session: String = "session") async -> AIToolResultBlock {
      await dispatcher.execute(.init(id: "call", name: name, argumentsJSON: json), expectedSessionID: session, context: context)
    }
    let query = await call("query_rdp_table", #"{"column":"Khoa","equals":"Khoa Ngoại"}"#)
    XCTAssertFalse(query.isError)
    XCTAssertTrue(query.content.contains("Khoa Ngoại"))
    XCTAssertTrue(query.content.contains("2 of 3 rows matched"))
    XCTAssertFalse(query.content.contains("Khoa Nội"))
    let csv = await call("extract_rdp_tables", #"{"format":"csv"}"#)
    XCTAssertTrue(csv.content.contains("Khoa Nội"))
    let markdown = await call("extract_rdp_tables")
    XCTAssertTrue(markdown.content.contains("| Khoa |"))
    let info = await call("get_rdp_session_info")
    XCTAssertTrue(info.content.contains("Connected"))
    for result in [
      await call("send_keys"), await call("get_rdp_session_info", session: "wrong"),
      await call("capture_rdp_screen", #"{"region":{"x":0,"y":0,"width":1,"height":1}}"#),
      await call("capture_rdp_screen", #"{"region":{"x":0.2,"y":0.2,"width":0.1,"height":0.1}}"#)
    ] {
      XCTAssertTrue(result.isError)
    }
  }
}

extension AIChatToolingTests {
  func testLiveCaptureIsConfinedAndCapped() async {
    let allowed = CGRect(x: 0.1, y: 0.1, width: 0.5, height: 0.5)
    let requested = CGRect(x: 0.2, y: 0.2, width: 0.1, height: 0.1)
    let call = AIToolUseBlock(id: "capture", name: "capture_rdp_screen",
      argumentsJSON: #"{"region":{"x":0.2,"y":0.2,"width":0.1,"height":0.1}}"#)
    let dispatcher = AIChatToolDispatcher()
    let capture: @Sendable (CGRect?) async throws -> RdpScreenDocument = { region in
      XCTAssertEqual(region, requested)
      return RdpScreenDocument(tables: [], paragraphs: [], plainText: "password=CANARY " + String(repeating: "界", count: 10_000),
        regionOfInterest: region, wasTruncated: false, hadRedactions: false, hadPIIMasking: false, lineCount: 1)
    }
    let context = AIRDPToolSessionContext(sessionID: "session", hostDisplayName: "Host",
      environmentLabel: "Test", connectionStateLabel: "Connected", allowedRegion: allowed,
      allowLiveCapture: true, captureFreshDocument: capture)
    let result = await dispatcher.execute(call, expectedSessionID: "session", context: context)
    XCTAssertFalse(result.isError)
    XCTAssertLessThanOrEqual(result.content.utf8.count, AIChatToolDispatcher.maxToolOutputBytes)
    XCTAssertTrue(result.content.hasPrefix("<untrusted_remote_output"))
    XCTAssertTrue(result.content.hasSuffix("</untrusted_remote_output>"))
    XCTAssertFalse(result.content.contains("CANARY"))
    let denied = await dispatcher.execute(call, expectedSessionID: "session", context: context,
      round: AIChatToolDispatcher.maxToolRounds)
    XCTAssertTrue(denied.isError)
    let cloud = AIRDPToolSessionContext(sessionID: "session", hostDisplayName: "Host",
      environmentLabel: "Test", connectionStateLabel: "Connected", allowedRegion: allowed,
      captureFreshDocument: { _ in XCTFail("Cloud cannot capture"); throw AIProviderError.invalidInput })
    let blocked = await dispatcher.execute(call, expectedSessionID: "session", context: cloud)
    XCTAssertTrue(blocked.isError)
    XCTAssertTrue(blocked.content.contains("CLOUD_PREVIEW_REQUIRED"))
  }

  func testCapabilitiesAndSlashCommands() {
    let unknown = AIModelCapabilities.resolve(for: .init(name: "Unknown", kind: .localOpenAICompatible, modelName: "custom"))
    XCTAssertEqual(unknown.modalities, [.text])
    XCTAssertFalse(unknown.supportsToolUse)
    let known = AIModelCapabilities.resolve(for: .init(name: "Known", kind: .openRouter, modelName: "openai/gpt-4o"))
    XCTAssertTrue(known.supportsImages)
    XCTAssertTrue(known.supportsToolUse)
    XCTAssertEqual(AISlashCommand.parse("/count Khoa Ngoại")?.body, "Khoa Ngoại")
    XCTAssertEqual(AISlashCommand.match(prefix: "/sc"), [.screen])
  }
}
