import AppKit
import Testing
import Loopflow
import LoopflowDesign
@testable import LoopflowMac

@MainActor @Test func longBackLinkPreview() async throws {
    LoopflowDesign.bootstrapLoopflowApp()
    let fixture = try PortfolioFixture(largeCatalog: false)
    var snapshot = fixture.snapshot
    let encoded = try JSONEncoder().encode(fixture.list)
    let modified = String(decoding: encoded, as: UTF8.self).replacingOccurrences(of: "\"studio\"", with: "\"studio with a very long name that must truncate\"")
    snapshot.work = try JSONDecoder().decode(WorkList.self, from: Data(modified.utf8))
    try await withPalette(snapshot) { source, _ in
        source.setScope(fixture.list.works[2].id)
        let path = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().appendingPathComponent(".lf/scratch/long-link.png")
        let image = try OffscreenSnapshot.render(WorkSidebarHeader(window: source), size: NSSize(width: 244, height: 32), theme: .dark, density: .compact)
        try image.representation(using: .png, properties: [:])?.write(to: path)
    }
}
