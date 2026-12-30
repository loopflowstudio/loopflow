#if os(macOS)
@testable import LoopflowDesign
import AppKit
import Foundation
import LoopflowMobile
import SwiftUI
import Testing
import ViewInspector
#if canImport(GhosttyKit)
import GhosttyKit
#endif
@testable import Loopflow
@testable import LoopflowMac

extension ThemePaths {
    /// A private `~/.lf` and Ghostty theme folder for one test.
    static func temporary(root: URL = FileManager.default.temporaryDirectory
        .appendingPathComponent("loo488-\(UUID().uuidString)", isDirectory: true)) -> Self {
        Self(themes: root.appendingPathComponent("themes", isDirectory: true),
             ghostty: root.appendingPathComponent("ghostty/themes", isDirectory: true))
    }

    /// The test server's `config.yaml`, beside `themes` in its `LF_HOME`.
    var config: URL { themes.deletingLastPathComponent().appendingPathComponent("config.yaml") }

    func write(_ text: String, theme name: String, ghostty: Bool = false) throws {
        let directory = ghostty ? self.ghostty! : themes
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        try Data(text.utf8).write(to: directory.appendingPathComponent(name))
    }

    func configText() -> String? { try? String(contentsOf: config, encoding: .utf8) }

    func writeConfig(_ text: String) throws {
        try FileManager.default.createDirectory(at: config.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(text.utf8).write(to: config)
    }
}

/// The server's `theme:` text, as `config.theme` answers it.
func savedTheme(_ location: ServerLocation) async throws -> String? {
    try await ServerClient.configuration(.configTheme(value: nil), location: location).decode(ConfigurationFileValue.self).text
}

private func mobileTheme(_ location: ServerLocation) async throws -> MachineTheme {
    try await ServerClient.configuration(.configTheme(value: nil), location: location)
        .decode(MachineThemeAnswer.self).read()
}

/// A server whose `LF_HOME` holds the test's theme files and `config.yaml`.
@MainActor
func withThemeServer(_ run: @MainActor (ServerLocation, ThemePaths) async throws -> Void) async throws {
    let root = FileManager.default.temporaryDirectory.appendingPathComponent("theme-server-\(UUID().uuidString)")
    try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: root) }
    let lf = try BuiltLf(home: root, overriding: ["XDG_CONFIG_HOME": root.path])
    _ = try await lf.run(["work", "ls", "--all", "--json"])
    let server = LocalServerFixture(lf)
    do {
        try await run(server.location(), ThemePaths.temporary(root: root))
        await server.stop()
    } catch {
        await server.stop()
        throw error
    }
}

extension AppearanceStore {
    func importTheme(_ text: String, name: String = "Personal") throws {
        let directory = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let source = directory.appending(path: name)
        try Data(text.utf8).write(to: source)
        importTheme(source)
    }

    static func loaded(paths: ThemePaths, systemDark: Bool, location: ServerLocation) async throws -> AppearanceStore {
        let store = AppearanceStore(paths: paths, systemDark: systemDark, location: location)
        await store.reload()
        if let failure = store.readFailure { throw RegistryQueryError(failure) }
        return store
    }
}

@Suite("Whole-app themes", .serialized)
@MainActor
struct ThemeTests {
    @Test func selectedFileNamesMatchTheMachine() throws {
        struct Case: Decodable {
            let text: String
            let names: [String]
        }
        for item in try JSONDecoder().decode([Case].self, from: loadFixtureData("theme_choices.json")) {
            let names: [String] = switch ThemeChoice.parse(item.text) {
            case nil: []
            case .single(let name): [name]
            case .pair(let light, let dark): [light, dark == light ? nil : dark].compactMap { $0 }
            }
            #expect(names == item.names, "\(item.text)")
        }
    }

    private func imported(_ text: String = "background = #171924\nforeground = #CAD2EF") throws -> ThemeFile {
        try ThemeFile.parse(Data(text.utf8), name: "Personal")
    }

    @Test func loopflowPresetsKeepTheirAuthoredColors() {
        let light = ThemeDefinition.light.palette.definition
        #expect(ThemeDefinition.light.name == "Loopflow Light")
        #expect(light.surface.hex == 0xFFFFFF)
        #expect(light.background == light.surface)
        #expect(ThemeDefinition.light.terminal.background == light.stage)
        #expect(light.desk.hex == 0xF6F6F4)
        #expect(light.border.hex == 0xE8E8E5)
        #expect(light.surfaceMuted.hex == 0xF3F3F1)
        #expect(light.surfaceElement.hex == 0xE9E9E6)
        #expect(light.text.hex == 0x171615)
        #expect(light.textSecondary.hex == 0x565551)
        #expect(light.accent.hex == 0x8B1E2D)
        #expect(light.accentHover.hex == 0x781A27)
        #expect(light.emphasisInk == light.accent)
        #expect(light.textSelectionFill.hex == 0xD3D3D0)
        #expect(light.textSelectionInk == light.text)
        let dark = ThemeDefinition.dark.palette.definition
        #expect(ThemeDefinition.dark.name == "Loopflow Dark")
        #expect(dark.background.hex == 0x2B2D30)
        #expect(dark.surface.hex == 0x323437)
        #expect(dark.accent.hex == 0x8A3A44)
        #expect(dark.emphasisInk.hex == 0xEBA8AC)
        #expect(dark.textSelectionFill.hex == 0x4E5052)
    }

    @Test func selectionUsesTheLeastOpacityThatRecreatesTheStageFill() {
        var colors = LoopflowPalette.light.definition
        colors.textSelectionFill = ThemeRGB(0xCCD4DC)
        let paint = colors.textSelectionPaint
        #expect(paint.rgb == ThemeRGB(0x002850))
        #expect(abs(paint.opacity - 0.2) < 1e-12)
        #expect(paint.over(colors.stage) == colors.textSelectionFill)
        #expect(paint.over(colors.diffAdded) == ThemeRGB(0x84B99B))

        colors.textSelectionFill = colors.stage
        #expect(colors.textSelectionPaint.opacity == 0)
        #expect(colors.textSelectionPaint.over(colors.diffRemoved) == colors.diffRemoved)

        let dark = LoopflowPalette.dark.definition
        #expect(abs(dark.textSelectionPaint.opacity - 1.0 / 6) < 1e-12)
        #expect(dark.textSelectionPaint.rgb == ThemeRGB(0xFDFFFC))
    }

