import XCTest
@testable import MacRemoteWorkspace

final class RdpMetalViewFixTests: XCTestCase {
  func testWheelAccumulatesDistanceAndResetsOnDirectionChange() {
    var wheel = RdpWheelAccumulator()
    XCTAssertEqual(wheel.ticks(delta: 5, precise: true), 0)
    XCTAssertEqual(wheel.ticks(delta: 7, precise: true), 1)
    XCTAssertEqual(wheel.ticks(delta: 6, precise: true), 0)
    XCTAssertEqual(wheel.ticks(delta: -6, precise: true), 0)
    XCTAssertEqual(wheel.ticks(delta: -6, precise: true), -1)
    XCTAssertEqual(wheel.ticks(delta: 2, precise: false), 2)
    XCTAssertEqual(wheel.ticks(delta: 20, precise: false), 8)
    XCTAssertEqual(wheel.ticks(delta: 1, precise: false), 8)
  }
}
