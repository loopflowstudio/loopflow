import LoopflowDesign
import Testing

struct ThemeChoiceTests {
    @Test func declarationsResolveEachSideAndKeepKnownNamesForEditing() throws {
        var library = ThemeLibrary()
        let fig = try #require(library.resolve("Fig"))
        let folio = try #require(library.resolve("Folio"))
        let broken = unreadable("Broken", from: fig)
        let pale = unreadable("Pale", from: folio)
        library[broken.name, from: .personal] = broken
        library[pale.name, from: .ghostty] = pale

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
        library[override.name, from: .personal] = override
        check("Broken", override, override, selection: .pinned(name: "Broken", dark: true), problems: [darkError])
    }

    @Test func defaultNamesHonorReadableOverridesAndReportUnreadableOnes() throws {
        var library = ThemeLibrary()
        let folio = try #require(library.resolve("Folio"))
        let custom = ThemeDefinition(name: "Loopflow Light", palette: folio.palette, terminal: folio.terminal)
        library[custom.name, from: .personal] = custom
        for text in [nil, "dark:Fig", "Onxy", "Loopflow Light"] {
            let result = ThemeChoice.resolve(text, in: library)
            #expect(result.light == custom)
            #expect(result.problems == (text == "Onxy" ? [.unknown("Onxy")] : []))
        }
        #expect(ThemeChoice.resolve(custom.name, in: library).dark == custom)

        let broken = unreadable("Loopflow Dark", from: .dark)
        library[broken.name, from: .personal] = broken
        for text in [nil, "Loopflow Dark"] {
            let result = ThemeChoice.resolve(text, in: library)
            #expect(result.dark == .dark)
            #expect(result.light == (text == nil ? custom : .dark))
            #expect(result.problems == [.unreadable(broken.name, broken.readabilityErrors)])
        }
        #expect(ThemeChoice.resolve("Fig", in: library).problems.isEmpty)
    }

    @Test func onlyTheWinningFileCanExplainAMissingName() {
        for sources: [ThemeLibrary.Source] in [[.ghostty, .personal], [.personal, .ghostty]] {
            var library = ThemeLibrary()
            for source in sources {
                library.add("Night", from: source) { throw ThemeError(source.rawValue) }
            }
            let result = ThemeChoice.resolve("light:Night,dark:Night", in: library)
            #expect(result.problems == [.unparsed(.init(name: "Night", source: .personal, detail: "personal"))])
            #expect(result.light == .light)
            #expect(result.dark == .dark)
        }

        var library = ThemeLibrary()
        library.add("Night", from: .ghostty) { throw ThemeError("bad") }
        #expect(ThemeChoice.resolve("Night", in: library).problems == [
            .unparsed(.init(name: "Night", source: .ghostty, detail: "bad"))
        ])
        library["Night", from: .personal] = .dark
        #expect(ThemeChoice.resolve("Night", in: library).problems.isEmpty)
        for name in ["Fig", "Loopflow Light", "Loopflow Dark"] {
            library.add(name, from: .ghostty) { throw ThemeError("bad") }
            #expect(ThemeChoice.resolve(name, in: library).problems.isEmpty)
        }
        #expect(ThemeChoice.resolve(nil, in: library).problems.isEmpty)
    }

    @Test func brokenPersonalOverrideReportsEvenWithAStandInUntilRepaired() throws {
        var library = ThemeLibrary()
        let fig = try #require(library.resolve("Fig"))
        library.add("Fig", from: .personal) { throw ThemeError("bad") }
        let result = ThemeChoice.resolve("Fig", in: library)
        #expect(result.light == fig)
        #expect(result.problems == [.unparsed(.init(name: "Fig", source: .personal, detail: "bad"))])
        library["Fig", from: .personal] = fig
        #expect(library.unparsed.isEmpty)
        #expect(ThemeChoice.resolve("Fig", in: library).problems.isEmpty)

        let night = unreadable("Night", from: fig)
        library["Night", from: .ghostty] = night
        library.add("Night", from: .personal) { throw ThemeError("bad") }
        let fallback = ThemeChoice.resolve("Night", in: library)
        #expect(fallback.dark == .dark)
        #expect(fallback.problems == [
            .unparsed(.init(name: "Night", source: .personal, detail: "bad")),
            .unreadable("Night", night.readabilityErrors)
        ])
    }

    @Test func brokenPersonalDefaultOnlyMattersWhenUsed() {
        var library = ThemeLibrary()
        library.add("Loopflow Dark", from: .personal) { throw ThemeError("bad") }
        let problem = ThemeChoice.Problem.unparsed(.init(name: "Loopflow Dark", source: .personal, detail: "bad"))
        for text in [nil, "light:Folio", "Loopflow Dark"] {
            let result = ThemeChoice.resolve(text, in: library)
            #expect(result.dark == .dark)
            #expect(result.problems == [problem])
        }
        #expect(ThemeChoice.resolve("Onxy", in: library).problems == [.unknown("Onxy"), problem])
        #expect(ThemeChoice.resolve("Fig", in: library).problems.isEmpty)
        #expect(ThemeChoice.resolve("dark:Fig", in: library).problems.isEmpty)
    }

    private func unreadable(_ name: String, from theme: ThemeDefinition) -> ThemeDefinition {
        var terminal = theme.terminal
        terminal.foreground = terminal.background
        return ThemeDefinition(name: name, palette: theme.palette, terminal: terminal)
    }
}
