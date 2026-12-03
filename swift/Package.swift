// swift-tools-version: 6.2

import PackageDescription

// Work access uses the server; GhosttyKit supplies the native renderer.
let package = Package(
    name: "LoopflowSwift",
    platforms: [
        .macOS(.v26),
        .iOS(.v18),
    ],
    products: [
        .library(name: "Loopflow", targets: ["Loopflow"]),
        .library(name: "LoopflowMobile", targets: ["LoopflowMobile"]),
        .executable(name: "LoopflowMac", targets: ["LoopflowMac"]),
    ],
    dependencies: [
        .package(url: "https://github.com/nalexn/ViewInspector.git", from: "0.10.5"),
        .package(url: "https://github.com/sparkle-project/Sparkle", from: "2.7.0"),
        .package(url: "https://github.com/ChimeHQ/SwiftTreeSitter", from: "0.25.0"),
    ],
    targets: [
        .target(
            name: "Loopflow",
            dependencies: [],
            path: "Loopflow",
            exclude: ["Info.plist"],
            resources: [
                .copy("Fonts"),
                .copy("Themes")
            ]
        ),
        .target(name: "LoopflowMobile", dependencies: ["Loopflow"], path: "LoopflowMobile"),
        .binaryTarget(
            name: "GhosttyKit",
            url: "https://bin.loopflow.studio/GhosttyKit-a60e9e2-lf8.xcframework.zip",
            checksum: "306d53ebe8604121ca0e371f01d5f7eeabf788a78e615ff21572eb25bfaaaa99"
        ),
        // Built by `scripts/loopflow-dev.py grammars-build` and named for its
        // checksum; a new grammar set uploads under a new name, never over this one.
        .binaryTarget(
            name: "TreeSitterGrammars",
            url: "https://bin.loopflow.studio/TreeSitterGrammars-f9a0593.xcframework.zip",
            checksum: "f9a05932806a5288ce4e3f8cefbd4aa2b2a8a02f58564e6a928639d46890828e"
        ),
        .executableTarget(
            name: "LoopflowMac",
            dependencies: [
                "Loopflow",
                .target(name: "GhosttyKit", condition: .when(platforms: [.macOS])),
                .product(name: "Sparkle", package: "Sparkle", condition: .when(platforms: [.macOS])),
                .product(name: "SwiftTreeSitter", package: "SwiftTreeSitter", condition: .when(platforms: [.macOS])),
                .target(name: "TreeSitterGrammars", condition: .when(platforms: [.macOS])),
            ],
            path: "LoopflowMac",
            exclude: [
                "Info.plist",
                "Loopflow.entitlements",
                "AppIcon.icns",
                "logo.svg",
                "dmg-background.png",
            ],
            resources: [
                .copy("GhosttyResources"),
                .copy("Grammars"),
                .copy("ThirdPartyNotices")
            ],
            swiftSettings: [
                .define("GHOSTTY_ENABLED", .when(platforms: [.macOS])),
            ],
            linkerSettings: [
                .linkedFramework("Carbon", .when(platforms: [.macOS])),
                .linkedFramework("QuartzCore", .when(platforms: [.macOS])),
                .linkedFramework("Metal", .when(platforms: [.macOS])),
                .linkedFramework("IOKit", .when(platforms: [.macOS])),
                .linkedLibrary("c++", .when(platforms: [.macOS])),
            ]
        ),
        .testTarget(
            name: "LoopflowTests",
            dependencies: ["LoopflowMac", "Loopflow", "LoopflowMobile", "ViewInspector"],
            path: "LoopflowTests"
        ),
    ]
)
