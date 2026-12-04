import Darwin
import Foundation
import Metal
import os
import XCTest

@testable import AppCore

final class RdpHelperProcessTests: XCTestCase {
  func testStalledWriterPreemptsQueuedMCPInputBeforeLocalInput() throws {
    var fds: [Int32] = [0, 0]
    XCTAssertEqual(socketpair(AF_UNIX, SOCK_STREAM, 0, &fds), 0)
    let receiver = RdpHelperChannel(fd: fds[1])
    let channel = RdpHelperChannel(fd: fds[0])
    let started = DispatchSemaphore(value: 0)
    let unblock = DispatchSemaphore(value: 0)
    let press = RdpHelperMessage.unicodeKey(codeUnit: 65, isKeyUp: false)
    let release = RdpHelperMessage.unicodeKey(codeUnit: 65, isKeyUp: true)
    let dropped = RdpHelperMessage.unicodeKey(codeUnit: 66, isKeyUp: false)
    let local = RdpHelperMessage.key(scancode: 0x1E, isExtended: false, isKeyUp: false)
    let helper = makeTestHelper(channel: channel) { message in
      if message == press {
        started.signal()
        XCTAssertEqual(unblock.wait(timeout: .now() + 3), .success)
      }
      return channel.send(message)
    }
    defer {
      channel.close()
      receiver.close()
    }
    let fence = helper.issueMCPFenceGeneration()
    let inFlight = expectation(description: "in-flight batch was uncertain")
    let queued = expectation(description: "queued batch never began writing")
    helper.sendMCPInput([press, release], fenceGeneration: fence) {
      XCTAssertEqual($0, .uncertain)
      inFlight.fulfill()
    }
    XCTAssertEqual(started.wait(timeout: .now() + 3), .success)
    helper.sendMCPInput([dropped], fenceGeneration: fence) {
      XCTAssertEqual($0, .notDispatched)
      queued.fulfill()
    }
    XCTAssertTrue(helper.preemptMCPInput(cleanup: [release]))
    helper.sendKey(.init(scancode: 0x1E))
    let barrier = expectation(description: "local input followed cleanup")
    DispatchQueue.global().async {
      XCTAssertEqual(try? receiver.receive(), press)
      XCTAssertEqual(try? receiver.receive(), .cleanupInput(id: 1, messages: [release]))
      XCTAssertEqual(try? receiver.receive(), local)
      barrier.fulfill()
    }
    unblock.signal()
    wait(for: [inFlight, queued, barrier], timeout: 3)
  }

  func testWriteFenceAbortsBatchAndPreservesRejection() throws {
    for rejection in [RdpInputDispatchOutcome.staleObservation, .unauthorized] {
      for writesBeforeRejection in 0...1 {
        var fds: [Int32] = [0, 0]
        XCTAssertEqual(socketpair(AF_UNIX, SOCK_STREAM, 0, &fds), 0)
        let channel = RdpHelperChannel(fd: fds[0])
        defer { channel.close(); close(fds[1]) }
        let writes = OSAllocatedUnfairLock(initialState: 0)
        let fenceCalls = OSAllocatedUnfairLock(initialState: 0)
        let helper = makeTestHelper(channel: channel) { _ in
          writes.withLock { $0 += 1 }
          return true
        }
        let done = expectation(description: "batch completed")
        let key = RdpHelperMessage.unicodeKey(codeUnit: 65, isKeyUp: false)
        helper.sendMCPInput([key, key, key], fenceGeneration: helper.issueMCPFenceGeneration(), beforeWrite: { _, commit in
          let call = fenceCalls.withLock { count in
            count += 1
            return count
          }
          return commit { call > writesBeforeRejection ? rejection : nil }
        }) { outcome in
          XCTAssertEqual(outcome, writesBeforeRejection == 0 ? rejection : .uncertain)
          done.fulfill()
        }
        wait(for: [done], timeout: 3)
        XCTAssertEqual(fenceCalls.withLock { $0 }, writesBeforeRejection + 1)
        XCTAssertEqual(writes.withLock { $0 }, writesBeforeRejection)
      }
    }
  }

  func testCleanupDoesNotConsumeNormalQueueCapacity() throws {
    var fds: [Int32] = [0, 0]
    XCTAssertEqual(socketpair(AF_UNIX, SOCK_STREAM, 0, &fds), 0)
    let channel = RdpHelperChannel(fd: fds[0])
    let receiver = RdpHelperChannel(fd: fds[1])
    defer { channel.close(); receiver.close() }
    let marker = RdpHelperMessage.resize(width: 200, height: 200, scaleFactor: 100)
    let queued = RdpHelperMessage.key(scancode: 0x1D, isExtended: false, isKeyUp: false)
    let release = RdpHelperMessage.key(scancode: 0x1D, isExtended: false, isKeyUp: true)
    let local = RdpHelperMessage.key(scancode: 0x1E, isExtended: false, isKeyUp: false)
    let began = DispatchSemaphore(value: 0)
    let unblock = DispatchSemaphore(value: 0)
    defer { unblock.signal() }
    let helper = makeTestHelper(channel: channel) { message in
      if message == marker {
        began.signal()
        XCTAssertEqual(unblock.wait(timeout: .now() + 3), .success)
      }
      return channel.send(message)
    }
    helper.resize(.init(width: 200, height: 200))
    XCTAssertEqual(began.wait(timeout: .now() + 3), .success)
    for _ in 0..<(RdpHelperProcess.maxPendingMessages - 1) { helper.sendKey(.init(scancode: 0x1D)) }
    XCTAssertTrue(helper.preemptMCPInput(cleanup: [release]))
    helper.sendKey(.init(scancode: 0x1E))

    XCTAssertFalse(helper.outgoingClosedForTesting)
    let drained = expectation(description: "Accepted cleanup and the final normal input reach the channel")
    DispatchQueue.global().async {
      defer { drained.fulfill() }
      guard (try? receiver.receive()) == marker else { return XCTFail("Expected stalled resize") }
      for _ in 0..<(RdpHelperProcess.maxPendingMessages - 1) {
        guard (try? receiver.receive()) == queued else { return XCTFail("Expected queued key") }
      }
      XCTAssertEqual(try? receiver.receive(), .cleanupInput(id: 1, messages: [release]))
      XCTAssertEqual(try? receiver.receive(), local)
    }
    unblock.signal()
    wait(for: [drained], timeout: 3)
  }

  func testLocalPointerMovesCoalesceAndDropWithoutClosingOutgoing() throws {
    var fds: [Int32] = [0, 0]
    XCTAssertEqual(socketpair(AF_UNIX, SOCK_STREAM, 0, &fds), 0)
    let channel = RdpHelperChannel(fd: fds[0])
    let receiver = RdpHelperChannel(fd: fds[1])
    defer { channel.close(); receiver.close() }
    let marker = RdpHelperMessage.resize(width: 200, height: 200, scaleFactor: 100)
    let queued = RdpHelperMessage.key(scancode: 0x1D, isExtended: false, isKeyUp: false)
    let began = DispatchSemaphore(value: 0)
    let unblock = DispatchSemaphore(value: 0)
    defer { unblock.signal() }
    let helper = makeTestHelper(channel: channel) { message in
      if message == marker {
        began.signal()
        XCTAssertEqual(unblock.wait(timeout: .now() + 3), .success)
      }
      return channel.send(message)
    }
    helper.resize(.init(width: 200, height: 200))
    XCTAssertEqual(began.wait(timeout: .now() + 3), .success)
    for i in UInt16(0)..<300 {
      helper.sendPointer(x: i, y: i, buttonFlags: 0)
    }
    XCTAssertFalse(helper.outgoingClosedForTesting)

    for _ in 0..<(RdpHelperProcess.maxPendingMessages - 1) {
      helper.sendKey(.init(scancode: 0x1D))
    }
    helper.sendPointer(x: 300, y: 300, buttonFlags: 0)
    XCTAssertFalse(helper.outgoingClosedForTesting)

    let drained = expectation(description: "The coalesced move and all queued keys reach the channel")
    DispatchQueue.global().async {
      defer { drained.fulfill() }
      guard (try? receiver.receive()) == marker else { return XCTFail("Expected stalled resize") }
      guard (try? receiver.receive()) == .pointer(x: 299, y: 299, buttonFlags: 0) else {
        return XCTFail("Expected final coalesced pointer move")
      }
      for _ in 0..<(RdpHelperProcess.maxPendingMessages - 1) {
        guard (try? receiver.receive()) == queued else { return XCTFail("Expected queued key") }
      }
    }
    unblock.signal()
    wait(for: [drained], timeout: 3)
  }

  func testCleanupCallbackSaturationClosesOutgoing() async throws {
    try await checkCleanupSaturation(callbackCap: true)
  }

  func testCleanupHeadroomSaturationClosesOutgoing() async throws {
    try await checkCleanupSaturation(callbackCap: false)
  }

