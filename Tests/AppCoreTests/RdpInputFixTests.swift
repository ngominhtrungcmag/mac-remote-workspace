import XCTest
@testable import AppCore

final class RdpInputFixTests: XCTestCase {
  func testModifierReleaseAfterFocusLossIsIgnored() {
    var input = RdpKeyboardInput()
    XCTAssertEqual(input.modifierChanged(0x38, isDown: true), [RdpKeyboardEvent(scancode: 0x2A)])
    XCTAssertEqual(input.releaseAll(), [RdpKeyboardEvent(scancode: 0x2A, isKeyUp: true)])
    XCTAssertEqual(input.modifierChanged(0x38, isDown: false), [])
    XCTAssertEqual(input.modifierChanged(0x38, isDown: true), [RdpKeyboardEvent(scancode: 0x2A)])
    XCTAssertEqual(input.modifierChanged(0x38, isDown: true), [])
    XCTAssertEqual(input.modifierChanged(0x38, isDown: false), [RdpKeyboardEvent(scancode: 0x2A, isKeyUp: true)])
  }
}
