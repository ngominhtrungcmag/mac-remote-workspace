// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "MacRemoteWorkspace",
    platforms: [.macOS(.v14)],
    products: [
        .executable(name: "MacRemoteWorkspace", targets: ["MacRemoteWorkspace"]),
        .library(name: "AppCore", targets: ["AppCore"]),
    ],
    dependencies: [
        .package(url: "https://github.com/migueldeicaza/SwiftTerm.git", exact: "1.5.0"),
    ],
    targets: [
        .binaryTarget(name: "CFreeRDP", path: "vendor/FreeRDP.xcframework"),
        .target(name: "AppCore", dependencies: ["CFreeRDP"], resources: [.copy("Migrations")], linkerSettings: [.linkedFramework("Carbon")]),
        .executableTarget(name: "MacRemoteWorkspace", dependencies: ["AppCore", .product(name: "SwiftTerm", package: "SwiftTerm")]),
        .executableTarget(name: "RdpSessionHelper", dependencies: ["AppCore"]),
        .testTarget(name: "AppCoreTests", dependencies: ["AppCore"]),
    ]
)
