import Foundation
import Loopflow
import LoopflowDesign
import Testing
@testable import LoopflowMobile

struct MachineThemeAnswerTests {
    @Test func declarationRequiresFilesAndPreservesTheirContents() throws {
        let data = try loadFixtureData("theme_declaration.json")
        let answer = try RawJSON(data).decode(MachineThemeAnswer.self)
        let pair = answer.read().resolved
        #expect(pair.light.terminal.background.hex == 0x171924)
        #expect(pair.light == pair.dark)

        var fixture = try JSONDecoder().decode([String: JSONValue].self, from: data)
        let themes = fixture.removeValue(forKey: "themes")
        #expect(try JSONDecoder().decode(JSONValue.self, from: JSONEncoder().encode(answer.themes)) == themes)
        let old = RawJSON(try JSONEncoder().encode(fixture))
        #expect(throws: DecodingError.self) { try old.decode(MachineThemeAnswer.self) }
    }

    @Test func personalOverridesBuiltinsAndBuiltinsOverrideGhostty() throws {
        let pair = try read("light:Fig,dark:Loopflow Light", [
            ["name": "Fig", "source": "personal", "text": ThemeFile.text(.light)],
            ["name": "Fig", "source": "ghostty", "text": ThemeFile.text(.dark)],
            ["name": "Loopflow Light", "source": "ghostty", "text": ThemeFile.text(.dark)],
        ]).resolved
        #expect(pair.light.name == "Fig")
        #expect(pair.light.terminal == ThemeDefinition.light.terminal)
        #expect(pair.dark == .light)
    }

    @Test func malformedPersonalFileLeavesTheGhosttyFileAvailable() throws {
        let theme = try read("Latte", [
            ["name": "Latte", "source": "personal", "text": "broken"],
            ["name": "Latte", "source": "ghostty", "text": "background=eff1f5\nforeground=4c4f69"]
        ])
        #expect(theme.resolved.light.terminal.background.hex == 0xEFF1F5)
        #expect(theme.notice?.problems.map(\.sentence) == ["Couldn’t read your theme file “Latte”."])
    }

    @Test func reportsBothSidesWithAllContrastErrorsAndTheMachinePath() throws {
        let text = "background=ffffff\nforeground=000000\nloopflow-text=ffffff"
        let broken = try ThemeFile.parse(Data(text.utf8), name: "Broken").theme
        let theme = try read("light:Broken,dark:Onxy", [
            ["name": "Broken", "source": "personal", "text": text]
        ])
        #expect(theme.resolved.light == .light)
        #expect(theme.resolved.dark == .dark)
        let notice = try #require(theme.notice)
        #expect(notice.title == "2 theme problems")
        #expect(notice.fix.contains("/fixture/config.yaml"))
        #expect(notice.problems == [
            .init(sentence: "“Broken” fails readability checks. Using Loopflow’s default.", machine: broken.readabilityErrors.joined(separator: "\n")),
            .init(sentence: "No theme named “Onxy”. Using Loopflow’s default.", machine: nil)
        ])
    }

    @Test func parseErrorReplacesUnknownNameInSourceOrder() throws {
        let ghostty = ["name": "Night", "source": "ghostty", "text": "broken"]
        let personal = ["name": "Night", "source": "personal", "text": "# Theme\nbroken"]
        let first = try #require(read("Night", [ghostty]).notice)
        #expect(first.title == "Theme problem")
        #expect(first.problems == [
            .init(sentence: "Couldn’t read Ghostty theme file “Night”.", machine: "Line 1: expected key = value.")
        ])
        let both = try #require(read("Night", [ghostty, personal]).notice)
        #expect(both.problems == [
            .init(sentence: "Couldn’t read your theme file “Night”.", machine: "Line 2: expected key = value.")
        ])
    }

    @Test func cleanAndShadowedGhosttyFilesStayQuiet() throws {
        #expect(try read(nil, []).notice == nil)
        let theme = try read("light:Latte,dark:Fig", [
            ["name": "Latte", "source": "ghostty", "text": "background=white"],
            ["name": "Latte", "source": "personal", "text": ThemeFile.text(.light)],
            ["name": "Fig", "source": "ghostty", "text": "background=black"]
        ])
        #expect(theme.notice == nil)
    }

    private func read(_ value: String?, _ files: [[String: String]]) throws -> MachineTheme {
        var fixture = try loadFixture("theme_declaration.json")
        fixture["value"] = value as Any
        fixture["themes"] = files
        return try RawJSON(JSONSerialization.data(withJSONObject: fixture)).decode(MachineThemeAnswer.self).read()
    }
}
