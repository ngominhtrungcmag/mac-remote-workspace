// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "MacRemoteWorkspace",
    platforms: [.macOS(.v13)],
    products: [
        .executable(name: "MacRemoteWorkspace", targets: ["MacRemoteWorkspace"]),
        .library(name: "AppCore", targets: ["AppCore"]),
    ],
    targets: [
        .target(name: "AppCore", resources: [.copy("Migrations")]),
        .executableTarget(name: "MacRemoteWorkspace", dependencies: ["AppCore"]),
        .testTarget(name: "AppCoreTests", dependencies: ["AppCore"]),
    ]
)
