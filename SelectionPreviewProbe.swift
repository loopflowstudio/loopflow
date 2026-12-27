#if os(macOS)
import LoopflowDesign
import AppKit
import SwiftUI
import Testing
import ViewInspector
@testable import Loopflow
@testable import LoopflowMac

@MainActor
@Test func selectionPreviewProbe() async throws {
    LoopflowDesign.bootstrapLoopflowApp()
    let output = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent().appendingPathComponent(".lf/scratch")
    for theme in try OffscreenSnapshot.themes() {
        try await withThemeServer { location, paths in
            try paths.writeConfig("theme: \(theme.name)\n")
            let store = try await AppearanceStore.loaded(paths: paths, systemDark: theme.isDark, location: location)
            let chooser = ThemeChooser(appearance: store, notices: NoticeCenter())
            try chooser.inspect().find(viewWithAccessibilityIdentifier: "appearance-customize-theme").button().tap()
            try chooser.inspect().find(ViewType.Slider.self).setValue(0.05)
            try #require(store.canApply)
            await store.apply()
            try #require(!store.editing)
            let cards = try chooser.inspect().findAll(ThemeCard.self).map { try $0.actualView().theme }
            let applied = try #require(cards.first { $0.name == theme.name })
            #expect(applied.palette.definition.selectionFill.opacity == 0.05)
            #expect(applied == store.effectiveTheme)
            func sample(_ definition: ThemeDefinition) -> some View {
                VStack {
                    ThemeCard(theme: definition)
                    RowChrome(selected: true, select: {}) {
                        Text("Selected row").foregroundStyle(definition.palette.text)
                    }
                }
                .padding()
                .environment(\.palette, definition.palette)
            }
            let pair = HStack { sample(theme); sample(applied) }.background(theme.palette.desk)
            let bitmap = try OffscreenSnapshot.render(pair, size: NSSize(width: 480, height: 180), theme: theme, density: .compact)
            let png = try #require(bitmap.representation(using: .png, properties: [:]))
            try png.write(to: output.appendingPathComponent("preview-\(OffscreenSnapshot.slug(theme.name)).png"))
        }
    }
}
#endif
