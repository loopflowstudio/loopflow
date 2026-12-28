import LoopflowDesign
import Testing

struct ThemeNoticeTests {
    let local = ThemeNotice.Places.onMachine(config: "/config.yaml", themes: "/my themes", ghostty: "/ghostty//")
    let away = ThemeNotice.Places.away(config: "/config.yaml")

    @Test func eachProblemPointsToItsOwnRepair() {
        let missing = ThemeChoice.Problem.unknown("Onxy")
        #expect(missing.sentence == "No theme named “Onxy”. Using Loopflow’s default.")
        #expect(missing.detail == nil)
        #expect(missing.fix(in: local) == "Fix theme: in /config.yaml with a built-in name or a file in /my themes.")
        #expect(missing.fix(in: away) == "Fix theme: in /config.yaml on your Machine, or choose a theme in Loopflow Desktop’s Settings → Appearance.")

        let contrast = ThemeChoice.Problem.unreadable("Pale", ["Text", "Link"])
        #expect(contrast.sentence == "“Pale” fails readability checks. Using Loopflow’s default.")
        #expect(contrast.detail == "Text\nLink")
        #expect(contrast.fix(in: local) == "Customize “Pale” to repair its colors, or pick another theme.")
        #expect(contrast.fix(in: away) == "Repair its colors in Loopflow Desktop’s Settings → Appearance.")

        let personal = ThemeChoice.Problem.unparsed(.init(name: "Latte", source: .personal, detail: "Line 1"))
        #expect(personal.sentence == "Couldn’t read your theme file “Latte”.")
        #expect(personal.detail == "Line 1")
        #expect(personal.fix(in: local) == "Repair or remove /my themes/Latte.")
        #expect(personal.fix(in: away) == "Repair or remove “Latte” in your Machine’s themes folder.")

        let file = ThemeLibrary.Unparsed(name: "Night Sky", source: .ghostty, detail: "Line 2")
        let ghostty = ThemeChoice.Problem.unparsed(file)
        #expect(ghostty.sentence == "Couldn’t read Ghostty theme file “Night Sky”.")
        #expect(ghostty.detail == "Line 2")
        #expect(local.filePath(for: file) == "/ghostty/Night Sky")
        #expect(away.filePath(for: file) == nil)
        #expect(ghostty.fix(in: local) == "Repair /ghostty/Night Sky, or fix theme: in /config.yaml.")
        #expect(ghostty.fix(in: away) == "Repair “Night Sky” in Ghostty’s themes folder on your Machine, or fix theme: in /config.yaml.")
        #expect(ghostty.fix(in: .onMachine(config: "/config.yaml", themes: "/", ghostty: nil)) == ghostty.fix(in: away))
    }

    @Test func bannerShowsOneSentenceOrTheProblemCount() throws {
        #expect(ThemeNotice([], places: local) == nil)
        let single = try #require(ThemeNotice([.unknown("Onxy")], places: local))
        #expect(single.title == "Theme problem")
        #expect(single.summary == single.problems[0].sentence)
        let pair = try #require(ThemeNotice([.unknown("Onxy"), .unknown("Day")], places: away))
        #expect(pair.title == "2 theme problems")
        #expect(pair.summary == pair.title)
    }
}
