#if os(macOS)
import Foundation
import LoopflowDesign
import SwiftUI
import Testing
@testable import LoopflowMac

@MainActor
@Suite("Design catalog snapshots")
struct DesignCatalogSnapshotTests {
    @Test(.enabled(if: OffscreenSnapshot.outputDirectory != nil), .timeLimit(.minutes(1)))
    func captureRequestedCatalog() async throws {
        LoopflowDesign.bootstrapLoopflowApp()
        let output = try #require(OffscreenSnapshot.outputDirectory)
        let directory = URL(fileURLWithPath: output, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let themes = try OffscreenSnapshot.themes(ProcessInfo.processInfo.environment["LOOPFLOW_SNAPSHOT_THEMES"])

        var snapshots: [OffscreenSnapshot] = []
        func capture(_ view: some View, size: CGSize, surface: String, group: String,
                     name: String, themes: [ThemeDefinition]) throws {
            for theme in themes {
                for density in InterfaceDensity.allCases {
                    let file = "\(surface)-\(OffscreenSnapshot.slug(theme.name))-\(density.rawValue).png"
                    let bitmap = try OffscreenSnapshot.render(view, size: size, theme: theme, density: density)
                    snapshots.append(try OffscreenSnapshot.write(bitmap, file: file, surface: surface,
                        group: group, view: name, theme: theme, density: density, in: directory))
                }
            }
        }

        for lowDisk in [false, true] {
            try await WorkWindowSnapshotFixture.use(lowDisk: lowDisk) { fixture in
                let store = try #require(fixture.page)
                let status = lowDisk ? "degraded" : "healthy"
                try #require(WorkHealthSummary(machines: store.machines).label == (lowDisk ? "Disk low · 2" : nil))
                for collapsed in [false, true] {
                    if store.preferences.sidebarCollapsed != collapsed { WorkAction.sidebar.perform(store) }
                    let sidebar = collapsed ? "collapsed" : "expanded"
                    for viewport in WorkWindowViewport.allCases {
                        try capture(WorkWindowView(store: store, deck: fixture.deck), size: viewport.size,
                                    surface: "work-\(status)-\(sidebar)-\(viewport.rawValue)",
                                    group: "Work windows", name: "WorkWindowView", themes: themes)
                    }
                }
            }
        }

        for page in DesignCatalogView.Page.allCases {
            try capture(DesignCatalogView(page: page), size: page.size, surface: page.rawValue,
                        group: "Design library", name: page.title, themes: page == .themes ? [.dark] : themes)
        }
        try OffscreenSnapshot.writeManifest(snapshots, in: directory)
    }
}
#endif
