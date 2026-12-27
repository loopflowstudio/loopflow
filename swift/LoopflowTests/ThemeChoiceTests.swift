import LoopflowDesign
import Testing

struct ThemeChoiceTests {
    @Test func declarationsResolveEachSideAndKeepKnownNamesForEditing() throws {
        var library = ThemeLibrary()
        let fig = try #require(library.resolve("Fig"))
        let folio = try #require(library.resolve("Folio"))
        let broken = unreadable("Broken", from: fig)
        let pale = unreadable("Pale", from: folio)
        library.yours[broken.name] = broken
        library.ghostty[pale.name] = pale

        let unknown = ThemeChoice.Problem.unknown("Onxy")
        let darkError = ThemeChoice.Problem.unreadable("Broken", broken.readabilityErrors)
        let lightError = ThemeChoice.Problem.unreadable("Pale", pale.readabilityErrors)

        func check(_ text: String?, _ light: ThemeDefinition, _ dark: ThemeDefinition,
                   selection: ThemeChoice.Selection? = nil, problems: [ThemeChoice.Problem] = []) {
            let result = ThemeChoice.resolve(text, in: library)
            let context = Comment(rawValue: text ?? "unset")
            #expect(result.theme(dark: false) == light, context)
            #expect(result.theme(dark: true) == dark, context)
            #expect(result.selection == (selection ?? .system(light: light.name, dark: dark.name)), context)
            #expect(result.problems == problems, context)
        }

        for text in [nil, "  ", ","] { check(text, .light, .dark) }
        check("Fig", fig, fig, selection: .pinned(name: "Fig", dark: true))
        check("Folio", folio, folio, selection: .pinned(name: "Folio", dark: false))
        check("Onxy", .light, .dark, problems: [unknown])
        check("Broken", .dark, .dark, selection: .pinned(name: "Broken", dark: true), problems: [darkError])
        check("Pale", .light, .light, selection: .pinned(name: "Pale", dark: false), problems: [lightError])

        check("light:Folio,dark:Fig", folio, fig)
        check("light:Fig", fig, .dark)
        check("dark:Fig", .light, fig)
        check("light:Folio,dark:Onxy", folio, .dark, problems: [unknown])
        check("light:Broken,dark:Fig", .light, fig,
              selection: .system(light: "Broken", dark: "Fig"), problems: [darkError])
        check("dark:Broken,light:Pale", .light, .dark,
              selection: .system(light: "Pale", dark: "Broken"), problems: [lightError, darkError])
        check("light:Onxy,dark:Onxy", .light, .dark, problems: [unknown])
        check("light:Broken,dark:Broken", .light, .dark,
              selection: .system(light: "Broken", dark: "Broken"), problems: [darkError])

        // Even a light override of Loopflow Dark leaves the dark file selected for repair.
        let override = ThemeDefinition(name: "Loopflow Dark", palette: folio.palette, terminal: folio.terminal)
        library.yours[override.name] = override
        check("Broken", override, override, selection: .pinned(name: "Broken", dark: true), problems: [darkError])
    }

    @Test func defaultNamesHonorReadableOverridesAndReportUnreadableOnes() throws {
        var library = ThemeLibrary()
        let folio = try #require(library.resolve("Folio"))
        let custom = ThemeDefinition(name: "Loopflow Light", palette: folio.palette, terminal: folio.terminal)
        library.yours[custom.name] = custom
        for text in [nil, "dark:Fig", "Onxy", "Loopflow Light"] {
            let result = ThemeChoice.resolve(text, in: library)
            #expect(result.light == custom)
            #expect(result.problems == (text == "Onxy" ? [.unknown("Onxy")] : []))
        }
        #expect(ThemeChoice.resolve(custom.name, in: library).dark == custom)

        let broken = unreadable("Loopflow Dark", from: .dark)
        library.yours[broken.name] = broken
        for text in [nil, "Loopflow Dark"] {
            let result = ThemeChoice.resolve(text, in: library)
            #expect(result.dark == .dark)
            #expect(result.light == (text == nil ? custom : .dark))
            #expect(result.problems == [.unreadable(broken.name, broken.readabilityErrors)])
        }
        #expect(ThemeChoice.resolve("Fig", in: library).problems.isEmpty)
    }

    private func unreadable(_ name: String, from theme: ThemeDefinition) -> ThemeDefinition {
        var terminal = theme.terminal
        terminal.foreground = terminal.background
        return ThemeDefinition(name: name, palette: theme.palette, terminal: terminal)
    }
}