    @Test func mobileSelectionRecreatesReachableFillsAndClipsAtBlack() throws {
        let terracotta = try #require(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        let terracottaLight = try #require(ThemeDefinition.builtins.first { $0.name == "Terracotta Light" })
        let personal = try imported("""
            background = #ffffff
            foreground = #171615
            loopflow-surface = #ffffff
            loopflow-desk = #f6f6f4
            loopflow-text-selection-fill = #ccd4dc
            """).theme
        #expect(personal.readabilityErrors.isEmpty)
        for theme in [ThemeDefinition.light, .dark, terracotta, personal] {
            let colors = theme.palette.definition
            let grounds = [colors.background, colors.surface]
            for ground in grounds + grounds.map(colors.codeWell.over) {
                let tint = colors.textSelectionTint(on: ground)
                #expect(ground.mixed(with: tint, amount: theme.isDark ? 0.35 : 0.20) == colors.textSelectionFill,
                        "\(theme.name) on \(ground.css)")
            }
        }
        let warm = terracottaLight.palette.definition
        for ground in [warm.background, warm.codeWell.over(warm.stage), warm.codeWell.over(warm.background)] {
            #expect(warm.mobileTextSelection(on: ground) == warm.textSelectionFill)
        }
        #expect(warm.mobileTextSelection(on: warm.stage) == ThemeRGB(0xD8C2BA))
        let contrast = try #require(ThemeDefinition.builtins.first { $0.name == "Contrast Light" }).palette.definition
        #expect(contrast.textSelectionTint(on: contrast.surface) == ThemeRGB(0))
    }

    @Test func catalogueIsTwelveFamiliesWithALightAndADarkTheme() throws {
        let light = ThemeDefinition.builtins.filter { !$0.isDark }.map(\.name)
        let dark = ThemeDefinition.builtins.filter(\.isDark).map(\.name)
        #expect(light == ["Loopflow Light", "Arcade Day", "Contrast Light", "Fig Leaf", "Fjord Light", "Folio", "Graphite Light",
                          "Moss Light", "Signal Light", "Sorbet Day", "Tannin Light", "Terracotta Light"])
        #expect(dark == ["Loopflow Dark", "Arcade", "Contrast", "Fig", "Fjord", "Folio Night", "Graphite",
                         "Moss", "Signal", "Sorbet", "Tannin", "Terracotta"])
        for theme in ThemeDefinition.builtins {
            let palette = theme.palette.definition
            // Headings are the text or the accent ink, never a third color.
            #expect(palette.emphasisInk == palette.text || palette.emphasisInk == palette.accentInk, "\(theme.name)")
            #expect(palette.accent != palette.accentHover)
            #expect(palette.accentHover != palette.accentPressed)
            if theme.isDark { #expect(palette.surfaceElement.luminance > palette.background.luminance) }
            #expect(theme.readabilityErrors.isEmpty, "\(theme.name)")
        }
    }

    @Test func builtinFilesAreCompleteAndRoundTrip() throws {
        for theme in ThemeDefinition.builtins {
            let text = ThemeFile.text(theme)
            let restored = try ThemeFile.parse(Data(text.utf8), name: theme.name, complete: true).theme
            #expect(restored.palette.definition == theme.palette.definition)
            #expect(restored.terminal == theme.terminal)
            let lines = text.split(separator: "\n").filter { !$0.hasPrefix("#") }
            for index in [0, 7, lines.count - 5, lines.count - 1] {
                var incomplete = lines
                incomplete.remove(at: index)
                #expect(throws: ThemeError.self) {
                    try ThemeFile.parse(Data(incomplete.joined(separator: "\n").utf8), name: theme.name, complete: true)
                }
            }
        }
    }

    @Test func missingDeskAndLinkInkFollowAppOverrides() throws {
        let terminal = "background = #FFFFFF\nforeground = #000000"
        let theme = try imported("""
        \(terminal)
        loopflow-surface = #FDFDFD
        loopflow-text = #242424
        loopflow-selection-fill = #171615
        loopflow-selection-opacity = 0.11
        """).theme
        let palette = theme.palette.definition
        #expect(try theme.terminal == imported(terminal).theme.terminal)
        #expect(palette.stage.hex == 0xFDFDFD)
        #expect(palette.desk == GhosttyThemeMapping.desk(for: palette.stage))
        #expect(palette.linkInk.hex == 0x242424)
        #expect(palette.selectionFill == ThemePaint(rgb: ThemeRGB(0x171615), opacity: 0.11))
        #expect(theme.readabilityErrors.isEmpty)
    }

    @Test func olderThemesFitDiffFillsToExplicitText() throws {
        let original = try imported("background=ffffff\nforeground=000000\npalette=4=808080\nloopflow-selection-opacity=0.03").theme
        #expect(original.readabilityErrors.isEmpty)
        let old = ThemeFile.text(original).split(separator: "\n").filter {
            !$0.hasPrefix("loopflow-diff-") && !$0.hasPrefix("loopflow-text =")
        }.joined(separator: "\n") + "\nloopflow-text = #585858"
        #expect(throws: ThemeError.self) { try ThemeFile.parse(Data(old.utf8), name: "Legacy", complete: true) }
        let file = try imported(old)
        let palette = file.theme.palette.definition
        #expect(file.diagnostics.contains("Derived: remaining app roles."))
        #expect(palette.text.hex == 0x585858)
        #expect(palette.textSecondary == original.palette.definition.textSecondary)
        #expect(palette.diffAdded != original.palette.definition.diffAdded)
        #expect(palette.diffRemoved != original.palette.definition.diffRemoved)
        #expect(file.theme.readabilityErrors.isEmpty)
    }

    @Test func explicitDiffFillBlocksApplyUntilBothInksRead() throws {
        let store = AppearanceStore(paths: .temporary(), systemDark: false)
        try store.importTheme("background=ffffff\nforeground=000000\nloopflow-diff-added=#808080")
        let before = store.selectedTheme.palette.definition
        #expect(before.diffAdded.hex == 0x808080)
        #expect(!store.canApply)
        #expect(store.draftErrors == [
            "App secondary text on added word has 2.96:1 contrast; requires 4.5:1 (#383838 on #808080)."
        ])
        store.editTheme { palette, _ in palette.diffAdded = ThemeRGB(0xB8D4F0) }
        #expect(store.canApply)
        #expect(store.effectiveTheme.palette.definition.successInk == before.successInk)
        #expect(store.effectiveTheme.palette.definition.diffRemoved == before.diffRemoved)
        store.editTheme { palette, _ in palette.diffRemoved = palette.text }
        #expect(!store.canApply)
        let errors = store.draftErrors
        #expect(errors.contains("App text on removed word has 1.00:1 contrast; requires 4.5:1 (#000000 on #000000)."))
        #expect(errors.contains("App secondary text on removed word has 1.79:1 contrast; requires 4.5:1 (#383838 on #000000)."))
        #expect(errors.contains { $0.contains("text selection on removed word has ") && $0.contains(" requires 1.2:1") })
        #expect(errors == store.selectedTheme.readabilityErrors)

        let editor = try ThemeEditor(appearance: store).inspect()
        #expect(try editor.find(button: "Apply").isDisabled())
        let callouts = editor.findAll(InlineCallout<EmptyView>.self)
        try #require(callouts.count == 1)
        let callout = try callouts[0].actualView()
        #expect(callout.sentence == "Theme cannot be applied")
        #expect(callout.tone == .failure)
        #expect(callout.detail == nil)
        #expect(callout.machine == errors.joined(separator: "\n"))
    }

    @Test func ghosttyMappingUsesAnsiForAccentAndStatusInks() throws {
        let first = try imported("background=ffffff\nforeground=000000\npalette=4=000088\npalette=1=880000").theme.palette.definition
        let second = try imported("background=ffffff\nforeground=000000\npalette=4=006600\npalette=1=880066").theme.palette.definition
        #expect(first.background == second.background)
        #expect(first.accent != second.accent)
        #expect(first.emphasisInk == second.emphasisInk)
        #expect(first.accentInk != second.accentInk)
        #expect(first.failureInk != second.failureInk)
        #expect(first.diffRemoved != second.diffRemoved)
        #expect(first.diffAdded == second.diffAdded)
        #expect(first.diffAdded.contrast(first.stage) >= 1.5)
        #expect(first.diffRemoved.contrast(first.stage) >= 1.5)
        #expect(first.readabilityErrors.isEmpty)
        #expect(second.readabilityErrors.isEmpty)
    }

    @Test(arguments: ["loopflow-titlebar", "loopflow-available-ink", "loopflow-available-fill",
                      "loopflow-stopped-ink", "loopflow-stopped-fill", "loopflow-waiting-fill",
                      "loopflow-working-ink", "loopflow-working-fill",
                      "loopflow-warning-fill", "loopflow-failure-fill", "loopflow-success-fill"])
    func retiredRolesReportTheirLineAndDropOnExport(key: String) throws {
        let source = "background=171924\nforeground=CAD2EF\nloopflow-accent=#224466"
        let current = try imported(source)
        let legacy = try imported("\(source)\n\(key)=#102030")
        #expect(legacy.diagnostics.contains("Line 4: \(key) was retired; not applied."))
        #expect(legacy.theme.palette.definition == current.theme.palette.definition)
        #expect(!ThemeFile.text(legacy.theme).contains(key))
    }

    @Test func oldStatusColorsLoadOnMobileAndDropOnApply() async throws {
        try await withThemeServer { location, paths in
            try paths.write("""
            background=ffffff
            foreground=000000
            loopflow-working-ink = #FFFFFF
            loopflow-working-fill = #EEEEEE
            loopflow-warning-fill = #332211
            loopflow-failure-fill = #224422
            loopflow-success-fill = #331122
            loopflow-waiting-fill = #FFEABB
            """, theme: "Personal")
            try paths.writeConfig("theme: Personal\n")
            let store = try await AppearanceStore.loaded(paths: paths, systemDark: false, location: location)
            let before = try await mobileTheme(location)
            #expect(before.notice == nil)
            #expect(before.resolved.light.name == "Personal")
            #expect(before.resolved.light == store.selectedTheme)

            store.editTheme { palette, _ in palette.warningInk = palette.background }
            #expect(!store.canApply)
            #expect(store.draftErrors.contains { $0.hasPrefix("App selected row warning ink on desk ") })
            store.editTheme { palette, _ in palette.warningInk = ThemeRGB(0x7A4A00) }
            #expect(store.canApply)
            let preview = store.selectedTheme
            await store.apply()

            let saved = try ThemeFile.read(paths.themes.appendingPathComponent("Personal"), complete: true)
            #expect(saved.diagnostics.isEmpty)
            #expect(saved.theme == preview)
            let after = try await mobileTheme(location)
            #expect(after.notice == nil)
            #expect(after.resolved.light == preview)
        }
    }

    @Test func loopflowKeysOverrideDerivedAppRoles() throws {
        let source = "background=171924\nforeground=CAD2EF"
        let theme = try imported("""
        \(source)
        loopflow-accent = #224466
        loopflow-warning-ink = #FFCC99
        loopflow-selection-opacity = 0.30
        """).theme
        let palette = theme.palette.definition
        #expect(palette.accent.hex == 0x224466)
        #expect(palette.warningInk.hex == 0xFFCC99)
        #expect(palette.selectionFill.opacity == 0.30)
        #expect(theme.readabilityErrors.isEmpty)
        #expect(try palette.surface == imported(source).theme.palette.definition.surface)
        #expect(theme.isDark)
        #expect(try !imported("\(source)\nloopflow-appearance=light").theme.isDark)
        #expect(throws: ThemeError.self) { try imported("\(source)\nloopflow-accent=blue") }
    }

    @Test func modeAndThemeSelectionsKeepUnrelatedConfigAndRememberBothSides() async throws {
        try await withThemeServer { location, paths in
            try paths.writeConfig("agent: claude\n# keep me\ntheme: Graphite\nyolo: true\n")
            let store = try await AppearanceStore.loaded(paths: paths, systemDark: false, location: location)
            #expect(store.selection.mode == .dark)
            #expect(store.effectiveTheme.name == "Graphite")
            await store.applyMode(.system)
            await store.selectTheme("Folio", notices: NoticeCenter(), manager: nil)
            let savedTheme1 = try await savedTheme(location)
            #expect(savedTheme1 == "light:Folio,dark:Graphite")
            #expect(paths.configText()?.split(separator: "\n").filter { !$0.hasPrefix("theme:") } == ["agent: claude", "# keep me", "yolo: true"])
            await store.applyMode(.light)
            let savedTheme2 = try await savedTheme(location)
            #expect(savedTheme2 == "Folio")
            #expect(paths.configText()?.split(separator: "\n").filter { !$0.hasPrefix("theme:") } == ["agent: claude", "# keep me", "yolo: true"])
            // Returning to System restores the dark side remembered in this session.
            await store.applyMode(.system)
            let savedTheme3 = try await savedTheme(location)
            #expect(savedTheme3 == "light:Folio,dark:Graphite")
            await store.applyMode(.dark)
            let savedTheme4 = try await savedTheme(location)
            #expect(savedTheme4 == "Graphite")
            let relaunched = try await AppearanceStore.loaded(paths: paths, systemDark: false, location: location)
            #expect(relaunched.selection.mode == .dark)
            #expect(relaunched.effectiveTheme.name == "Graphite")
            await relaunched.applyMode(.system)
            let savedTheme5 = try await savedTheme(location)
            #expect(savedTheme5 == "light:Loopflow Light,dark:Graphite")
        }
    }

    @Test func absentConfigMeansLoopflowLightAndDarkAndIsCreatedOnApply() async throws {
        try await withThemeServer { location, paths in
            let store = try await AppearanceStore.loaded(paths: paths, systemDark: true, location: location)
            #expect(store.selection == AppearanceSelection())
            #expect(store.effectiveTheme.name == "Loopflow Dark")
            #expect(paths.configText() == nil)
            await store.applyMode(.light)
            let savedTheme6 = try await savedTheme(location)
            #expect(savedTheme6 == "Loopflow Light")
        }
    }

    @Test func outsideEditsFallBackForUnknownNamesAndRecoverOnTheNextEdit() async throws {
        try await withThemeServer { location, paths in
            try paths.writeConfig("theme: light:Folio,dark:Signal\n")
            let store = try await AppearanceStore.loaded(paths: paths, systemDark: true, location: location)
            #expect(store.effectiveTheme.name == "Signal")
            try paths.writeConfig("theme: 'light:Folio,dark:Contrast' # by hand\n")
            await store.reload()
            #expect(store.effectiveTheme.name == "Contrast")
            #expect(store.themeNotice == nil)
            try paths.writeConfig("theme: Onxy\n")
            await store.reload()
            #expect(store.effectiveTheme == .dark)
            #expect(store.themeNotice?.summary.contains("No theme named “Onxy”") == true)
            #expect(store.themeNotice?.places.config == store.configPath)
            try paths.writeConfig("theme: Sorbet Day\n")
            await store.reload()
            #expect(store.effectiveTheme.name == "Sorbet Day")
            #expect(store.selection.mode == .light)
            #expect(store.themeNotice == nil)
        }
    }

    @Test func desktopAndMobileDrawTheSameMachineThemesInBothAppearances() async throws {
        try await withThemeServer { location, paths in
            let store = try await AppearanceStore.loaded(paths: paths, systemDark: true, location: location)
            let dark = "background=101010\nforeground=EEEEEE\nloopflow-text=101010"
            let light = "background=FFFFFF\nforeground=000000\nloopflow-text=FFFFFF"
            try paths.write(dark, theme: "Broken")
            try paths.write(light, theme: "Pale")
            try paths.write(dark, theme: "Night", ghostty: true)

            @MainActor func check(_ text: String?, problem: String? = nil) async throws {
                try paths.writeConfig(text.map { "theme: \($0)\n" } ?? "")
                await store.reload()
                try #require(store.readFailure == nil)
                let mobile = try await mobileTheme(location)
                #expect(store.themeNotice?.problems == mobile.notice?.problems)
                for systemDark in [false, true] {
                    store.setSystemDark(systemDark)
                    #expect(store.effectiveTheme == mobile.resolved.theme(dark: systemDark), "\(text ?? "unset")")
                    if let problem {
                        #expect(store.themeNotice?.summary.contains(problem) == true)
                    } else {
                        #expect(store.themeNotice == nil)
                    }
                }
            }

            try paths.write("broken", theme: "Latte")
            try paths.write("broken", theme: "Scratch")
            try await check("Latte", problem: "Latte")
            #expect(store.otherUnparsed.map(\.name) == ["Scratch"])
            try await check("light:Latte,dark:Onxy", problem: "2 theme problems")
            #expect(store.themeNotice?.problems == [
                .unparsed(.init(name: "Latte", source: .personal, detail: "Line 1: expected key = value.")),
                .unknown("Onxy")
            ])
            try paths.write("broken", theme: "Loopflow Light")
            try await check("Fig")
            try await check("dark:Fig", problem: "Loopflow Light")
            try FileManager.default.removeItem(at: paths.themes.appendingPathComponent("Loopflow Light"))
            try await check("Onxy", problem: "Onxy")
            try await check("light:Folio,dark:Onxy", problem: "Onxy")
            #expect(store.selection == AppearanceSelection(light: "Folio"))
            store.customize()
            store.cancel()
            #expect(store.themeNotice?.summary.contains("Onxy") == true)
            try await check("Broken", problem: "Broken")
            #expect(store.selection.mode == .dark)
            #expect(store.selectedTheme.name == "Broken")
            store.customize()
            #expect(!store.canApply)
            store.cancel()
            let notice = try #require(store.themeNotice)
            await store.applyMode(.system)
            #expect(store.selection.mode == .system)
            #expect(store.themeNotice == notice)
            try await check("Pale", problem: "Pale")
            #expect(store.selection.mode == .light)
            #expect(store.selectedTheme.name == "Pale")
            try await check("light:Broken,dark:Fig", problem: "Broken")
            try await check("Night", problem: "Night")
            #expect(store.selectedTheme.name == "Night")
            #expect(!store.canDelete)

            try paths.write("background=fff4df\nforeground=34291f", theme: "Loopflow Light")
            try paths.write("background=171924\nforeground=cad2ef", theme: "Loopflow Dark")
            try await check(nil)
            store.setSystemDark(false)
            #expect(store.effectiveTheme.terminal.background.hex == 0xFFF4DF)
            try await check("light:Folio,dark:Onxy", problem: "Onxy")
            #expect(store.effectiveTheme.terminal.background.hex == 0x171924)
        }
    }

    @Test func customizingABuiltinWritesYourCopyAndDeletingRevertsIt() async throws {
        try await withThemeServer { location, paths in
            let store = try await AppearanceStore.loaded(paths: paths, systemDark: false, location: location)
            await store.selectTheme("Folio", notices: NoticeCenter(), manager: nil)
            #expect(!store.canDelete)
            store.editTheme { palette, _ in palette.accent = ThemeRGB(0x224466) }
            #expect(store.deleteRevertsToBuiltin)
            #expect(store.effectiveTheme.palette.definition.accent.hex == 0x224466)
            #expect(!FileManager.default.fileExists(atPath: paths.themes.appendingPathComponent("Folio").path))
            await store.apply()
            let saved = try ThemeFile.read(paths.themes.appendingPathComponent("Folio"), complete: true).theme
            #expect(saved.palette.definition.accent.hex == 0x224466)
            let relaunched = try await AppearanceStore.loaded(paths: paths, systemDark: false, location: location)
            #expect(relaunched.effectiveTheme.palette.definition.accent.hex == 0x224466)
            #expect(relaunched.entries(for: relaunched.previewSide).builtins.first { $0.name == "Folio" } == saved)
            relaunched.deleteTheme(); await relaunched.apply()
            #expect(!FileManager.default.fileExists(atPath: paths.themes.appendingPathComponent("Folio").path))
            #expect(relaunched.effectiveTheme.name == "Folio")
            #expect(relaunched.effectiveTheme.palette.definition == ThemeDefinition.builtins.first { $0.name == "Folio" }?.palette.definition)
        }
    }

    @Test func importFilesAThemeOnItsOwnSide() async throws {
        try await withThemeServer { location, paths in
            let store = try await AppearanceStore.loaded(paths: paths, systemDark: false, location: location)
            try store.importTheme("background=171924\nforeground=CAD2EF")
            #expect(store.canApply)
            #expect(store.current.mode == .system)
            #expect(store.previewSide == .dark)
            #expect(store.entries(for: .dark).yours.map(\.name) == ["Personal"])
            #expect(store.entries(for: .light).yours.isEmpty)
            #expect(store.effectiveTheme.name == "Personal")
            await store.apply()
            let savedTheme7 = try await savedTheme(location)
            #expect(savedTheme7 == "light:Loopflow Light,dark:Personal")
            let saved = try ThemeFile.read(paths.themes.appendingPathComponent("Personal"), complete: true).theme
            #expect(saved.terminal.background.hex == 0x171924)
            await store.selectTheme("Personal", notices: NoticeCenter(), manager: nil)
            store.deleteTheme()
            #expect(store.current.dark == "Loopflow Dark")
            await store.apply()
            #expect(store.library.resolve("Personal") == nil)
        }
    }

    @Test func ghosttyThemesResolveAfterYoursAndBuiltinsAndStayReadOnly() async throws {
        try await withThemeServer { location, paths in
            try paths.write("background=101010\nforeground=EEEEEE", theme: "Midnight", ghostty: true)
            try paths.write("background=FFFFFF\nforeground=000000", theme: "Folio", ghostty: true)
            try paths.write("broken", theme: "Midnight")
            try paths.writeConfig("theme: Midnight\n")
            let store = try await AppearanceStore.loaded(paths: paths, systemDark: false, location: location)
            #expect(store.effectiveTheme.name == "Midnight")
            #expect(store.themeNotice != nil)
            #expect(store.entries(for: store.previewSide).yours.map(\.name) == ["Midnight"])
            #expect(store.library.resolve("Folio")?.palette.definition == ThemeDefinition.builtins.first { $0.name == "Folio" }?.palette.definition)
            #expect(!store.canDelete)
            store.customize(); await store.apply()
            #expect(try ThemeFile.read(paths.themes.appendingPathComponent("Midnight")).theme == store.selectedTheme)
            #expect(store.canDelete)
            #expect(store.themeNotice == nil)
        }
    }

    @Test func onlyPersonalThemesMigrateRenamedRoles() throws {
        let paths = ThemePaths.temporary()
        defer { try? FileManager.default.removeItem(at: paths.themes.deletingLastPathComponent()) }
        let terminal = "background=FFFFFF\nforeground=171615"
        let source = """
        \(terminal)
        loopflow-work-selected-fill = #123456
        loopflow-work-selected-text=#FFF0D0
        loopflow-work-selected-secondary-text = #EEEEEE
        loopflow-waiting-ink = #7A4A00
        loopflow-waiting-fill=#FFEABB
        """
        try paths.write(source, theme: "Paper")
        try paths.write(source, theme: "Paper", ghostty: true)

        let library = AppearanceStore(paths: paths, systemDark: false).library
        let paper = try #require(library["Paper", from: .personal])
        let palette = paper.palette.definition
        #expect(palette.textSelectionFill == ThemeRGB(0x123456))
        #expect(palette.textSelectionInk == ThemeRGB(0xFFF0D0))
        #expect(palette.warningInk == ThemeRGB(0x7A4A00))

        let personal = paths.themes.appendingPathComponent("Paper")
        let retired = "Line 5: loopflow-work-selected-secondary-text was retired; not applied."
        #expect(try String(contentsOf: personal, encoding: .utf8) == """
        \(terminal)
        loopflow-text-selection-fill = #123456
        loopflow-text-selection-ink=#FFF0D0
        loopflow-work-selected-secondary-text = #EEEEEE
        loopflow-warning-ink = #7A4A00
        loopflow-waiting-fill=#FFEABB
        """)
        let waitingFill = "Line 7: loopflow-waiting-fill was retired; not applied."
        let diagnostics = try ThemeFile.read(personal).diagnostics
        #expect(diagnostics.contains(retired))
        #expect(diagnostics.contains(waitingFill))
        let exported = ThemeFile.text(paper)
        #expect(!exported.contains("work-selected"))
        #expect(try imported(exported).theme.palette.definition == palette)

        let ghostty = paths.ghostty!.appendingPathComponent("Paper")
        #expect(try String(contentsOf: ghostty, encoding: .utf8) == source)
        let file = try ThemeFile.read(ghostty)
        #expect(try file.theme.palette.definition == imported(terminal).theme.palette.definition)
        #expect(file.diagnostics.contains("Line 3: loopflow-work-selected-fill is now loopflow-text-selection-fill; not applied."))
        #expect(file.diagnostics.contains("Line 4: loopflow-work-selected-text is now loopflow-text-selection-ink; not applied."))
        #expect(file.diagnostics.contains(retired))
        #expect(file.diagnostics.contains(waitingFill))
        #expect(file.diagnostics.contains("Line 6: loopflow-waiting-ink is now loopflow-warning-ink; not applied."))
    }

    @Test func migrationFailureSurvivesPublishingAValidTheme() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try Data().write(to: root)
        defer { try? FileManager.default.removeItem(at: root) }
        let store = AppearanceStore(paths: ThemePaths(themes: root, ghostty: nil), systemDark: false)
        let failure = try #require(store.failure)
        #expect(failure.contains(root.path))
        store.setSystemDark(true)
        #expect(store.effectiveTheme == .dark)
        #expect(store.failure == failure)
        #expect(store.themeNotice == nil)
    }

    @Test func importDiagnosticsNameOnlyWhatWasDerived() throws {
        #expect(try imported().diagnostics.contains { $0.hasPrefix("Derived: cursor-color") && $0.hasSuffix("remaining app roles.") })
        let complete = try imported(ThemeFile.text(.dark))
        #expect(complete.diagnostics.contains { $0.hasPrefix("Supplied: ") })
        #expect(!complete.diagnostics.contains { $0.hasPrefix("Derived") })
    }

    @Test func invalidFilesAreReportedAndDoNotHideOtherThemes() async throws {
        try await withThemeServer { location, paths in
            try paths.write("background=red\nforeground=000000", theme: "Broken")
            try paths.write("background=FFF4DF\nforeground=34291F", theme: "Paper")
            let store = try await AppearanceStore.loaded(paths: paths, systemDark: false, location: location)
            #expect(store.themeNotice == nil)
            #expect(store.otherUnparsed.map(\.name) == ["Broken"])
            #expect(store.entries(for: store.previewSide).yours.map(\.name) == ["Paper"])
        }
    }

    @Test func unreadableDraftDropsTheLastActionFailure() throws {
        let store = AppearanceStore(paths: .temporary(), systemDark: false)
        try store.importTheme("background=red\nforeground=000000")
        #expect(store.failure != nil)
        #expect(!store.editing)

        try store.importTheme("background=ffffff\nforeground=000000\nloopflow-text=ffffff")
        #expect(store.editing)
        #expect(store.failure == nil)
        #expect(store.selectedTheme.palette.definition.text.hex == 0xFFFFFF)
        #expect(!store.canApply)
        #expect(store.draftErrors.contains { $0.contains("App text") })
        let chooser = ThemeChooser(appearance: store, notices: NoticeCenter())
        let callouts = try chooser.inspect().findAll(InlineCallout<EmptyView>.self)
        #expect(try callouts.map { try $0.actualView().sentence } == ["Theme cannot be applied"])
        store.cancel()
        #expect(store.diagnostics.isEmpty)
    }

    @Test func selectionChangePaintsAnyTextView() throws {
        let file = try imported("""
        background=FFFFFF
        foreground=171615
        loopflow-surface=#FFFFFF
        loopflow-text-selection-fill=#CCD4DC
        loopflow-text-selection-ink=#171615
        """)
        let view = NSTextView()
        view.string = "Select me"
        view.selectedTextAttributes = [.backgroundColor: NSColor.black]
        withExtendedLifetime(TextSelectionPainter { file.theme.palette }) {
            view.setSelectedRange(NSRange(location: 0, length: 6))
            let paint = ThemeRGB(0x002850).nsColor.withAlphaComponent(0.2)
            #expect(view.selectedTextAttributes[.backgroundColor] as? NSColor == paint)
            #expect(view.selectedTextAttributes[.foregroundColor] as? NSColor == ThemeRGB(0x171615).nsColor)
        }

        view.selectedTextAttributes = [.backgroundColor: NSColor.black]
        view.selectAll(nil)
        #expect(view.selectedTextAttributes[.backgroundColor] as? NSColor == .black)
    }

    @Test func swiftUITextFieldSelectionUsesTheTheme() throws {
        _ = NSApplication.shared
        let palette = ThemeDefinition.dark.palette
        let window = NSWindow(contentRect: CGRect(x: 0, y: 0, width: 300, height: 60),
                              styleMask: .titled, backing: .buffered, defer: false)
        let host = NSHostingView(rootView: InputField("Search", text: .constant("Loopflow")))
        window.contentView = host
        defer { window.contentView = nil }
        host.layoutSubtreeIfNeeded()
        let field = try #require(host.firstDescendant(ofType: NSTextField.self))
        try withExtendedLifetime(TextSelectionPainter { palette }) {
            try #require(window.makeFirstResponder(field))
            let editor = try #require(field.currentEditor() as? NSTextView)
            #expect(editor.selectedTextAttributes[.backgroundColor] as? NSColor == palette.definition.textSelectionPaint.nsColor)
            #expect(editor.selectedTextAttributes[.foregroundColor] as? NSColor == palette.definition.textSelectionInk.nsColor)
        }
    }

    @Test func faintTextSelectionNamesEachFailingGroundAndBlocksApply() {
        let store = AppearanceStore(paths: .temporary(), systemDark: false)
        let original = store.selectedTheme.palette.definition.textSelectionFill
        store.editTheme { palette, _ in palette.textSelectionFill = ThemeRGB(0xE5E5E2) }
        #expect(!store.canApply)
        #expect(store.draftErrors.contains(
            "App Mobile text selection on stage code well, background code well has 1.13:1 contrast; requires 1.25:1 (#E5E5E2 on #F3F3F3)."
        ))

        store.editTheme { palette, _ in palette.textSelectionFill = ThemeRGB(0xF0F0ED) }
        let errors = store.draftErrors
        #expect(errors.contains("App Mobile text selection on background, surface has 1.14:1 contrast; requires 1.25:1 (#F0F0ED on #FFFFFF)."))
        for ground in ["desk", "stage, surface", "unfocused stage", "code well", "request tint"] {
            #expect(errors.contains { $0.contains("App text selection on \(ground) has ") && $0.contains(" requires 1.25:1") })
        }
        for tint in ["added word", "removed word", "selected diff line on stage", "cursor row on unfocused stage"] {
            #expect(errors.contains { $0.contains("text selection on \(tint) has ") && $0.contains(" requires 1.2:1") })
        }
        store.editTheme { palette, _ in palette.textSelectionFill = original }
        #expect(store.canApply)
    }

    @Test func selectedTextMustReadOnChangedWordsEvenWhenItReadsOnStage() {
        let store = AppearanceStore(paths: .temporary(), systemDark: true)
        store.editTheme { palette, _ in palette.textSelectionFill = ThemeRGB(0x5A5C5F) }
        #expect(!store.canApply)
        #expect(store.draftErrors.contains { $0.contains("selected text on added word has ") && $0.contains(" requires 4.5:1") })
        #expect(!store.draftErrors.contains { $0.contains("selected text on stage ") })
    }

    @Test func unreadableTextSelectionBlocksApply() {
        let store = AppearanceStore(paths: .temporary(), systemDark: false)
        store.editTheme { palette, _ in palette.textSelectionInk = palette.textSelectionFill }
        #expect(!store.canApply)
        #expect(store.draftErrors.contains { $0.contains("App selected text") })
    }

    @Test func customizingAnUnreadableThemeClearsTheSelectionFailure() async throws {
        let paths = ThemePaths.temporary()
        defer { try? FileManager.default.removeItem(at: paths.themes.deletingLastPathComponent()) }
        let name = ThemeDefinition.light.name
        try paths.write("background=ffffff\nforeground=000000\nloopflow-text=ffffff", theme: name)
        let store = AppearanceStore(paths: paths, systemDark: false)
        await store.selectTheme(name, notices: NoticeCenter(), manager: nil)
        #expect(store.failure != nil)

        store.customize()
        #expect(!store.draftErrors.isEmpty)
        #expect(store.failure == nil)
    }

    @Test func unreadableEditsKeepTheLastAppearanceAndDisableApply() {
        let store = AppearanceStore(paths: .temporary(), systemDark: false) { theme, _ in
            if theme != .light { throw CocoaError(.fileWriteUnknown) }
        }
        store.editTheme { _, terminal in terminal.indexed[1] = ThemeRGB(0x123456) }
        #expect(store.failure != nil)

        store.editTheme { _, terminal in terminal.foreground = terminal.background }
        #expect(!store.canApply)
        #expect(store.draftErrors.first?.hasPrefix("Terminal foreground on background has 1.00:1 contrast") == true)
        #expect(store.effectiveTheme == .light)
        #expect(store.failure == nil)
    }

    @Test func boundedImportRetainsColorsAndReportsOmissions() throws {
        let theme = try imported("""
        # concrete RGB snapshot
        background=171924
        foreground=CAD2EF
        palette=8=101010
        palette=8=#121212
        palette=255=ABCDEF
        font-size=80
        config-file=/never
        theme=light:foo,dark:bar
        """)
        #expect(theme.theme.terminal.indexed.count == 256)
        #expect(theme.theme.terminal.indexed[8].hex == 0x121212)
        #expect(theme.theme.terminal.indexed[255].hex == 0xABCDEF)
        #expect(theme.diagnostics.filter { $0.contains("omitted") }.count == 3)
        #expect(theme.diagnostics.contains { $0.contains("repeated palette 8") })
        #expect(!theme.theme.ghosttyOverlay.contains("/never"))
        for source in ["foreground=ffffff", "background=red\nforeground=ffffff", "background=000000\nforeground=ffffff\npalette=256=ffffff", "background=000000\nforeground=ffffff\npalette=-1=ffffff", "background=000000\nforeground='ffffff'"] {
            #expect(throws: ThemeError.self) { try imported(source) }
        }
        #expect(throws: ThemeError.self) { try ThemeFile.parse(Data([0xFF]), name: "Invalid") }
        #expect(throws: ThemeError.self) { try ThemeFile.parse(Data(repeating: 32, count: 262145), name: "Huge") }
    }

    @Test func completeFilesKeepUnreadableInksForValidation() throws {
        var terminal = ThemeDefinition.dark.terminal
        terminal.foreground = terminal.background
        terminal.selectionForeground = terminal.selectionBackground
        terminal.cursorText = terminal.cursor
        let broken = ThemeDefinition(name: "Broken", palette: .dark, terminal: terminal)
        let file = try ThemeFile.parse(Data(ThemeFile.text(broken).utf8), name: broken.name, complete: true)
        #expect(file.diagnostics.isEmpty)
        #expect(file.theme.terminal == terminal)
        #expect(file.theme.terminal.readabilityErrors.count == 3)
    }

    @Test func ghosttyImportsRepairOnlyStatedUnreadableInks() throws {
        let github = try imported("""
        background=ffffff
        foreground=1f2328
        palette=4=0969da
        cursor-color=0969da
        cursor-text=3c9cff
        """)
        #expect(github.diagnostics.first == "Repaired: cursor-text #3C9CFF was 1.82:1 on #0969DA; now #FFFFFF.")
        #expect(github.theme.terminal.cursor.hex == 0x0969DA)
        #expect(github.theme.terminal.cursorText.hex == 0xFFFFFF)
        #expect(github.theme.readabilityErrors.isEmpty)

        let alien = try imported("""
        background=0f1610
        foreground=637d75
        palette=4=2f6a7f
        selection-background=1d4125
        selection-foreground=73fa91
        """)
        #expect(alien.diagnostics.first == "Repaired: foreground #637D75 was 4.13:1 on #0F1610; now #6B847C.")
        #expect(alien.theme.terminal.foreground.hex == 0x6B847C)
        #expect(alien.theme.terminal.selectionForeground.hex == 0x73FA91)
        #expect(alien.theme.readabilityErrors.isEmpty)
    }

    @Test func catppuccinLattePreviewsAndSavesItsRepairs() async throws {
        try await withThemeServer { location, paths in
            let store = try await AppearanceStore.loaded(paths: paths, systemDark: false, location: location)
            let name = "Catppuccin Latte"
            try store.importTheme("""
            background=eff1f5
            foreground=4c4f69
            palette=4=1e66f5
            cursor-color=dc8a78
            cursor-text=eff1f5
            selection-background=acb0be
            selection-foreground=4c4f69
            """, name: name)
            let preview = store.effectiveTheme
            #expect(preview.name == name)
            #expect(store.canApply)
            #expect(store.failure == nil)
            #expect(store.diagnostics.prefix(2) == [
                "Repaired: cursor-text #EFF1F5 was 2.33:1 on #DC8A78; now #333547.",
                "Repaired: selection-foreground #4C4F69 was 3.69:1 on #ACB0BE; now #404258.",
            ])
            let labels = try ThemeEditor(appearance: store).inspect().findAll(ViewType.Text.self).map { try $0.string() }
            #expect(labels.starts(with: [name] + store.diagnostics))
            #expect(preview.terminal.cursor.hex == 0xDC8A78)
            #expect(preview.terminal.cursorText.hex == 0x333547)
            #expect(preview.terminal.selectionBackground.hex == 0xACB0BE)
            #expect(preview.terminal.selectionForeground.hex == 0x404258)
            #expect(preview.readabilityErrors.isEmpty)
            await store.apply()
            #expect(store.diagnostics.isEmpty)
            #expect(store.entries(for: .light).yours.map(\.name) == [name])
            #expect(store.effectiveTheme == preview)
            let answer = try await ServerClient.configuration(.configTheme(value: nil), location: location)
                .decode(MachineThemeAnswer.self)
            #expect(answer.read().resolved.light == preview)
            let saved = paths.themes.appending(path: name)
            #expect(try ThemeFile.read(saved, complete: true).theme == preview)
            #expect(try !ThemeFile.read(saved).diagnostics.contains { $0.hasPrefix("Repaired:") })
        }
    }

    @Test func sparseThemesDeriveInksAgainstTheFinalFills() throws {
        let sparse = try imported("background=777777\nforeground=888888")
        #expect(sparse.theme.readabilityErrors.isEmpty)
        let terminal = sparse.theme.terminal
        #expect(terminal.cursor == sparse.theme.palette.definition.accentInk)
        #expect(terminal.selectionBackground == terminal.foreground)
        #expect(sparse.diagnostics.filter { $0.hasPrefix("Repaired:") }.count == 1)
        #expect(sparse.diagnostics.first?.hasPrefix("Repaired: foreground") == true)

        let override = try imported("""
        background=ffffff
        foreground=000000
        loopflow-accent-ink=000088
        cursor-text=000088
        selection-background=ffffff
        """)
        #expect(override.theme.terminal.cursor.hex == 0x000088)
        #expect(override.theme.terminal.cursorText.hex == 0xFFFFFF)
        #expect(override.theme.terminal.selectionForeground.hex == 0)
        #expect(override.diagnostics.first == "Repaired: cursor-text #000088 was 1.00:1 on #000088; now #FFFFFF.")
        #expect(override.diagnostics.last == "Derived: cursor-color, selection-foreground, remaining app roles.")
        #expect(override.theme.readabilityErrors.isEmpty)
    }

    @Test(arguments: [
        ("000000", "808080", 0.45), ("1e1e2e", "8c8fa1", 0.45), ("282a36", "6272a4", 0.45),
        ("ffffff", "171615", 0.49), ("777777", "888888", 0.49), ("fafafa", "5c5c5c", 0.49),
    ])
    func sparseImportsFitInksToRowOpacity(background: String, foreground: String, limit: Double) throws {
        let source = "background=\(background)\nforeground=\(foreground)"
        for opacity in [0, 0.03, 0.07, 0.20, 0.30, 0.40, 0.45, 0.49] where opacity <= limit {
            let theme = try imported("\(source)\nloopflow-selection-opacity=\(opacity)").theme
            #expect(theme.palette.definition.selectionFill.opacity == opacity)
            #expect(theme.readabilityErrors.isEmpty, "Opacity \(opacity)")
        }
    }

    @Test(arguments: [
        ("1e1e2e", "8c8fa1", "#ACB2BA", Ground.surface, "2.99:1"),
        ("ffffff", "171615", "#3F5A7F", Ground.desk, "2.96:1"),
    ])
    func selectedRowFocusRingBlocksApply(
        background: String, foreground: String, ink: String, ground: Ground, measured: String
    ) throws {
        let store = AppearanceStore(paths: .temporary(), systemDark: true)
        let source = "background=\(background)\nforeground=\(foreground)\nloopflow-selection-opacity=0.30"
        try store.importTheme("\(source)\nloopflow-accent-ink=\(ink)")

        let colors = store.selectedTheme.palette.definition
        for base in Ground.allCases {
            #expect(colors.accentInk.contrast(colors[base]) >= 4.5)
        }
        let selected = colors.selectionFill.over(colors[ground])
        #expect(colors.accentInk.contrast(selected) < 3)
        #expect(store.draftErrors == [
            "App selected row focus ring on \(ground.name) has \(measured) contrast; requires 3:1 (\(ink) on \(selected.css))."
        ])
        #expect(!store.canApply)

        try store.importTheme(source)
        #expect(store.draftErrors.isEmpty)
        #expect(store.canApply)
    }

    @Test(arguments: [("000000", "808080", 0.46), ("ffffff", "171615", 0.50)])
    func unreadableRowOpacityBlocksApplyWithoutClamping(background: String, foreground: String, opacity: Double) throws {
        let store = AppearanceStore(paths: .temporary(), systemDark: false)
        try store.importTheme("background=\(background)\nforeground=\(foreground)\nloopflow-selection-opacity=\(opacity)")
        #expect(store.selectedTheme.palette.definition.selectionFill.opacity == opacity)
        #expect(store.draftErrors.contains { $0.hasPrefix("App selected row text on ") })
        #expect(!store.canApply)
    }

    @Test(arguments: ["loopflow-selection-fill", "loopflow-text"], ["", "\nloopflow-selection-opacity=0.30"])
    func sparseImportsFitInksToExplicitRowTint(key: String, opacity: String) throws {
        let theme = try imported("background=1e1e2e\nforeground=8c8fa1\n\(key)=#FFFFFF\(opacity)").theme
        #expect(theme.palette.definition.selectionFill.rgb == ThemeRGB(0xFFFFFF))
        #expect(theme.readabilityErrors.isEmpty)
    }

    @Test func mutedRowTintKeepsTheOriginalGround() throws {
        let theme = try imported("""
        background=1e1e2e
        foreground=8c8fa1
        loopflow-selection-fill=#585B70
        loopflow-selection-opacity=0.45
        """).theme
        #expect(theme.palette.definition.background == ThemeRGB(0x1E1E2E))
        #expect(theme.readabilityErrors.isEmpty)
    }

    @Test func selectedDiffLineContrastBlocksApplyUntilTextReadsOnTheWell() throws {
        let store = AppearanceStore(paths: .temporary(), systemDark: false)
        try store.importTheme("background=ffffff\nforeground=000000\nloopflow-text=#606060\nloopflow-accent-ink=#38547B")
        #expect(!store.canApply)
        #expect(store.draftErrors.contains { $0.hasPrefix("App selected diff line text on code well ") })
        store.editTheme { palette, _ in palette.text = ThemeRGB(0x242424) }
        #expect(store.canApply)
    }

    @Test func omittedTextSelectionColorsFollowOverrides() throws {
        let source = "background=ffffff\nforeground=171615"
        let desk = try imported(source).theme.palette.definition.textSelectionFill
        let adjusted = try imported(source + "\nloopflow-desk=\(desk.css)").theme.palette.definition
        #expect(adjusted.desk == desk)
        #expect(adjusted.textSelectionPaint.over(desk).contrast(desk) >= 1.25)

        let cursor = try imported(source + "\nloopflow-selection-opacity=0.42").theme.palette.definition
        #expect(cursor.readabilityErrors.isEmpty)
        let row = cursor.selectionFill.over(cursor.stageUnfocused)
        let selected = cursor.textSelectionPaint.over(row)
        #expect(cursor.text.contrast(selected) < 4.5)
        #expect(cursor.textSelectionInk.contrast(selected) >= 4.5)

        let darkFill = try imported(source + "\nloopflow-text-selection-fill=#171615").theme.palette.definition
        #expect(darkFill.textSelectionFill == ThemeRGB(0x171615))
        #expect(darkFill.textSelectionInk.contrast(darkFill.textSelectionFill) >= 4.5)
    }

    @Test("Muted dark Ghostty imports keep selected rows readable", arguments: [
        ("000000", "808080"), ("1e1e2e", "8c8fa1"), ("282a36", "6272a4"),
    ])
    func mutedDarkImports(background: String, foreground: String) throws {
        let theme = try imported("""
        background=\(background)
        foreground=\(foreground)
        palette=1=400000
        palette=2=003000
        """).theme
        #expect(theme.readabilityErrors.isEmpty, "\(theme.readabilityErrors)")
    }

    @Test func midtoneAndSaturatedThemesStayReadable() throws {
        let colors = ["707070", "777777", "808080", "FF0000", "00FF00", "0000FF"]
        for background in colors {
            for foreground in colors {
                let source = "background=\(background)\nforeground=\(foreground)\npalette=4=\(foreground)"
                let theme = try ThemeFile.parse(Data(source.utf8), name: "\(background)/\(foreground)").theme
                #expect(theme.readabilityErrors.isEmpty, "\(theme.name)")
            }
        }
    }

    #if canImport(GhosttyKit)
    @Test func defaultConfigurationLoadsAfterInitialAppearance() throws {
        // This crosses the formerly crashing boundary without a surface or PTY.
        let manager = GhosttyManager.shared
        try manager.applyTheme(.light)
        manager.initialize()
        #expect(manager.state == .ready)
        try manager.applyTheme(.dark)
        #expect(manager.theme.name == "Loopflow Dark")
    }

    @Test(arguments: [nil, false, true] as [Bool?])
    func themeOverridesColorsAndKeepsFontSettings(personalThickening: Bool?) throws {
        try #require(GhosttyManager.libraryReady)
        let baseline = try #require(ghostty_config_new())
        defer { ghostty_config_free(baseline) }
        try GhosttyThemeConfiguration.load(GhosttyManager.loopflowConfig, into: baseline)
        try GhosttyThemeConfiguration.load("""
        background=112233
        foreground=445566
        font-size=19
        \(personalThickening.map { "font-thicken=\($0)" } ?? "")
        \((0..<256).map { "palette=\($0)=123456" }.joined(separator: "\n"))
        cursor-color=123456
        cursor-text=654321
        selection-background=123456
        selection-foreground=654321
        search-background=123456
        search-foreground=654321
        search-selected-background=123456
        search-selected-foreground=654321
        theme=light:/unread-light,dark:/unread-dark

        """, into: baseline)
        try GhosttyThemeConfiguration.load(GhosttyManager.embeddedConfig, into: baseline)
        ghostty_config_finalize(baseline)
        let darkImport = try imported("""
        background=171924
        foreground=CAD2EF
        font-thicken=true
        cursor-color=AABBCC
        cursor-text=222222
        selection-background=304060
        selection-foreground=FFFFFF
        """).theme
        for theme in ThemeDefinition.builtins + [darkImport, try imported("background=FFF4DF\nforeground=34291F").theme] {
            let candidate = try GhosttyThemeConfiguration.candidate(theme, baseline: baseline)
            defer { ghostty_config_free(candidate) }
            var thickened = false
            try #require(ghostty_config_get(candidate, &thickened, "font-thicken", 12))
            #expect(thickened == (personalThickening ?? false))
            var size: Float = 0
            #expect(ghostty_config_get(candidate, &size, "font-size", 9))
            #expect(size == 19)
            #expect(ghostty_config_diagnostics_count(candidate) == 0)

            let expected = ["cursor-color": theme.terminal.cursor, "cursor-text": theme.terminal.cursorText,
                            "selection-background": theme.terminal.selectionBackground,
                            "selection-foreground": theme.terminal.selectionForeground,
                            "search-background": theme.terminal.selectionBackground,
                            "search-foreground": theme.terminal.selectionForeground,
                            "search-selected-background": theme.terminal.selectionBackground,
                            "search-selected-foreground": theme.terminal.selectionForeground]
            for (key, expectedColor) in expected {
                var color = ghostty_config_color_s()
                #expect(key.withCString { ghostty_config_get(candidate, &color, $0, UInt(key.utf8.count)) })
                #expect(ThemeRGB(UInt32(color.r) << 16 | UInt32(color.g) << 8 | UInt32(color.b)) == expectedColor)
            }
        }
    }

    @Test(arguments: [
        "background", "foreground", "cursor-color", "cursor-text",
        "selection-background", "selection-foreground", "search-background", "search-foreground",
        "search-selected-background", "search-selected-foreground", "palette",
    ])
    func validationRejectsEachConflictingCompiledColor(key: String) throws {
        try #require(GhosttyManager.libraryReady)
        let baseline = try #require(ghostty_config_new())
        defer { ghostty_config_free(baseline) }
        let candidate = try GhosttyThemeConfiguration.candidate(.dark, baseline: baseline)
        defer { ghostty_config_free(candidate) }
        let value = key == "palette" ? "255=123456" : "123456"
        try GhosttyThemeConfiguration.load("\(key)=\(value)\n", into: candidate)
        ghostty_config_finalize(candidate)
        #expect(throws: ThemeError.self) { try GhosttyThemeConfiguration.validate(.dark, config: candidate) }
    }

    @Test(arguments: ["cell-foreground", "cell-background", ""])
    func unresolvedCompiledColorCannotPassValidation(value: String) throws {
        try #require(GhosttyManager.libraryReady)
        let baseline = try #require(ghostty_config_new())
        defer { ghostty_config_free(baseline) }
        let candidate = try GhosttyThemeConfiguration.candidate(.dark, baseline: baseline)
        defer { ghostty_config_free(candidate) }
        try GhosttyThemeConfiguration.load("cursor-color=\(value)\n", into: candidate)
        ghostty_config_finalize(candidate)
        #expect(throws: ThemeError.self) { try GhosttyThemeConfiguration.validate(.dark, config: candidate) }
    }
    #endif

    @Test func weakDimTextKeepsTheThemeAsImported() async throws {
        try await withThemeServer { location, paths in
            let store = try await AppearanceStore.loaded(paths: paths, systemDark: false, location: location)
            try store.importTheme("background=FFFFFF\nforeground=000000\npalette=1=000000")
            await store.apply()
            #expect(store.effectiveTheme.terminal.indexed[1].hex == 0)
            #expect(store.failure == nil)
            #expect(store.effectiveTheme.terminal.foreground.hex == 0)
            #expect(store.library.fileNames == ["Personal"])
        }
    }
}
#endif
