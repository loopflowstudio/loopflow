import Foundation
import Loopflow
import LoopflowDesign
import Testing
@testable import LoopflowMobile

struct MachineThemeAnswerTests {
    @Test func declarationRequiresFilesAndPreservesTheirContents() throws {
        let data = try loadFixtureData("theme_declaration.json")
        let answer = try RawJSON(data).decode(MachineThemeAnswer.self)
        let pair = answer.resolved()
        #expect(pair.light.terminal.background.hex == 0x171924)
        #expect(pair.light == pair.dark)

        var fixture = try JSONDecoder().decode([String: JSONValue].self, from: data)
        let themes = fixture.removeValue(forKey: "themes")
        #expect(try JSONDecoder().decode(JSONValue.self, from: JSONEncoder().encode(answer.themes)) == themes)
        let old = RawJSON(try JSONEncoder().encode(fixture))
        #expect(throws: DecodingError.self) { try old.decode(MachineThemeAnswer.self) }
    }

    @Test func personalOverridesBuiltinsAndBuiltinsOverrideGhostty() throws {
        let pair = try resolved("light:Fig,dark:Loopflow Light", [
            ["name": "Fig", "source": "personal", "text": ThemeFile.text(.light)],
            ["name": "Fig", "source": "ghostty", "text": ThemeFile.text(.dark)],
            ["name": "Loopflow Light", "source": "ghostty", "text": ThemeFile.text(.dark)],
        ])
        #expect(pair.light.name == "Fig")
        #expect(pair.light.terminal == ThemeDefinition.light.terminal)
        #expect(pair.dark == .light)
    }

    @Test func malformedPersonalFileLeavesTheGhosttyFileAvailable() throws {
        let pair = try resolved("Latte", [
            ["name": "Latte", "source": "personal", "text": "broken"],
            ["name": "Latte", "source": "ghostty", "text": "background=eff1f5\nforeground=4c4f69"]
        ])
        #expect(pair.light.terminal.background.hex == 0xEFF1F5)
    }

    private func resolved(_ value: String, _ files: [[String: String]]) throws -> (light: ThemeDefinition, dark: ThemeDefinition) {
        var fixture = try loadFixture("theme_declaration.json")
        fixture["value"] = value
        fixture["themes"] = files
        return try RawJSON(JSONSerialization.data(withJSONObject: fixture)).decode(MachineThemeAnswer.self).resolved()
    }
}