  private func checkCleanupSaturation(callbackCap: Bool) async throws {
    let session = makeTestSession()
    var fds: [Int32] = [0, 0]
    XCTAssertEqual(socketpair(AF_UNIX, SOCK_STREAM, 0, &fds), 0)
    let channel = RdpHelperChannel(fd: fds[0])
    let receiver = RdpHelperChannel(fd: fds[1])
    defer { channel.close(); receiver.close() }
    let release = RdpHelperMessage.key(scancode: 0x1D, isExtended: false, isKeyUp: true)
    let marker = RdpHelperMessage.resize(width: 200, height: 200, scaleFactor: 100)
    let began = DispatchSemaphore(value: 0)
    let unblock = DispatchSemaphore(value: 0)
    defer { unblock.signal() }
    let cleanupWrites = DispatchSemaphore(value: 0)
    let helper = makeTestHelper(channel: channel) { message in
      if message == marker {
        began.signal()
        _ = unblock.wait(timeout: .now() + 3)
      } else if case .cleanupInput = message {
        cleanupWrites.signal()
      }
      return channel.send(message)
    }
    session.attachTestHelper(helper)
    session.deliverTestFrame(.init(width: 2, height: 2, bytesPerRow: 8, data: Data(count: 16)))
    let snapshot = try XCTUnwrap(session.latestFrameSnapshot())
    let fence = try XCTUnwrap(session.acquireMCPInputFence())
    let press = RdpHelperMessage.key(scancode: 0x1D, isExtended: false, isKeyUp: false)
    let outcome = await session.dispatchMCPInput([press], fenceGeneration: fence,
      expectedGeometryGeneration: snapshot.geometryGeneration, expectedContentGeneration: snapshot.contentGeneration,
      withAuthorizationFence: { $0({ nil }) })
    XCTAssertEqual(outcome, .dispatched)
    XCTAssertEqual(try receiver.receive(), press)

    let resolutions = OSAllocatedUnfairLock(initialState: [RdpInputDispatchOutcome]())
    let record: @Sendable (RdpInputDispatchOutcome) -> Void = { outcome in
      resolutions.withLock { $0.append(outcome) }
    }
    let cleanupCount = callbackCap ? 256 : 16
    if callbackCap {
      for _ in 0..<cleanupCount {
        XCTAssertTrue(helper.preemptMCPInput(cleanup: [release], onCleanupOutcome: record))
        XCTAssertEqual(cleanupWrites.wait(timeout: .now() + 3), .success)
        guard case .cleanupInput? = try receiver.receive() else { return XCTFail("Expected cleanup envelope") }
      }
    }
    helper.resize(.init(width: 200, height: 200))
    XCTAssertEqual(began.wait(timeout: .now() + 3), .success)
    let queued = OSAllocatedUnfairLock<RdpInputDispatchOutcome?>(initialState: nil)
    if callbackCap {
      helper.sendMCPInput([press], fenceGeneration: helper.issueMCPFenceGeneration()) { outcome in
        queued.withLock { $0 = outcome }
      }
      XCTAssertNil(queued.withLock { $0 })
    } else {
      for _ in 0..<cleanupCount {
        guard helper.preemptMCPInput(cleanup: [release], onCleanupOutcome: record) else {
          return XCTFail("Cleanup must use reserved capacity")
        }
      }
    }
    XCTAssertFalse(session.preemptMCPInputAndReleaseHeld())
    XCTAssertTrue(helper.outgoingClosedForTesting)
    if callbackCap { XCTAssertEqual(queued.withLock { $0 }, .notDispatched) }
    XCTAssertTrue(session.isControlCleanupLocked)
    guard resolutions.withLock({ $0 }) == Array(repeating: .uncertain, count: cleanupCount) else {
      return XCTFail("Outstanding cleanup callbacks must resolve as uncertain")
    }
    helper.sendKey(.init(scancode: 0x1E))
    unblock.signal()
    let closed = expectation(description: "Termination closes IPC without forwarding queued or later local input")
    DispatchQueue.global().async {
      // The stalled resize may cross the write boundary before termination closes IPC.
      let first = try? receiver.receive()
      if first == marker { XCTAssertNil(try? receiver.receive()) }
      else { XCTAssertNil(first) }
      closed.fulfill()
    }
    await fulfillment(of: [closed], timeout: 3)
  }

  func testResizeHidesOldFramesUntilNewDimensionsArrive() throws {
    let session = makeTestSession()
    let old = RdpFramebuffer(width: 2, height: 2, bytesPerRow: 8, pixelFormat: .bgra8Unorm, data: Data(count: 16))
    let new = RdpFramebuffer(width: 202, height: 200, bytesPerRow: 808, pixelFormat: .bgra8Unorm, data: Data(count: 161_600))
    var fds: [Int32] = [0, 0]
    XCTAssertEqual(socketpair(AF_UNIX, SOCK_STREAM, 0, &fds), 0)
    let channel = RdpHelperChannel(fd: fds[0])
    let receiver = RdpHelperChannel(fd: fds[1])
    defer {
      channel.close()
      receiver.close()
    }
    let helper = makeTestHelper(channel: channel, send: { channel.send($0) })
    session.attachTestHelper(helper)
    session.deliverTestFrame(old)
    let before = try XCTUnwrap(session.latestFrameSnapshot())
    session.updateResolution(.init(width: 201, height: 200))
    XCTAssertNil(session.latestFrameSnapshot())
    session.deliverTestFrame(old)
    XCTAssertNil(session.latestFrameSnapshot())
    helper.sendKey(.init(scancode: 0x1D))
    let drained = expectation(description: "Writer finished the resize and reached the sentinel")
    DispatchQueue.global().async {
      defer { drained.fulfill() }
      XCTAssertEqual(try? receiver.receive(), .resize(width: 202, height: 200, scaleFactor: 100))
      XCTAssertEqual(try? receiver.receive(), .key(scancode: 0x1D, isExtended: false, isKeyUp: false))
    }
    wait(for: [drained], timeout: 3)
    session.deliverTestFrame(new)
    let after = try XCTUnwrap(session.latestFrameSnapshot())
    XCTAssertEqual(after.frame.width, 202)
    XCTAssertEqual(after.geometryGeneration, before.geometryGeneration + 1)
    XCTAssertEqual(after.contentGeneration, before.contentGeneration + 1)
  }

  func testScaleOnlyDisplayChangeRejectsBufferedOldScaleFrameUntilSettle() throws {
    let session = makeTestSession()
    let clock = OSAllocatedUnfairLock<UInt64>(initialState: 1_000_000_000)
    session.resizeClockForTesting = { clock.withLock { $0 } }
    var fds: [Int32] = [0, 0]
    XCTAssertEqual(socketpair(AF_UNIX, SOCK_STREAM, 0, &fds), 0)
    let channel = RdpHelperChannel(fd: fds[0])
    let receiver = RdpHelperChannel(fd: fds[1])
    defer { channel.close(); receiver.close() }
    let marker = RdpHelperMessage.key(scancode: 0x1D, isExtended: false, isKeyUp: false)
    let sentinel = RdpHelperMessage.key(scancode: 0x1D, isExtended: false, isKeyUp: true)
    let began = DispatchSemaphore(value: 0)
    let unblock = DispatchSemaphore(value: 0)
    defer { unblock.signal() }
    let helper = makeTestHelper(channel: channel) { message in
      if message == marker {
        began.signal()
        XCTAssertEqual(unblock.wait(timeout: .now() + 3), .success)
      }
      return channel.send(message)
    }
    session.attachTestHelper(helper)

    let frame = RdpFramebuffer(width: 800, height: 600, bytesPerRow: 3200, data: Data(count: 1_920_000))
    session.deliverTestFrame(frame)
    let before = try XCTUnwrap(session.latestFrameSnapshot())
    let resolution = RdpDisplayResolution(width: 800, height: 600, scaleFactor: 200)
    helper.sendKey(.init(scancode: 0x1D))
    guard began.wait(timeout: .now() + 3) == .success else { return XCTFail("Writer did not stall") }
    session.updateResolution(resolution)
    clock.withLock { $0 += 5_000_000_000 }
    XCTAssertNil(session.latestFrameSnapshot())
    session.deliverTestFrame(frame)
    XCTAssertNil(session.latestFrameSnapshot())

    helper.sendKey(.init(scancode: 0x1D, isKeyUp: true))
    let drained = expectation(description: "Writer finished the resize and reached the sentinel")
    DispatchQueue.global().async {
      defer { drained.fulfill() }
      XCTAssertEqual(try? receiver.receive(), marker)
      XCTAssertEqual(try? receiver.receive(), .resize(width: 800, height: 600, scaleFactor: 200))
      XCTAssertEqual(try? receiver.receive(), sentinel)
    }
    unblock.signal()
    wait(for: [drained], timeout: 3)
    session.deliverTestFrame(frame)
    XCTAssertNil(session.latestFrameSnapshot())

    clock.withLock { $0 += 2_000_000_000 }
    session.deliverTestFrame(frame)
    let after = try XCTUnwrap(session.latestFrameSnapshot())
    XCTAssertEqual(after.geometryGeneration, before.geometryGeneration + 2)
    session.updateResolution(resolution)
    XCTAssertEqual(session.latestFrameSnapshot()?.geometryGeneration, after.geometryGeneration)
  }

