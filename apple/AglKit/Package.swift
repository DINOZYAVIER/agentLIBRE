// swift-tools-version:5.9
// AglKit (AGL-083, D12): the protocol's types and the bridge's client, for
// the iOS app. Its tests run on the Mac, `swift test` (D16).

import PackageDescription

let package = Package(
    name: "AglKit",
    platforms: [.iOS(.v17), .watchOS(.v10), .macOS(.v14)],
    products: [
        .library(name: "AglKit", targets: ["AglKit"]),
    ],
    targets: [
        .target(name: "AglKit"),
        .testTarget(name: "AglKitTests", dependencies: ["AglKit"]),
    ]
)
