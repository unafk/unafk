// swift-tools-version:5.9
import PackageDescription

// UnafkKit is everything an Apple client needs that does not depend on AppKit:
// the connection, the decoder, sound, and the measurements. unafk-mac is the
// Mac app and command line bench on top of it.
let package = Package(
    name: "unafk-apple",
    platforms: [.macOS(.v13), .iOS(.v16)],
    products: [
        .library(name: "UnafkKit", targets: ["UnafkKit"]),
        .executable(name: "unafk-mac", targets: ["unafk-mac"]),
    ],
    dependencies: [
        // The terminal view for SSH sessions (MIT).
        .package(url: "https://github.com/migueldeicaza/SwiftTerm", from: "1.2.0"),
    ],
    targets: [
        .target(name: "UnafkKit"),
        .executableTarget(name: "unafk-mac", dependencies: ["UnafkKit", .product(name: "SwiftTerm", package: "SwiftTerm")]),
    ]
)