  func testBounceBackResizeRejectsBufferedFrameWhileQueuedUntilSettle() throws {
    let session = makeTestSession()
    let clock = OSAllocatedUnfairLock<UInt64>(initialState: 1_000_000_000)
    session.resizeClockForTesting = { clock.withLock { $0 } }
    var fds: [Int32] = [0, 0]
    XCTAssertEqual(socketpair(AF_UNIX, SOCK_STREAM, 0, &fds), 0)
    let channel = RdpHelperChannel(fd: fds[0])
    let receiver = RdpHelperChannel(fd: fds[1])
    defer { channel.close(); receiver.close() }
    let marker = RdpHelperMessage.key(scancode: 0x1D, isExtended: false, isKeyUp: false)
    let sentinel = RdpHelperMessage.key(scancode: 0x1D, isExtended: false, isKeyUp: true)
    let began = DispatchSemaphore(value: 0)
    let unblock = DispatchSemaphore(value: 0)
    defer { unblock.signal() }
    let helper = makeTestHelper(channel: channel) { message in
      if message == marker {
        began.signal()
        XCTAssertEqual(unblock.wait(timeout: .now() + 3), .success)
      }
      return channel.send(message)
    }
    session.attachTestHelper(helper)

    let frame = RdpFramebuffer(width: 800, height: 600, bytesPerRow: 3200, data: Data(count: 1_920_000))
    session.deliverTestFrame(frame)
    let before = try XCTUnwrap(session.latestFrameSnapshot())
    let resolution = RdpDisplayResolution(width: 800, height: 600, scaleFactor: 100)
    helper.sendKey(.init(scancode: 0x1D))
    guard began.wait(timeout: .now() + 3) == .success else { return XCTFail("Writer did not stall") }
    session.updateResolution(.init(width: 1000, height: 700, scaleFactor: 100))
    session.updateResolution(resolution)
    session.deliverTestFrame(frame)
    XCTAssertNil(session.latestFrameSnapshot())

    clock.withLock { $0 += 5_000_000_000 }
    XCTAssertNil(session.latestFrameSnapshot())
    session.deliverTestFrame(frame)
    XCTAssertNil(session.latestFrameSnapshot())

    helper.sendKey(.init(scancode: 0x1D, isKeyUp: true))
    let drained = expectation(description: "Writer finished the resize and reached the sentinel")
    DispatchQueue.global().async {
      defer { drained.fulfill() }
      XCTAssertEqual(try? receiver.receive(), marker)
      XCTAssertEqual(try? receiver.receive(), .resize(width: 1000, height: 700, scaleFactor: 100))
      XCTAssertEqual(try? receiver.receive(), .resize(width: 800, height: 600, scaleFactor: 100))
      XCTAssertEqual(try? receiver.receive(), sentinel)
    }
    unblock.signal()
    wait(for: [drained], timeout: 3)
    session.deliverTestFrame(frame)
    XCTAssertNil(session.latestFrameSnapshot())

    clock.withLock { $0 += 2_000_000_000 }
    session.deliverTestFrame(frame)
    let after = try XCTUnwrap(session.latestFrameSnapshot())
    XCTAssertEqual(after.frame.width, 800)
    XCTAssertEqual(after.frame.height, 600)
    XCTAssertGreaterThan(after.geometryGeneration, before.geometryGeneration)
  }

  func testTargetSizedFrameBeforeResizeSendRequiresPostSendSettle() throws {
    let session = makeTestSession()
    let clock = OSAllocatedUnfairLock<UInt64>(initialState: 1_000_000_000)
    session.resizeClockForTesting = { clock.withLock { $0 } }
    var fds: [Int32] = [0, 0]
    XCTAssertEqual(socketpair(AF_UNIX, SOCK_STREAM, 0, &fds), 0)
    let channel = RdpHelperChannel(fd: fds[0])
    let receiver = RdpHelperChannel(fd: fds[1])
    defer { channel.close(); receiver.close() }
    let marker = RdpHelperMessage.key(scancode: 0x1D, isExtended: false, isKeyUp: false)
    let sentinel = RdpHelperMessage.key(scancode: 0x1D, isExtended: false, isKeyUp: true)
    let began = DispatchSemaphore(value: 0)
    let unblock = DispatchSemaphore(value: 0)
    defer { unblock.signal() }
    let helper = makeTestHelper(channel: channel) { message in
      if message == marker {
        began.signal()
        XCTAssertEqual(unblock.wait(timeout: .now() + 3), .success)
      }
      return channel.send(message)
    }
    session.attachTestHelper(helper)

    let initialFrame = RdpFramebuffer(width: 200, height: 200, bytesPerRow: 800, data: Data(count: 160_000))
    let targetFrame = RdpFramebuffer(width: 400, height: 300, bytesPerRow: 1600, data: Data(count: 480_000))
    session.deliverTestFrame(initialFrame)
    let before = try XCTUnwrap(session.latestFrameSnapshot())
    helper.sendKey(.init(scancode: 0x1D))
    guard began.wait(timeout: .now() + 3) == .success else { return XCTFail("Writer did not stall") }
    session.updateResolution(.init(width: 400, height: 300, scaleFactor: 100))
    session.deliverTestFrame(targetFrame)
    XCTAssertNil(session.latestFrameSnapshot())

    helper.sendKey(.init(scancode: 0x1D, isKeyUp: true))
    let drained = expectation(description: "Writer finished the resize and reached the sentinel")
    DispatchQueue.global().async {
      defer { drained.fulfill() }
      XCTAssertEqual(try? receiver.receive(), marker)
      XCTAssertEqual(try? receiver.receive(), .resize(width: 400, height: 300, scaleFactor: 100))
      XCTAssertEqual(try? receiver.receive(), sentinel)
    }
    unblock.signal()
    wait(for: [drained], timeout: 3)
    session.deliverTestFrame(targetFrame)
    XCTAssertNil(session.latestFrameSnapshot())

    clock.withLock { $0 += 2_000_000_000 }
    session.deliverTestFrame(targetFrame)
    let after = try XCTUnwrap(session.latestFrameSnapshot())
    XCTAssertEqual(after.frame.width, 400)
    XCTAssertEqual(after.frame.height, 300)
    XCTAssertGreaterThan(after.geometryGeneration, before.geometryGeneration)
  }

  func testIdleDesktopRecoversFallbackFrameAfterResizeSettleDeadline() throws {
    let session = makeTestSession()
    let clock = OSAllocatedUnfairLock<UInt64>(initialState: 1_000_000_000)
    session.resizeClockForTesting = { clock.withLock { $0 } }
    var fds: [Int32] = [0, 0]
    XCTAssertEqual(socketpair(AF_UNIX, SOCK_STREAM, 0, &fds), 0)
    let channel = RdpHelperChannel(fd: fds[0])
    let receiver = RdpHelperChannel(fd: fds[1])
    defer { channel.close(); receiver.close() }
    let marker = RdpHelperMessage.key(scancode: 0x1D, isExtended: false, isKeyUp: false)
    let sentinel = RdpHelperMessage.key(scancode: 0x1D, isExtended: false, isKeyUp: true)
    let began = DispatchSemaphore(value: 0)
    let unblock = DispatchSemaphore(value: 0)
    defer { unblock.signal() }
    let helper = makeTestHelper(channel: channel) { message in
      if message == marker {
        began.signal()
        XCTAssertEqual(unblock.wait(timeout: .now() + 3), .success)
      }
      return channel.send(message)
    }
    session.attachTestHelper(helper)

    let initialFrame = RdpFramebuffer(width: 200, height: 200, bytesPerRow: 800, data: Data(count: 160_000))
    session.deliverTestFrame(initialFrame)
    let before = try XCTUnwrap(session.latestFrameSnapshot())
    helper.sendKey(.init(scancode: 0x1D))
    guard began.wait(timeout: .now() + 3) == .success else { return XCTFail("Writer did not stall") }
    session.updateResolution(.init(width: 400, height: 300, scaleFactor: 100))
    XCTAssertNil(session.latestFrameSnapshot())

    clock.withLock { $0 += 2_000_000_000 }
    XCTAssertNil(session.latestFrameSnapshot())
    helper.sendKey(.init(scancode: 0x1D, isKeyUp: true))
    let drained = expectation(description: "Writer finished the resize and reached the sentinel")
    DispatchQueue.global().async {
      defer { drained.fulfill() }
      XCTAssertEqual(try? receiver.receive(), marker)
      XCTAssertEqual(try? receiver.receive(), .resize(width: 400, height: 300, scaleFactor: 100))
      XCTAssertEqual(try? receiver.receive(), sentinel)
    }
    unblock.signal()
    wait(for: [drained], timeout: 3)
    XCTAssertNil(session.latestFrameSnapshot())

    clock.withLock { $0 += 2_000_000_000 }
    let after = try XCTUnwrap(session.latestFrameSnapshot())
    XCTAssertEqual(after.frame.width, 200)
    XCTAssertEqual(after.frame.height, 200)
    XCTAssertGreaterThan(after.geometryGeneration, before.geometryGeneration)
    XCTAssertNil(session.withConnectedFrame(matchingGeometryGeneration: before.geometryGeneration) { 1 })
    XCTAssertEqual(session.withConnectedFrame(matchingGeometryGeneration: after.geometryGeneration) { 1 }, 1)
    let fence = try XCTUnwrap(session.acquireMCPInputFence(expectedLocalInputGeneration: nil))
    let checkedInput = expectation(description: "MCP dispatch checked both frame generations")
    let dispatch = Task {
      defer { checkedInput.fulfill() }
      for (geometry, expected) in [(before.geometryGeneration, RdpInputDispatchOutcome.staleObservation),
                                   (after.geometryGeneration, .dispatched)] {
        let outcome = await session.dispatchMCPInput(
          [.pointer(x: 1, y: 1, buttonFlags: 0)], fenceGeneration: fence,
          expectedGeometryGeneration: geometry, expectedContentGeneration: after.contentGeneration,
          withAuthorizationFence: { $0({ nil }) }
        )
        XCTAssertEqual(outcome, expected)
      }
    }
    defer { dispatch.cancel() }
    wait(for: [checkedInput], timeout: 3)
  }

