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
        .library(name: "LoopflowDesign", targets: ["LoopflowDesign"]),
        .library(name: "Loopflow", targets: ["Loopflow"]),
        .library(name: "LoopflowMobile", targets: ["LoopflowMobile"]),
        .executable(name: "LoopflowMac", targets: ["LoopflowMac"]),
    ],
    dependencies: [
        .package(url: "https://github.com/nalexn/ViewInspector.git", from: "0.10.5"),
        .package(url: "https://github.com/sparkle-project/Sparkle", from: "2.7.0"),
    ],
    targets: [
        .target(
            name: "LoopflowDesign",
            path: "LoopflowDesign",
            resources: [
                .copy("Fonts"),
                .copy("Themes")
            ]
        ),
        .target(name: "Loopflow", dependencies: ["LoopflowDesign"], path: "Loopflow", exclude: ["Info.plist"]),
        .target(name: "LoopflowMobile", dependencies: ["Loopflow", "LoopflowDesign"], path: "LoopflowMobile"),
        .binaryTarget(
            name: "GhosttyKit",
            url: "https://bin.loopflow.studio/GhosttyKit-a60e9e2-lf10.xcframework.zip",
            checksum: "9fe1d78084edafa23ce77f67d614ae60157534ce27fbf64948df627e40c2812e"
        ),
        .executableTarget(
            name: "LoopflowMac",
            dependencies: [
                "Loopflow",
                "LoopflowDesign",
                .target(name: "GhosttyKit", condition: .when(platforms: [.macOS])),
                .product(name: "Sparkle", package: "Sparkle", condition: .when(platforms: [.macOS])),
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
            dependencies: ["LoopflowMac", "Loopflow", "LoopflowDesign", "LoopflowMobile", "ViewInspector"],
            path: "LoopflowTests",
            resources: [.copy("Fixtures/design_ratchet_baseline.json")]
        ),
    ]
)
