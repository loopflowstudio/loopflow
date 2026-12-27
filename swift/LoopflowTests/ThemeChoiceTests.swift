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
        let cases: [(String?, ThemeDefinition, ThemeDefinition, Bool, String?, String?, [ThemeChoice.Problem])] = [
            (nil, .light, .dark, true, nil, nil, []),
            ("  ", .light, .dark, true, nil, nil, []),
            (",", .light, .dark, true, nil, nil, []),
            ("Fig", fig, fig, false, nil, "Fig", []),
            ("Folio", folio, folio, false, "Folio", nil, []),
            ("Onxy", .light, .dark, true, nil, nil, [unknown]),
            ("Broken", .dark, .dark, false, nil, "Broken", [darkError]),
            ("Pale", .light, .light, false, "Pale", nil, [lightError]),
            ("light:Folio,dark:Fig", folio, fig, true, "Folio", "Fig", []),
            ("light:Fig", fig, .dark, true, "Fig", nil, []),
            ("dark:Fig", .light, fig, true, nil, "Fig", []),
            ("light:Folio,dark:Onxy", folio, .dark, true, "Folio", nil, [unknown]),
            ("light:Broken,dark:Fig", .light, fig, true, "Broken", "Fig", [darkError]),
            ("dark:Broken,light:Pale", .light, .dark, true, "Pale", "Broken", [lightError, darkError]),
            ("light:Onxy,dark:Onxy", .light, .dark, true, nil, nil, [unknown]),
            ("light:Broken,dark:Broken", .light, .dark, true, "Broken", "Broken", [darkError]),
        ]

        for (text, light, dark, followsSystem, lightName, darkName, problems) in cases {
            let result = ThemeChoice.resolve(text, in: library)
            #expect(result.theme(dark: false) == light, "\(text ?? "unset")")
            #expect(result.theme(dark: true) == dark, "\(text ?? "unset")")
            #expect(result.followsSystem == followsSystem)
            #expect(result.declaredLight == lightName)
            #expect(result.declaredDark == darkName)
            #expect(result.problems == problems)
            if result.problems.isEmpty {
                let pinned = followsSystem ? nil : lightName ?? darkName
                #expect(light == library.resolve(pinned ?? lightName ?? ThemeDefinition.light.name))
                #expect(dark == library.resolve(pinned ?? darkName ?? ThemeDefinition.dark.name))
            }
        }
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