  func testServerIntermediateSizeDuringPendingResizeRequiresSettleWhenRequested() throws {
    let session = makeTestSession()
    let clock = OSAllocatedUnfairLock<UInt64>(initialState: 1_000_000_000)
    session.resizeClockForTesting = { clock.withLock { $0 } }
    var fds: [Int32] = [0, 0]
    XCTAssertEqual(socketpair(AF_UNIX, SOCK_STREAM, 0, &fds), 0)
    let channel = RdpHelperChannel(fd: fds[0])
    let receiver = RdpHelperChannel(fd: fds[1])
    defer { channel.close(); receiver.close() }
    let marker = RdpHelperMessage.key(scancode: 0x1D, isExtended: false, isKeyUp: false)
    let sentinel = RdpHelperMessage.key(scancode: 0x1D, isExtended: false, isKeyUp: true)
    let began = DispatchSemaphore(value: 0)
    let unblock = DispatchSemaphore(value: 0)
    defer { unblock.signal() }
    let helper = makeTestHelper(channel: channel) { message in
      if message == marker {
        began.signal()
        XCTAssertEqual(unblock.wait(timeout: .now() + 3), .success)
      }
      return channel.send(message)
    }
    session.attachTestHelper(helper)

    session.deliverTestFrame(.init(width: 200, height: 200, bytesPerRow: 800, data: Data(count: 160_000)))
    let before = try XCTUnwrap(session.latestFrameSnapshot())
    let frame = RdpFramebuffer(width: 600, height: 400, bytesPerRow: 2400, data: Data(count: 960_000))
    session.updateResolution(.init(width: 400, height: 300))
    session.deliverTestFrame(frame)
    XCTAssertNil(session.latestFrameSnapshot())

    helper.sendKey(.init(scancode: 0x1D))
    guard began.wait(timeout: .now() + 3) == .success else { return XCTFail("Writer did not stall") }
    session.updateResolution(.init(width: 600, height: 400))
    session.deliverTestFrame(frame)
    XCTAssertNil(session.latestFrameSnapshot())

    clock.withLock { $0 += 5_000_000_000 }
    XCTAssertNil(session.latestFrameSnapshot())
    session.deliverTestFrame(frame)
    XCTAssertNil(session.latestFrameSnapshot())

    helper.sendKey(.init(scancode: 0x1D, isKeyUp: true))
    let drained = expectation(description: "Writer finished the resize and reached the sentinel")
    DispatchQueue.global().async {
      defer { drained.fulfill() }
      XCTAssertEqual(try? receiver.receive(), .resize(width: 400, height: 300, scaleFactor: 100))
      XCTAssertEqual(try? receiver.receive(), marker)
      XCTAssertEqual(try? receiver.receive(), .resize(width: 600, height: 400, scaleFactor: 100))
      XCTAssertEqual(try? receiver.receive(), sentinel)
    }
    unblock.signal()
    wait(for: [drained], timeout: 3)
    session.deliverTestFrame(frame)
    XCTAssertNil(session.latestFrameSnapshot())

    clock.withLock { $0 += 2_000_000_000 }
    session.deliverTestFrame(frame)
    let after = try XCTUnwrap(session.latestFrameSnapshot())
    XCTAssertEqual(after.frame.width, 600)
    XCTAssertEqual(after.frame.height, 400)
    XCTAssertGreaterThan(after.geometryGeneration, before.geometryGeneration)
  }

  func testDragTakeoverReleasesAtLastCommittedPositionNotDestination() async throws {
    let session = makeTestSession()
    var fds: [Int32] = [0, 0]
    XCTAssertEqual(socketpair(AF_UNIX, SOCK_STREAM, 0, &fds), 0)
    let channel = RdpHelperChannel(fd: fds[0])
    let receiver = RdpHelperChannel(fd: fds[1])
    defer { channel.close(); receiver.close() }

    let drag: [RdpHelperMessage] = [
      .pointer(x: 10, y: 20, buttonFlags: 0),
      .pointer(x: 10, y: 20, buttonFlags: 1),
      .pointer(x: 50, y: 60, buttonFlags: 0),
      .pointer(x: 90, y: 80, buttonFlags: 0),
      .pointer(x: 90, y: 80, buttonFlags: 2),
    ]
    let down = drag[1]
    let downStarted = expectation(description: "Drag press reached the writer")
    let unblock = DispatchSemaphore(value: 0)
    defer { unblock.signal() }
    let helper = makeTestHelper(channel: channel) { message in
      if message == down {
        downStarted.fulfill()
        _ = unblock.wait(timeout: .now() + 5)
      }
      return channel.send(message)
    }
    session.attachTestHelper(helper)
    session.deliverTestFrame(.init(width: 200, height: 200, bytesPerRow: 800, data: Data(count: 160_000)))
    let snapshot = try XCTUnwrap(session.latestFrameSnapshot())
    let fence = try XCTUnwrap(session.acquireMCPInputFence())
    let dispatch = Task {
      await session.dispatchMCPInput(drag, fenceGeneration: fence,
        expectedGeometryGeneration: snapshot.geometryGeneration, expectedContentGeneration: snapshot.contentGeneration,
        withAuthorizationFence: { $0({ nil }) })
    }
    await fulfillment(of: [downStarted], timeout: 3)
    XCTAssertTrue(session.preemptMCPInputAndReleaseHeld())
    let marker = RdpHelperMessage.pointer(x: 11, y: 21, buttonFlags: 0)
    helper.sendPointer(x: 11, y: 21, buttonFlags: 0)
    unblock.signal()
    let outcome = await dispatch.value
    XCTAssertEqual(outcome, .uncertain)

    let received = expectation(description: "Committed drag prefix and cleanup arrive before local input")
    DispatchQueue.global().async {
      defer { received.fulfill() }
      XCTAssertEqual(try? receiver.receive(), drag[0])
      XCTAssertEqual(try? receiver.receive(), down)
      guard case .cleanupInput(_, let releases)? = try? receiver.receive() else {
        return XCTFail("Expected cleanup before local input")
      }
      XCTAssertEqual(releases, [.pointer(x: 10, y: 20, buttonFlags: 2)])
      XCTAssertEqual(try? receiver.receive(), marker)
    }
    await fulfillment(of: [received], timeout: 3)
  }

  func testConsecutiveResizesIgnoreIntermediateFrame() throws {
    let session = makeTestSession()
    var fds: [Int32] = [0, 0]
    XCTAssertEqual(socketpair(AF_UNIX, SOCK_STREAM, 0, &fds), 0)
    let channel = RdpHelperChannel(fd: fds[0])
    let receiver = RdpHelperChannel(fd: fds[1])
    defer { channel.close(); receiver.close() }
    let helper = makeTestHelper(channel: channel, send: { channel.send($0) })
    session.attachTestHelper(helper)

    func deliverFrame(width: Int, height: Int) {
      session.deliverTestFrame(.init(width: width, height: height, bytesPerRow: width * 4,
        data: Data(count: width * height * 4)))
    }

    deliverFrame(width: 200, height: 200)
    let initial = try XCTUnwrap(session.latestFrameSnapshot())
    session.updateResolution(.init(width: 400, height: 300))
    session.updateResolution(.init(width: 600, height: 400))
    deliverFrame(width: 200, height: 200)
    XCTAssertNil(session.latestFrameSnapshot())
    deliverFrame(width: 400, height: 300)
    XCTAssertNil(session.latestFrameSnapshot())
    helper.sendKey(.init(scancode: 0x1D))
    let drained = expectation(description: "Writer finished the resize and reached the sentinel")
    DispatchQueue.global().async {
      defer { drained.fulfill() }
      XCTAssertEqual(try? receiver.receive(), .resize(width: 400, height: 300, scaleFactor: 100))
      XCTAssertEqual(try? receiver.receive(), .resize(width: 600, height: 400, scaleFactor: 100))
      XCTAssertEqual(try? receiver.receive(), .key(scancode: 0x1D, isExtended: false, isKeyUp: false))
    }
    wait(for: [drained], timeout: 3)
    deliverFrame(width: 600, height: 400)
    let target = try XCTUnwrap(session.latestFrameSnapshot())
    XCTAssertEqual(target.frame.width, 600)
    XCTAssertEqual(target.frame.height, 400)
    XCTAssertGreaterThan(target.geometryGeneration, initial.geometryGeneration)
  }

