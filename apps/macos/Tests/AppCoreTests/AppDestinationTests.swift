import XCTest
@testable import AppCore

final class AppDestinationTests: XCTestCase {
    func testNavigationDestinationsHaveUniqueLabelsAndShortcuts() {
        let destinations = AppDestination.allCases

        XCTAssertEqual(Set(destinations.map(\.title)).count, destinations.count)
        XCTAssertEqual(Set(destinations.map(\.keyboardShortcut)).count, destinations.count)
        XCTAssertEqual(destinations.map(\.keyboardShortcut), ["1", "2", "3", "4", "5"])
    }

    func testEmptyStatesAreExplicitAboutUnavailableFeatures() {
        for destination in AppDestination.allCases {
            XCTAssertFalse(destination.emptyState.title.isEmpty)
            XCTAssertFalse(destination.emptyState.message.isEmpty)
        }

        XCTAssertTrue(AppDestination.hosts.emptyState.message.contains("does not store hosts or connect"))
        XCTAssertTrue(AppDestination.credentials.emptyState.message.contains("does not read or store credentials"))
    }

    func testSettingsExplainsTheSystemAppearanceBehavior() {
        XCTAssertEqual(AppDestination.settings.emptyState.title, "Using macOS appearance")
        XCTAssertTrue(AppDestination.settings.emptyState.message.contains("System Settings"))
    }
}
