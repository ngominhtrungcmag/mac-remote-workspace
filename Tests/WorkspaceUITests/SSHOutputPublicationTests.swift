import AppCore
import Observation
import XCTest
@testable import MacRemoteWorkspace

final class SSHOutputPublicationTests: XCTestCase {
  @MainActor
  func testOutputIsBoundedAndDoesNotPublishChanges() {
    let host = HostRecord(id: "test", workspaceID: "workspace", displayName: "Host", address: "example.com", environment: .development, version: 1, protocols: ["ssh"])
    let model = SSHSessionViewModel(host: host)
    let changed = expectation(description: "Terminal output does not invalidate observation")
    changed.isInverted = true
    withObservationTracking {
      _ = model.terminalOutput
      _ = model.status
      _ = model.inputBuffer
      _ = model.localTunnels
      _ = model.tunnelError
      _ = model.newlySavedCredential
    } onChange: {
      changed.fulfill()
    }
    model.appendOutput(String(repeating: "a", count: 100_000))
    model.appendOutput("Permission denied")
    wait(for: [changed], timeout: 0.01)
    XCTAssertEqual(model.terminalOutput.count, 100_000)
    XCTAssertTrue(model.terminalOutput.hasSuffix("Permission denied"))
  }

  @MainActor
  func testInputChangesInvalidateObservation() {
    let host = HostRecord(id: "test", workspaceID: "workspace", displayName: "Host", address: "example.com", environment: .development, version: 1, protocols: ["ssh"])
    let model = SSHSessionViewModel(host: host)
    let changed = expectation(description: "Input changes invalidate observation")
    withObservationTracking {
      _ = model.inputBuffer
    } onChange: {
      changed.fulfill()
    }
    model.inputBuffer = "input"
    wait(for: [changed], timeout: 0.1)
  }

  @MainActor
  func testDrainTaskDoesNotRetainViewModelBetweenTicks() async throws {
    let host = HostRecord(id: "test", workspaceID: "workspace", displayName: "Host", address: "example.com", environment: .development, version: 1, protocols: ["ssh"])
    var model: SSHSessionViewModel? = SSHSessionViewModel(host: host)
    weak let releasedModel = model
    try await Task.sleep(for: .milliseconds(120))
    model = nil
    XCTAssertNil(releasedModel)
  }

}