  func testUnicodeHeldReleaseAndViewOnlyCleanupLockout() async throws {
    try await checkUnicodeCleanup(rejectedByFreeRDP: false)
  }

  func testFreeRDPCleanupFailureLocksControlWithHealthyIPC() async throws {
    try await checkUnicodeCleanup(rejectedByFreeRDP: true)
  }

  private func checkUnicodeCleanup(rejectedByFreeRDP: Bool) async throws {
    let session = makeTestSession()
    var fds: [Int32] = [0, 0]
    XCTAssertEqual(socketpair(AF_UNIX, SOCK_STREAM, 0, &fds), 0)
    let channel = RdpHelperChannel(fd: fds[0])
    let receiver = RdpHelperChannel(fd: fds[1])
    let began = DispatchSemaphore(value: 0)
    let unblock = DispatchSemaphore(value: 0)
    let press = RdpHelperMessage.key(scancode: 0x1D, isExtended: false, isKeyUp: false)
    let release = RdpHelperMessage.key(scancode: 0x1D, isExtended: false, isKeyUp: true)
    let marker = RdpHelperMessage.resize(width: 200, height: 200, scaleFactor: 100)
    let helper = makeTestHelper(channel: channel) { message in
      if message == marker {
        began.signal()
        _ = unblock.wait(timeout: .now() + 3)
      }
      return channel.send(message)
    }
    defer {
      unblock.signal()
      channel.close()
      receiver.close()
    }
    session.attachTestHelper(helper)
    session.deliverTestFrame(.init(width: 2, height: 2, bytesPerRow: 8, pixelFormat: .bgra8Unorm, data: Data(count: 16)))

    let snapshot = try XCTUnwrap(session.latestFrameSnapshot())
    func dispatch(_ fence: UInt64, message: RdpHelperMessage) async -> RdpInputDispatchOutcome {
      await session.dispatchMCPInput(
        [message], fenceGeneration: fence, expectedGeometryGeneration: snapshot.geometryGeneration,
        expectedContentGeneration: snapshot.contentGeneration, withAuthorizationFence: { $0({ nil }) }
      )
    }

    var fence = try XCTUnwrap(session.acquireMCPInputFence())
    let unicodePress = RdpHelperMessage.unicodeKey(codeUnit: 0x1EC7, isKeyUp: false)
    let unicodeRelease = RdpHelperMessage.unicodeKey(codeUnit: 0x1EC7, isKeyUp: true)
    let first = await dispatch(fence, message: unicodePress)
    XCTAssertEqual(first, .dispatched)
    session.setViewOnly(true)
    session.setViewOnly(false)
    XCTAssertEqual(try receiver.receive(), unicodePress)
    XCTAssertEqual(try receiver.receive(), .cleanupInput(id: 1, messages: [unicodeRelease]))
    XCTAssertEqual(try receiver.receive(), .cancelClipboardFiles)
    XCTAssertTrue(session.isControlCleanupLocked)
    XCTAssertNil(session.acquireMCPInputFence())
    helper.deliverTestMessage(.cleanupInputResult(id: 1, succeeded: !rejectedByFreeRDP))
    if rejectedByFreeRDP {
      helper.sendKey(.init(scancode: 0x1E))
      XCTAssertEqual(try receiver.receive(), .key(scancode: 0x1E, isExtended: false, isKeyUp: false))
      for _ in 0..<100 where session.pendingInputCleanupsForTesting > 0 { try await Task.sleep(for: .milliseconds(5)) }
      XCTAssertEqual(session.pendingInputCleanupsForTesting, 0)
      XCTAssertTrue(session.isControlCleanupLocked)
      XCTAssertNil(session.acquireMCPInputFence())
      return
    }

    for _ in 0..<100 where session.isControlCleanupLocked { try await Task.sleep(for: .milliseconds(5)) }
    fence = try XCTUnwrap(session.acquireMCPInputFence())
    let second = await dispatch(fence, message: press)
    XCTAssertEqual(second, .dispatched)
    helper.resize(.init(width: 200, height: 200))
    XCTAssertEqual(began.wait(timeout: .now() + 3), .success)
    for _ in 0..<RdpHelperProcess.maxPendingMessages {
      helper.resize(.init(width: 202, height: 200))
    }
    guard session.preemptMCPInputAndReleaseHeld() else { return XCTFail("Full local queue must accept cleanup") }
    XCTAssertTrue(session.isControlCleanupLocked)
    XCTAssertNil(session.acquireMCPInputFence())
    unblock.signal()
    XCTAssertEqual(try receiver.receive(), press)
    XCTAssertEqual(try receiver.receive(), marker)
    for _ in 0..<RdpHelperProcess.maxPendingMessages {
      XCTAssertEqual(try receiver.receive(), .resize(width: 202, height: 200, scaleFactor: 100))
    }
    XCTAssertEqual(try receiver.receive(), .cleanupInput(id: 2, messages: [release]))
  }

  private func makeTestSession() -> NativeRdpSession {
    NativeRdpSession(configuration: .init(host: "fixture.invalid", username: "fixture", credentialRefID: nil,
      options: .init(displayMode: .window)), certificateVerifier: UnusedCertificateVerifier(),
      credentialResolver: UnusedCredentialResolver())
  }

  private func makeTestHelper(
    channel: RdpHelperChannel, send: @escaping @Sendable (RdpHelperMessage) -> Bool
  ) -> RdpHelperProcess {
    RdpHelperProcess(helperURL: URL(fileURLWithPath: "/unused"), host: "fixture", port: 3389,
      resolution: .init(width: 800, height: 600),
      callbacks: .init(onCertificate: { _, _ in }, onConnected: {}, onFrame: { _ in },
        onEnded: { _, _, _ in }, onCrash: { _ in }),
      testChannel: channel, testSend: send)
  }

  func testFreeRDPInputSendFailureLocksControlWithHealthyIPC() async throws {
    let session = makeTestSession()
    var fds: [Int32] = [0, 0]
    XCTAssertEqual(socketpair(AF_UNIX, SOCK_STREAM, 0, &fds), 0)
    let channel = RdpHelperChannel(fd: fds[0])
    defer {
      channel.close()
      close(fds[1])
    }
    let press = RdpHelperMessage.key(scancode: 0x1D, isExtended: false, isKeyUp: false)
    let release = RdpHelperMessage.key(scancode: 0x1D, isExtended: false, isKeyUp: true)
    let cleanup = expectation(description: "Ctrl release retried")
    let helper = RdpHelperProcess(
      helperURL: URL(fileURLWithPath: "/unused"), host: "fixture", port: 3389,
      resolution: .init(width: 800, height: 600),
      callbacks: .init(onCertificate: { _, _ in }, onConnected: {}, onFrame: { _ in },
        onEnded: { _, _, _ in }, onCrash: { _ in },
        onInputSendFailed: { [weak session] message, fence in session?.handleInputSendFailure(message, mcpFence: fence) }),
      testChannel: channel, testSend: { message in
        if case .cleanupInput = message {
          XCTAssertEqual(message, .cleanupInput(id: 1, messages: [release]))
          cleanup.fulfill()
        }
        return channel.send(message)
      })
    session.attachTestHelper(helper)
    session.deliverTestFrame(.init(width: 2, height: 2, bytesPerRow: 8, pixelFormat: .bgra8Unorm, data: Data(count: 16)))
    let snapshot = try XCTUnwrap(session.latestFrameSnapshot())
    let fence = try XCTUnwrap(session.acquireMCPInputFence())
    let outcome = await session.dispatchMCPInput(
      [press, release], fenceGeneration: fence, expectedGeometryGeneration: snapshot.geometryGeneration,
      expectedContentGeneration: snapshot.contentGeneration, withAuthorizationFence: { $0({ nil }) }
    )
    XCTAssertEqual(outcome, .dispatched)

    helper.deliverTestMessage(.inputSendFailed(message: release))
    await fulfillment(of: [cleanup], timeout: 3)
    XCTAssertEqual(session.state, .connected)
    XCTAssertFalse(session.preemptMCPInputAndReleaseHeldWithStatus().preempted)
    XCTAssertTrue(session.isControlCleanupLocked)
    helper.deliverTestMessage(.cleanupInputResult(id: 1, succeeded: true))
    for _ in 0..<100 where session.pendingInputCleanupsForTesting > 0 { try await Task.sleep(for: .milliseconds(5)) }
    XCTAssertEqual(session.pendingInputCleanupsForTesting, 0)
    XCTAssertTrue(session.isControlCleanupLocked)
    XCTAssertNil(session.acquireMCPInputFence())
  }

