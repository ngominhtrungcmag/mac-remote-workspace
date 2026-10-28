// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "NativeTransportProbe",
    platforms: [.macOS(.v14)],
    dependencies: [
        .package(url: "https://github.com/RuiNelson/SwiftSFTP.git", from: "3.0.0"),
    ],
    targets: [
        .executableTarget(
            name: "native-transport-probe",
            dependencies: [.product(name: "SwiftSFTP", package: "SwiftSFTP")]
        ),
        .testTarget(
            name: "NativeTransportProbeTests",
            dependencies: [.product(name: "SwiftSFTP", package: "SwiftSFTP")]
        ),
    ]
)
