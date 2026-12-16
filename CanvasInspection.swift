import AppKit
import LoopflowDesign
import SwiftUI
import Testing
@testable import LoopflowMac
@testable import Loopflow

@MainActor @Test func inspectNativeCanvas() async throws {
    let fixture = try PortfolioFixture(attended: true)
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: directory) }
    let store = WorkStore(transport: try WorkFixtureTransport(), directory: directory,
                          snapshot: .init(work: fixture.list, machines: fixture.machines))
    let dest = URL(fileURLWithPath: #filePath).deletingLastPathComponent().appendingPathComponent("../../.lf/scratch")
    for width in [1080, 580] {
        if width == 580 { store.preferences.expandedWork = [] }
        let size = NSSize(width: width, height: 570)
        let window = NSWindow(contentRect: NSRect(origin: .zero, size: size), styleMask: .borderless, backing: .buffered, defer: false)
        let host = OffscreenSnapshot.host(WorkOutlinerView(store: store),size: size, theme: try OffscreenSnapshot.themes()[0], density: .compact)
        window.contentView = host
        defer { window.contentView = nil }
        window.layoutIfNeeded()
        let bmp = try OffscreenSnapshot.bitmap(of: host)
        try bmp.representation(using: .png, properties: [:])?.write(to: dest.appendingPathComponent("canvas-\(width).png"))
    }
}