  func testLateMCPInputSendFailureAfterTakeoverDoesNotReleaseLocalHeldKey() async throws {
    let (session, helper, receive) = try makeInputAckFixture()
    defer { helper.finishTestOutgoing() }
    let snapshot = try XCTUnwrap(session.latestFrameSnapshot())
    let fence = try XCTUnwrap(session.acquireMCPInputFence())
    XCTAssertEqual(fence, 1)
    let press = RdpHelperMessage.key(scancode: 0x1E, isExtended: false, isKeyUp: false)
    let release = RdpHelperMessage.key(scancode: 0x1E, isExtended: false, isKeyUp: true)
    let action = Task.detached {
      await session.dispatchMCPInput(
        [press, release], fenceGeneration: fence, expectedGeometryGeneration: snapshot.geometryGeneration,
        expectedContentGeneration: snapshot.contentGeneration, withAuthorizationFence: { $0({ nil }) }
      )
    }
    defer { action.cancel() }
    XCTAssertEqual(try receive(), .mcpInput(id: 1, batchID: 1, fence: fence, message: press))
    XCTAssertEqual(try receive(), .mcpInput(id: 2, batchID: 1, fence: fence, message: release))
    session.sendKeyEvent(.init(scancode: 0x30, isExtended: false, isKeyUp: false))
    XCTAssertEqual(try receive(), .cleanupInput(id: 1, messages: [release]))
    XCTAssertEqual(try receive(), .key(scancode: 0x30, isExtended: false, isKeyUp: false))

    var dispatcher = RdpHelperMCPInputDispatcher()
    for (id, message) in [(UInt64(1), press), (2, release)] {
      dispatcher.handle(id: id, batchID: 1, fence: fence, message: message,
                        send: { $0 == press }, reply: { helper.deliverTestMessage($0) })
    }
    session.sendKeyEvent(.init(scancode: 0x2E, isExtended: false, isKeyUp: false))
    XCTAssertEqual(try receive(), .key(scancode: 0x2E, isExtended: false, isKeyUp: false))
    XCTAssertTrue(session.isControlCleanupLocked)
    XCTAssertNil(session.acquireMCPInputFence())
    let outcome = await action.value
    XCTAssertEqual(outcome, .uncertain)
  }

  func testLocalKeyUpFailureRetriesOnlyFailedReleaseWithoutReleasingUnrelatedLocalKey() throws {
    let (session, helper, receive) = try makeInputAckFixture()
    defer { helper.finishTestOutgoing() }
    for (code, isKeyUp) in [(UInt16(0x1E), false), (0x30, false), (0x1E, true)] {
      session.sendKeyEvent(.init(scancode: code, isExtended: false, isKeyUp: isKeyUp))
      XCTAssertEqual(try receive(), .key(scancode: code, isExtended: false, isKeyUp: isKeyUp))
    }
    let release = RdpHelperMessage.key(scancode: 0x1E, isExtended: false, isKeyUp: true)
    helper.deliverTestMessage(.inputSendFailed(message: release, mcpFence: nil))
    XCTAssertEqual(try receive(), .cleanupInput(id: 1, messages: [release]))
    XCTAssertTrue(session.isControlCleanupLocked)
  }

  func testDelayedLocalKeyUpFailureDoesNotReleaseRePressedSameKey() throws {
    let (session, helper, receive) = try makeInputAckFixture()
    defer { helper.finishTestOutgoing() }
    for isKeyUp in [false, true, false] {
      session.sendKeyEvent(.init(scancode: 0x2A, isExtended: false, isKeyUp: isKeyUp))
    }
    helper.deliverTestMessage(.inputSendFailed(
      message: .key(scancode: 0x2A, isExtended: false, isKeyUp: true), mcpFence: nil
    ))
    session.sendKeyEvent(.init(scancode: 0x2E, isExtended: false, isKeyUp: false))

    for isKeyUp in [false, true, false] {
      XCTAssertEqual(try receive(), .key(scancode: 0x2A, isExtended: false, isKeyUp: isKeyUp))
    }
    XCTAssertEqual(try receive(), .key(scancode: 0x2E, isExtended: false, isKeyUp: false))
    XCTAssertTrue(session.isControlCleanupLocked)
  }

  func testDelayedLocalButtonUpFailureUsesCurrentPointerPositionDuringNewDrag() async throws {
    for withMCPFence in [false, true] {
      let (session, helper, receive) = try makeInputAckFixture()
      defer { helper.finishTestOutgoing() }
      let release = RdpHelperMessage.pointer(x: 10, y: 20, buttonFlags: 0x02)
      session.sendPointerEvent(x: 10, y: 20, buttonFlags: 0x01)
      session.sendPointerEvent(x: 10, y: 20, buttonFlags: 0x02)
      XCTAssertEqual(try receive(), .pointer(x: 10, y: 20, buttonFlags: 0x01))
      XCTAssertEqual(try receive(), release)

      let position: (x: UInt16, y: UInt16)
      if withMCPFence {
        position = (500, 600)
        let snapshot = try XCTUnwrap(session.latestFrameSnapshot())
        let fence = try XCTUnwrap(session.acquireMCPInputFence())
        let move = RdpHelperMessage.pointer(x: position.x, y: position.y, buttonFlags: 0)
        let action = Task.detached {
          await session.dispatchMCPInput(
            [move], fenceGeneration: fence, expectedGeometryGeneration: snapshot.geometryGeneration,
            expectedContentGeneration: snapshot.contentGeneration, withAuthorizationFence: { $0({ nil }) }
          )
        }
        defer { action.cancel() }
        XCTAssertEqual(try receive(), .mcpInput(id: 1, batchID: 1, fence: fence, message: move))
        helper.deliverTestMessage(.mcpInputResult(id: 1, succeeded: true))
        let outcome = await action.value
        XCTAssertEqual(outcome, .dispatched)
      } else {
        position = (320, 410)
        session.sendPointerEvent(x: 300, y: 400, buttonFlags: 0x04)
        session.sendPointerEvent(x: position.x, y: position.y, buttonFlags: 0)
        XCTAssertEqual(try receive(), .pointer(x: 300, y: 400, buttonFlags: 0x04))
        XCTAssertEqual(try receive(), .pointer(x: position.x, y: position.y, buttonFlags: 0))
      }

      helper.deliverTestMessage(.inputSendFailed(message: release, mcpFence: nil))
      XCTAssertEqual(try receive(), .cleanupInput(id: 1, messages: [
        .pointer(x: position.x, y: position.y, buttonFlags: 0x02)
      ]))
      XCTAssertTrue(session.isControlCleanupLocked)
      XCTAssertFalse(session.preemptMCPInputAndReleaseHeldWithStatus().preempted)
    }
  }

  private func makeInputAckFixture() throws -> (NativeRdpSession, RdpHelperProcess, () throws -> RdpHelperMessage?) {
    let session = makeTestSession()
    var fds: [Int32] = [0, 0]
    guard socketpair(AF_UNIX, SOCK_STREAM, 0, &fds) == 0 else { throw POSIXError(.EIO) }
    let channel = RdpHelperChannel(fd: fds[0])
    let fd = fds[1]
    let receiver = RdpHelperChannel(fd: fd)
    let helper = RdpHelperProcess(
      helperURL: URL(fileURLWithPath: "/unused"), host: "fixture", port: 3389,
      resolution: .init(width: 2, height: 2),
      callbacks: .init(onCertificate: { _, _ in }, onConnected: {}, onFrame: { _ in },
        onEnded: { _, _, _ in }, onCrash: { _ in },
        onInputSendFailed: { [weak session] message, fence in session?.handleInputSendFailure(message, mcpFence: fence) }),
      testChannel: channel, awaitsInputAck: true
    )
    session.attachTestHelper(helper)
    session.deliverTestFrame(.init(width: 2, height: 2, bytesPerRow: 8, data: Data(count: 16)))
    return (session, helper, {
      var descriptor = pollfd(fd: fd, events: Int16(POLLIN), revents: 0)
      guard poll(&descriptor, 1, 3000) == 1 else { throw POSIXError(.ETIMEDOUT) }
      return try receiver.receive()
    })
  }

