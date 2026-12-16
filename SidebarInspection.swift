import AppKit
import LoopflowDesign
import SwiftUI
import Testing
@testable import LoopflowMac
@testable import Loopflow

@MainActor @Test func inspectSidebar() async throws {
    let dest = URL(fileURLWithPath: #filePath).deletingLastPathComponent().appendingPathComponent("../../.lf/scratch")
    let fixture = try PortfolioFixture(attended: true)
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: directory) }
    for expanded in [true, false] {
        var machines = fixture.machines
        if expanded { machines["home"] = MachineReport(label: "Chalet", state: nil) }
        let store = WorkStore(transport: try WorkFixtureTransport(), directory: directory,
                              snapshot: .init(work: fixture.list, machines: machines), localMachineId: "desk")
        if !expanded { store.preferences.expandedWork = [] }
        let theme = try OffscreenSnapshot.themes()[expanded ? 0 : 1]
        let frame = try FrameCapture(WorkSidebarView(store: store), size: CGSize(width: 244, height: 560), theme: theme, density: .compact)
        try frame.bitmap.representation(using: .png, properties: [:])?.write(to: dest.appendingPathComponent("sidebar-detail-\(expanded).png"))
    }
}
