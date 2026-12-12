#if os(macOS)
import Foundation
import LoopflowDesign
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
        for lowDisk in [false, true] {
            try await WorkWindowSnapshotFixture.use(lowDisk: lowDisk) { fixture in
                let store = try #require(fixture.page)
                let status = lowDisk ? "degraded" : "healthy"
                try #require(WorkHealthSummary(machines: store.machines).label == (lowDisk ? "Disk low · 2" : nil))
                for collapsed in [false, true] {
                    if store.preferences.sidebarCollapsed != collapsed { WorkAction.sidebar.perform(store) }
                    let sidebar = collapsed ? "collapsed" : "expanded"
                    for viewport in WorkWindowViewport.allCases {
                        for theme in themes {
                            for density in InterfaceDensity.allCases {
                                let surface = "work-\(status)-\(sidebar)-\(viewport.rawValue)"
                                let file = "\(surface)-\(OffscreenSnapshot.slug(theme.name))-\(density.rawValue).png"
                                let bitmap = try OffscreenSnapshot.render(WorkWindowView(store: store, deck: fixture.deck),
                                                                          size: viewport.size, theme: theme, density: density)
                                snapshots.append(try OffscreenSnapshot.write(bitmap, file: file, surface: surface,
                                    group: "Work windows", view: "WorkWindowView", theme: theme, density: density, in: directory))
                            }
                        }
                    }
                }
            }
        }

        for page in DesignCatalogView.Page.allCases {
            for theme in page == .themes ? [.dark] : themes {
                for density in InterfaceDensity.allCases {
                    let surface = page.rawValue
                    let file = "\(surface)-\(OffscreenSnapshot.slug(theme.name))-\(density.rawValue).png"
                    let bitmap = try OffscreenSnapshot.render(DesignCatalogView(page: page), size: page.size,
                                                              theme: theme, density: density)
                    snapshots.append(try OffscreenSnapshot.write(bitmap, file: file, surface: surface,
                        group: "Design library", view: page.title, theme: theme, density: density, in: directory))
                }
            }
        }
        try OffscreenSnapshot.writeManifest(snapshots, in: directory)
    }
}
#endif