  func testEstablishedEndCodesControlReconnectOverHelperIPC() async throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent("rdp-end-" + UUID().uuidString)
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
    defer { try? FileManager.default.removeItem(at: directory) }
    let cases: [(UInt32, Bool)] = [
      (0x1000C, false), (0x10001, false), (0x10002, false), (0x10003, false),
      (0x10004, false), (0x10005, false), (0x10006, false), (0x10007, false),
      (0x10009, false), (0x1000A, false), (0x1000B, false), (0x10100, false),
      (0x1FFFF, false), (0, false), (0x20009, false), (0x20006, true), (0x2000D, true),
    ]
    for (code, retries) in cases {
      var wire = try RdpHelperMessage.connected.encoded()
      wire.append(try RdpHelperMessage.ended(code: code, message: "logoff by user", connected: true).encoded())
      try wire.write(to: directory.appendingPathComponent("messages"))
      let script = directory.appendingPathComponent("helper")
      try "#!/bin/sh\n/bin/cat '\(directory.path)/messages'\nexec /bin/cat > /dev/null\n"
        .write(to: script, atomically: true, encoding: .utf8)
      try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: script.path)
      let session = NativeRdpSession(
        configuration: .init(host: "fixture.invalid", username: "fixture", credentialRefID: nil),
        certificateVerifier: UnusedCertificateVerifier(), credentialResolver: UnusedCredentialResolver(), helperURL: script)
      try await session.connect()
      for _ in 0..<100 where session.state == .connected { try await Task.sleep(for: .milliseconds(10)) }
      XCTAssertEqual(session.state, .disconnected(reason: retries ? .networkDrop : .serverEnded), "code: \(code)")
      XCTAssertEqual(RdpAutoReconnectPolicy().delay(for: session.state, attempt: 1, hadConnected: true) != nil, retries)
      await session.disconnect()
    }
  }

  func testClipboardStatusDeliveryAndStagingCleanupAfterHelperCrash() async throws {
    let dir = FileManager.default.temporaryDirectory.appendingPathComponent("rdp-clipboard-helper-" + UUID().uuidString)
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: false)
    defer { try? FileManager.default.removeItem(at: dir) }
    var wire = try RdpHelperMessage.connected.encoded()
    wire.append(try RdpHelperMessage.clipboardStatus(message: "Receiving clipboard files…", busy: true).encoded())
    try wire.write(to: dir.appendingPathComponent("messages"))
    let script = dir.appendingPathComponent("helper")
    try "#!/bin/sh\n/bin/cat '\(dir.appendingPathComponent("messages").path)'\nexec /bin/sleep 60\n"
      .write(to: script, atomically: true, encoding: .utf8)
    try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: script.path)
    let status = expectation(description: "file progress crosses helper IPC")
    let helper = RdpHelperProcess(helperURL: script, host: "fixture", port: 3389,
      resolution: .init(width: 800, height: 600, scaleFactor: 100), callbacks: .init(
        onCertificate: { _, _ in }, onConnected: {}, onFrame: { _ in },
        onEnded: { _, _, _ in }, onCrash: { _ in }, onClipboardStatus: { message, busy in
          XCTAssertEqual(message, "Receiving clipboard files…")
          XCTAssertTrue(busy)
          status.fulfill()
        }))
    try helper.start()
    await fulfillment(of: [status], timeout: 3)
    let root = helper.clipboardDirectory
    XCTAssertTrue(FileManager.default.fileExists(atPath: root.path))
    try Data([1, 2, 3]).write(to: root.appendingPathComponent("partial"))
    kill(try XCTUnwrap(helper.processIdentifier), SIGKILL)
    XCTAssertTrue(helper.waitUntilFinished(timeout: 3))
    XCTAssertFalse(FileManager.default.fileExists(atPath: root.path))
  }

  func testSessionSendsCapturedOptionsToHelperAndFixedModeBlocksResize() async throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent("rdp-options-" + UUID().uuidString)
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
    defer { try? FileManager.default.removeItem(at: directory) }
    try RdpHelperMessage.connected.encoded().write(to: directory.appendingPathComponent("connected"))
    let script = directory.appendingPathComponent("helper")
    try "#!/bin/sh\n/bin/cat '\(directory.path)/connected'\nexec /bin/cat > '\(directory.path)/captured'\n"
      .write(to: script, atomically: true, encoding: .utf8)
    try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: script.path)
    let marker = RdpHelperMessage.key(scancode: 0x1E, isExtended: false, isKeyUp: true)
    for mode in [RdpConnectionOptions.DisplayMode.fullHD, .window] {
      try? FileManager.default.removeItem(at: directory.appendingPathComponent("captured"))
      let options = RdpConnectionOptions(displayMode: mode, retina: false, networkProfile: .lan)
      let session = NativeRdpSession(configuration: .init(host: "fixture.invalid", username: "fixture", credentialRefID: nil,
        initialResolution: .init(width: 800, height: 600), options: options),
        certificateVerifier: UnusedCertificateVerifier(), credentialResolver: UnusedCredentialResolver(), helperURL: script)
      try await session.connect()
      session.updateResolution(.init(width: 1000, height: 700))
      session.sendKeyEvent(.init(scancode: 0x1E, isExtended: false, isKeyUp: true))
      var messages: [RdpHelperMessage] = []
      for _ in 0..<60 {
        messages = (try? capturedMessages(at: directory.appendingPathComponent("captured"))) ?? []
        if messages.contains(marker) { break }
        try await Task.sleep(for: .milliseconds(50))
      }
      XCTAssertTrue(messages.contains(marker), "Helper consumed the stream through the resize barrier")
      let start = messages.first { if case .start = $0 { return true }; return false }
      guard case .start(_, _, let width, let height, _, _, _, let receivedOptions, _, _)? = start else {
        await session.disconnect()
        return XCTFail("Missing helper start")
      }
      XCTAssertEqual(receivedOptions, options, "Options must cross both session and helper-process boundaries")
      XCTAssertEqual(width, mode == .window ? 800 : 1920)
      XCTAssertEqual(height, mode == .window ? 600 : 1080)
      let resizes = messages.filter { if case .resize = $0 { return true }; return false }
      XCTAssertEqual(resizes, mode == .window ? [.resize(width: 1000, height: 700, scaleFactor: 100)] : [])
      if let pid = session.helperProcessIdentifier { kill(pid, SIGKILL) }
      await session.disconnect()
    }
  }

  private func capturedMessages(at url: URL) throws -> [RdpHelperMessage] {
    let data = try Data(contentsOf: url)
    var offset = 0
    var messages: [RdpHelperMessage] = []
    while offset + 4 <= data.count {
      let count = data[offset..<offset + 4].reduce(0) { ($0 << 8) | Int($1) }
      guard count <= data.count - offset - 4 else { break }
      messages.append(try RdpHelperMessage.decode(body: Data(data[offset + 4..<offset + 4 + count])))
      offset += 4 + count
    }
    return messages
  }

  func testLegacyStartWithoutOptionsAndOptionsSocketRoundTrip() throws {
    let legacy = Data(#"{"start":{"host":"fixture.invalid","port":3389,"width":800,"height":600,"scaleFactor":100}}"#.utf8)
    XCTAssertEqual(try JSONDecoder().decode(RdpHelperMessage.self, from: legacy),
      .start(host: "fixture.invalid", port: 3389, width: 800, height: 600, scaleFactor: 100))
    var fds: [Int32] = [0, 0]
    XCTAssertEqual(socketpair(AF_UNIX, SOCK_STREAM, 0, &fds), 0)
    let sender = RdpHelperChannel(fd: fds[0]), receiver = RdpHelperChannel(fd: fds[1])
    defer { sender.close(); receiver.close() }
    let message = RdpHelperMessage.start(host: "fixture.invalid", port: 3389, width: 800, height: 600, scaleFactor: 100,
      options: .init(displayMode: .uhd4K, retina: false, networkProfile: .reducedBandwidth))
    sender.send(message)
    XCTAssertEqual(try receiver.receive(), message)
    let invalid = Data(#"{"start":{"host":"fixture.invalid","port":3389,"width":800,"height":600,"scaleFactor":100,"options":{"displayMode":"invalid","retina":true,"networkProfile":"automatic"}}}"#.utf8)
    XCTAssertThrowsError(try JSONDecoder().decode(RdpHelperMessage.self, from: invalid))
  }

  func testHelperDispatcherSuppressesRemainingInputsInFailedBatch() {
    var dispatcher = RdpHelperMCPInputDispatcher()
    let ctrlDown = RdpHelperMessage.key(scancode: 0x1D, isExtended: false, isKeyUp: false)
    let ctrlUp = RdpHelperMessage.key(scancode: 0x1D, isExtended: false, isKeyUp: true)
    let cDown = RdpHelperMessage.key(scancode: 0x2E, isExtended: false, isKeyUp: false)
    let cUp = RdpHelperMessage.key(scancode: 0x2E, isExtended: false, isKeyUp: true)
    var sent: [RdpHelperMessage] = []
    var replies: [RdpHelperMessage] = []
    for (index, message) in [ctrlDown, cDown, cUp, ctrlUp, cDown].enumerated() {
      dispatcher.handle(id: UInt64(index + 1), batchID: index < 4 ? 1 : 2, fence: 3, message: message,
                        send: { sent.append($0); return $0 != ctrlDown },
                        reply: { replies.append($0) })
    }
    XCTAssertEqual(sent, [ctrlDown, cDown])
    XCTAssertEqual(replies, [.inputSendFailed(message: ctrlDown, mcpFence: 3)]
      + (1...4).map { .mcpInputResult(id: UInt64($0), succeeded: false) }
      + [.mcpInputResult(id: 5, succeeded: true)])
  }

  func testMessageRoundTrip() throws {
    let messages: [RdpHelperMessage] = [
      .start(host: "h", port: 3389, width: 1920, height: 1080, scaleFactor: 200),
      .trustDecision(accepted: true, username: "u", domain: nil, password: "p"),
      .key(scancode: 0x1E, isExtended: true, isKeyUp: false),
      .unicodeKey(codeUnit: 0x1EC7, isKeyUp: false),
      .unicodeKey(codeUnit: 0x1EC7, isKeyUp: true),
      .cleanupInput(id: 1, messages: [.unicodeKey(codeUnit: 0x1EC7, isKeyUp: true)]),
      .mcpInput(id: 1, batchID: 7, fence: 3, message: .unicodeKey(codeUnit: 0x1EC7, isKeyUp: false)),
      .mcpInputResult(id: 1, succeeded: true),
      .mcpInputResult(id: 1, succeeded: false),
      .inputSendFailed(message: .key(scancode: 0x1D, isExtended: false, isKeyUp: true), mcpFence: 3),
      .cleanupInputResult(id: 1, succeeded: true),
      .cleanupInputResult(id: 2, succeeded: false),
      .pointer(x: 1, y: 2, buttonFlags: 4),
      .resize(width: 800, height: 600, scaleFactor: 100),
      .clipboardActive(true),
      .cancelClipboardFiles,
      .clipboardStatus(message: "Receiving clipboard files…", busy: true),
      .start(host: "h", port: 3389, width: 800, height: 600, scaleFactor: 100, clipboardDirectory: "/tmp/test-clipboard"),
      .abort,
      .certificate(host: "h", port: 3389, sha256: "AB", subjectCN: "s", issuerCN: "i", changed: false),
      .connected,
      .frame(width: 2, height: 2, bytesPerRow: 8, data: Data(repeating: 7, count: 16)),
      .ended(code: 5, message: "m", connected: true),
    ]
    for message in messages {
      let wire = try message.encoded()
      let length = wire.prefix(4).reduce(0) { ($0 << 8) | Int($1) }
      XCTAssertEqual(length, wire.count - 4)
      XCTAssertEqual(try RdpHelperMessage.decode(body: wire.dropFirst(4)), message)
    }
    var invalidInput = Data([0])
    invalidInput.append(try JSONEncoder().encode(RdpHelperMessage.mcpInput(id: 1, batchID: 7, fence: 3, message: .abort)))
    XCTAssertThrowsError(try RdpHelperMessage.decode(body: invalidInput))
    XCTAssertThrowsError(try RdpHelperMessage.decode(body: Data([9])))
    XCTAssertThrowsError(try RdpHelperMessage.decode(body: Data([1, 0, 0, 0, 1])))
    XCTAssertThrowsError(try RdpHelperMessage.decode(body: Data([
      1, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255,
    ])))
  }

  func testChannelOverSocketPairAndEOF() throws {
    var fds: [Int32] = [0, 0]
    XCTAssertEqual(socketpair(AF_UNIX, SOCK_STREAM, 0, &fds), 0)
    let a = RdpHelperChannel(fd: fds[0]), b = RdpHelperChannel(fd: fds[1])
    let frame = RdpHelperMessage.frame(width: 64, height: 64, bytesPerRow: 256, data: Data(repeating: 1, count: 256 * 64))
    let writer = Thread { a.send(frame); a.send(.abort); a.close() }
    writer.start()
    XCTAssertEqual(try b.receive(), frame)
    XCTAssertEqual(try b.receive(), .abort)
    XCTAssertNil(try b.receive())  // peer closed -> EOF
  }

  func testSendAfterCloseDoesNotWriteToReusedDescriptor() throws {
    var fds: [Int32] = [0, 0]
    XCTAssertEqual(socketpair(AF_UNIX, SOCK_STREAM, 0, &fds), 0)
    let channel = RdpHelperChannel(fd: fds[0])
    channel.close()
    defer { Darwin.close(fds[1]) }
    let path = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: path) }
    let file = open(path.path, O_CREAT | O_RDWR, 0o600)
    defer { Darwin.close(file) }
    // Another thread (e.g. the async logger) may grab the freed number first.
    guard file == fds[0] else { throw XCTSkip("descriptor number reused by another thread") }
    XCTAssertFalse(channel.send(.abort))
    XCTAssertEqual(lseek(file, 0, SEEK_END), 0)
  }

  /// Fake helper: announces `connected`, then idles. Killing it must surface `.helperCrashed`.
  func testKillingHelperYieldsHelperCrashed() async throws {
    let dir = FileManager.default.temporaryDirectory.appendingPathComponent("rdp-helper-\(UUID())")
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: dir) }
    try RdpHelperMessage.connected.encoded().write(to: dir.appendingPathComponent("msg"))
    let script = dir.appendingPathComponent("fake-helper")
    try "#!/bin/sh\n/bin/cat '\(dir.path)/msg'\nexec /bin/sleep 60\n".write(to: script, atomically: true, encoding: .utf8)
    try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: script.path)

    let session = NativeRdpSession(
      configuration: RdpSessionConfiguration(host: "windows.example", username: "u", credentialRefID: nil),
      certificateVerifier: UnusedCertificateVerifier(), credentialResolver: UnusedCredentialResolver(),
      helperURL: script)
    try await session.connect()
    XCTAssertEqual(session.state, NativeRdpSessionState.connected)
    let pid = try XCTUnwrap(session.helperProcessIdentifier)
    kill(pid, SIGKILL)
    for _ in 0..<100 where session.state == .connected { try await Task.sleep(nanoseconds: 50_000_000) }
    XCTAssertEqual(session.state, NativeRdpSessionState.disconnected(reason: .helperCrashed))
  }

  func testHelperFrameReachesMetalRenderer() async throws {
    guard MTLCreateSystemDefaultDevice() != nil else {
      throw XCTSkip("Metal default device not available in this test environment")
    }
    let dir = FileManager.default.temporaryDirectory.appendingPathComponent("rdp-frame-\(UUID())")
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: dir) }
    let frameBytes = Data([0x20, 0x40, 0xE0, 0xFF, 0x20, 0x40, 0xE0, 0xFF,
                           0x20, 0x40, 0xE0, 0xFF, 0x20, 0x40, 0xE0, 0xFF])
    var wire = try RdpHelperMessage.connected.encoded()
    wire.append(try RdpHelperMessage.frame(
      width: 2, height: 2, bytesPerRow: 8, data: frameBytes
    ).encoded())
    try wire.write(to: dir.appendingPathComponent("messages"))
    let script = dir.appendingPathComponent("fake-helper")
    try "#!/bin/sh\n/bin/cat '\(dir.appendingPathComponent("messages").path)'\nexec /bin/sleep 60\n"
      .write(to: script, atomically: true, encoding: .utf8)
    try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: script.path)

    let renderer = RdpMetalRenderer()
    let frameReceived = expectation(description: "helper framebuffer reaches renderer")
    let session = NativeRdpSession(
      configuration: RdpSessionConfiguration(host: "windows.example", username: "u", credentialRefID: nil),
      certificateVerifier: UnusedCertificateVerifier(), credentialResolver: UnusedCredentialResolver(),
      helperURL: script)
    session.onFrameReady = { frame in
      XCTAssertEqual(frame.data, frameBytes)
      try? renderer.uploadFrame(frame)
      frameReceived.fulfill()
    }
    try await session.connect()
    await fulfillment(of: [frameReceived], timeout: 2)
    XCTAssertEqual(renderer.currentFrameSize?.width, 2)
    XCTAssertEqual(renderer.currentFrameSize?.height, 2)
    if let pid = session.helperProcessIdentifier { kill(pid, SIGKILL) }
    await session.disconnect()
  }

  func testHelperDyingBeforeConnectFailsConnect() async throws {
    let session = NativeRdpSession(
      configuration: RdpSessionConfiguration(host: "windows.example", username: "u", credentialRefID: nil),
      certificateVerifier: UnusedCertificateVerifier(), credentialResolver: UnusedCredentialResolver(),
      helperURL: URL(fileURLWithPath: "/usr/bin/true"))
    do {
      try await session.connect()
      XCTFail("must fail")
    } catch {
      guard case .helperProcessFailed = error as? RdpSessionError else { return XCTFail("\(error)") }
    }
  }

  /// Real helper binary + FreeRDP against a closed loopback port: error comes back over the socket.
  func testRealHelperReportsConnectFailure() async throws {
    XCTAssertNotNil(RdpHelperProcess.defaultHelperURL(), "RdpSessionHelper must be built next to the tests")
    let session = NativeRdpSession(
      configuration: RdpSessionConfiguration(host: "127.0.0.1", port: 1, username: "u", credentialRefID: nil),
      certificateVerifier: UnusedCertificateVerifier(), credentialResolver: UnusedCredentialResolver())
    do {
      try await session.connect()
      XCTFail("must fail")
    } catch {
      guard case .tcpConnectionFailed = error as? RdpSessionError else {
        return XCTFail("FreeRDP did not reach the loopback connection: \(error)")
      }
    }
  }
}
