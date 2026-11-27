// swift-tools-version: 6.0
import PackageDescription
import Foundation

// Evaluation only: normal local/offline builds never resolve or link Sparkle.
let evaluateSparkle = ProcessInfo.processInfo.environment["MRW_EVALUATE_SPARKLE"] == "1"

let package = Package(
    name: "MacRemoteWorkspace",
    defaultLocalization: "en",
    platforms: [.macOS(.v14)],
    products: [
        .executable(name: "MacRemoteWorkspace", targets: ["MacRemoteWorkspace"]),
        .executable(name: "mrw-mcp", targets: ["mrw-mcp"]),
        .library(name: "AppCore", targets: ["AppCore"]),
    ],
    dependencies: [
        .package(url: "https://github.com/migueldeicaza/SwiftTerm.git", exact: "1.5.0"),
    ] + (evaluateSparkle ? [
        .package(url: "https://github.com/sparkle-project/Sparkle.git", exact: "2.9.0"),
    ] : []),
    targets: [
        .binaryTarget(name: "CFreeRDP", path: "vendor/FreeRDP.xcframework"),
        .target(name: "AppCore", dependencies: ["CFreeRDP"], resources: [.copy("Migrations"), .process("Resources")], linkerSettings: [.linkedFramework("Carbon")]),
        .executableTarget(name: "MacRemoteWorkspace", dependencies: ["AppCore", .product(name: "SwiftTerm", package: "SwiftTerm")], resources: [.process("Resources")]),
        .executableTarget(name: "RdpSessionHelper", dependencies: ["AppCore"]),
        .executableTarget(name: "mrw-mcp", path: "Sources/MrwMcpHelper"),
        .testTarget(name: "AppCoreTests", dependencies: ["AppCore"]),
        .testTarget(name: "WorkspaceUITests", dependencies: ["MacRemoteWorkspace"]),
    ]
)
