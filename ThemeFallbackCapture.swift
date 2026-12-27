#if os(macOS)
import LoopflowDesign
import AppKit
import SwiftUI
import Testing
@testable import Loopflow
@testable import LoopflowMac

@MainActor
@Test func captureThemeFallbackSettings() async throws {
    LoopflowDesign.bootstrapLoopflowApp()
    let output = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
        .deletingLastPathComponent().appendingPathComponent(".lf/scratch/screenshots")
    try await withThemeServer { location, paths in
        let appearance = try await AppearanceStore.loaded(paths: paths, systemDark: false, location: location)
        for (label, name, dark) in [
            ("loopflow-light", "Loopflow Light", false), ("loopflow-dark", "Loopflow Dark", true),
            ("terracotta", "Terracotta", true), ("typo-dark", "light:Folio,dark:Onxy", true),
            ("typo-light", "light:Folio,dark:Onxy", false)
        ] {
            try paths.writeConfig("theme: \(name)\n")
            await appearance.reload()
            appearance.setSystemDark(dark)
            let view = SettingsWindow(navigation: .constant(SettingsNavigation(pane: .appearance)),
                                      appearance: appearance, checkout: nil)
            let bitmap = try OffscreenSnapshot.render(view, size: NSSize(width: 960, height: 620),
                                                       theme: appearance.effectiveTheme, density: .compact)
            let png = try #require(bitmap.representation(using: .png, properties: [:]))
            try png.write(to: output.appendingPathComponent(label + ".png"))
        }
    }
}
#endif
