import AppKit
import Testing
import LoopflowDesign
@testable import LoopflowMac

@MainActor @Test func previewScopeHeader() async throws {
    LoopflowDesign.bootstrapLoopflowApp()
    let path = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
        .deletingLastPathComponent().appendingPathComponent(".lf/scratch")
    try await WorkWindowSnapshotFixture.use(stage: .live) { fixture in
        let store = try #require(fixture.page)
        let task = try #require(store.projection.workID(for: store.canvas))
        let wave = try #require(store.projection.scopeParent(of: task))
        let repo = try #require(store.projection.scopeParent(of: wave))
        for id in [nil, repo, wave] {
            store.setScope(id)
            let name = id == nil ? "all" : id == repo ? "repo" : "wave"
            let window = WorkWindowView(store: store, deck: fixture.deck)
            for density in InterfaceDensity.allCases {
                let frame = try FrameCapture(window, size: WorkWindowViewport.narrow.size, theme: .dark, density: density)
                let image = try #require(frame.bitmap.representation(using: .png, properties: [:]))
                try image.write(to: path.appendingPathComponent("\(name)-\(density.rawValue).png"))
            }
        }
    }
}
