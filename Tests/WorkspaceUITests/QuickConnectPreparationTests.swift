import AppCore
import Foundation
import XCTest
@testable import MacRemoteWorkspace

final class QuickConnectPreparationTests: XCTestCase, @unchecked Sendable {
  private struct MissingClient: RdpClientLaunching {
    func isClientAvailable() -> Bool {
      XCTAssertFalse(Thread.isMainThread)
      return false
    }

    func launch(endpoint: String) async throws {
      XCTFail("Preparation must never launch a client")
    }
  }

  @MainActor
  func testSlowSourceLeavesMainActorResponsiveAndCachesMissingClient() async {
    let model = QuickConnectFormModel()
    let started = expectation(description: "Source started off main actor")
    let release = DispatchSemaphore(value: 0)
    let record = CredentialRefRecord(id: "fixture", label: "Fixture", kind: .password, keychainItemID: "fixture")
    let task = Task {
      await model.prepare(launcher: MissingClient()) {
        XCTAssertFalse(Thread.isMainThread)
        started.fulfill()
        release.wait()
        return [record]
      }
    }
    await fulfillment(of: [started], timeout: 2)
    XCTAssertTrue(model.isPreparing)
    XCTAssertTrue(model.credentialRefs.isEmpty)
    release.signal()
    await task.value
    XCTAssertFalse(model.isPreparing)
    XCTAssertFalse(model.isRdpClientAvailable)
    XCTAssertEqual(model.credentialRefs, [record])
    XCTAssertNil(model.preparationError)
  }

  @MainActor
  func testCancelDiscardsLatePreparationResult() async {
    let model = QuickConnectFormModel()
    let started = expectation(description: "Source started")
    let release = DispatchSemaphore(value: 0)
    let task = Task {
      await model.prepare(launcher: MissingClient()) {
        started.fulfill()
        release.wait()
        return [CredentialRefRecord(id: "late", label: "Late", kind: .password, keychainItemID: "fixture")]
      }
    }
    await fulfillment(of: [started], timeout: 2)
    task.cancel()
    release.signal()
    await task.value
    XCTAssertTrue(model.credentialRefs.isEmpty)
    XCTAssertNil(model.selectedCredentialID)
    XCTAssertNil(model.preparationError)
    XCTAssertTrue(model.isPreparing, "Cancelled preparation must not apply completion state")
  }

  @MainActor
  func testCredentialFailureIsVisibleAndClearsStaleSelection() async {
    let model = QuickConnectFormModel()
    model.updateCredentialRefs([
      CredentialRefRecord(id: "stale", label: "Stale", kind: .password, keychainItemID: "fixture")
    ])
    await model.prepare(launcher: MissingClient()) {
      throw CocoaError(.fileReadNoPermission)
    }
    XCTAssertFalse(model.isPreparing)
    XCTAssertTrue(model.credentialRefs.isEmpty)
    XCTAssertNil(model.selectedCredentialID)
    XCTAssertEqual(
      model.preparationError,
      AppLocalization.format(
        "Credential metadata unavailable: %1$@",
        AppLocalization.string("The operation could not be completed.")
      )
    )
  }
}
