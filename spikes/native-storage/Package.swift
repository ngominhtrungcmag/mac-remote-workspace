// swift-tools-version: 6.0
import PackageDescription

let package = Package(
  name: "NativeStorage",
  platforms: [.macOS(.v14)],
  products: [.library(name: "NativeStorage", targets: ["NativeStorage"])],
  targets: [
    .target(name: "NativeStorage"),
    .testTarget(name: "NativeStorageTests", dependencies: ["NativeStorage"]),
  ]
)
