import AppCore
import Foundation
import XCTest
@testable import MacRemoteWorkspace

final class CommandSnippetsViewModelTests: XCTestCase {
  @MainActor
  func testScopeSelectionValidationAndSendGate() throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: directory) }
    let repo = try SQLiteHostRepository(databaseURL: directory.appendingPathComponent("metadata.sqlite"))
    defer { try? repo.close() }
    let workspace = try repo.createWorkspace(name: "Test")
    let group = try repo.createGroup(workspaceID: workspace.id, name: "Ops")
    let host = try repo.createHost(HostDraft(displayName: "Host", address: "host.example", environment: .development, workspaceID: workspace.id, groupID: group.id))
    let other = try repo.createHost(HostDraft(displayName: "Other", address: "other.example", environment: .development, workspaceID: workspace.id))
    let snippet = try repo.createCommandSnippet(CommandSnippetDraft(title: "Host", commandText: "whoami", scope: .host(host.id)))
    let shared = try repo.createCommandSnippet(CommandSnippetDraft(title: "Group", commandText: "uptime", scope: .group(group.id)))
    _ = try repo.createCommandSnippet(CommandSnippetDraft(title: "Other", commandText: "pwd", scope: .host(other.id)))
    var sent: [String] = []
    let model = CommandSnippetsViewModel(host: host, group: group, repository: repo, isSessionActive: { false }, sendToSession: { sent.append($0) })
    XCTAssertEqual(Set(model.snippets.map(\.id)), Set([snippet.id, shared.id]))
    model.selectedSnippetID = snippet.id
    model.reload()
    XCTAssertEqual(model.selectedSnippetID, snippet.id)
    for draft in [CommandSnippetDraft(title: " ", commandText: "whoami", scope: .host(host.id)), CommandSnippetDraft(title: "Name", commandText: " ", scope: .host(host.id))] {
      XCTAssertThrowsError(try model.save(draft, editing: nil))
      XCTAssertThrowsError(try model.save(draft, editing: snippet))
    }
    let review = try model.prepareReview(for: snippet)
    XCTAssertFalse(model.canSend)
    XCTAssertNotNil(model.confirm(review))
    XCTAssertTrue(sent.isEmpty)
    let wrongScope = CommandSnippetRecord(id: "wrong", title: "Wrong", commandText: "pwd", scope: .host(other.id), version: 1)
    XCTAssertThrowsError(try model.prepareReview(for: wrongScope))
    try model.delete(snippet)
    XCTAssertFalse(model.snippets.contains { $0.id == snippet.id })
    XCTAssertNotEqual(model.selectedSnippetID, snippet.id)
    try model.delete(shared)
    XCTAssertNil(model.selectedSnippetID)
  }
}
