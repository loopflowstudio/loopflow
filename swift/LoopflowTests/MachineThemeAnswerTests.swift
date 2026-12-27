import Foundation
import Loopflow
import LoopflowDesign
import Testing
@testable import LoopflowMobile

struct MachineThemeAnswerTests {
    @Test func declarationRequiresFilesAndPreservesTheirContents() throws {
        var fixture = try loadFixture("theme_declaration.json")
        let answer = try RawJSON(loadFixtureData("theme_declaration.json")).decode(MachineThemeAnswer.self)
        #expect(answer.choice == .single("dark"))
        #expect(answer.library.resolve("dark")?.terminal.background.hex == 0x171924)
        let encoded = try JSONSerialization.jsonObject(with: JSONEncoder().encode(answer.themes)) as? NSArray
        #expect(encoded == fixture.removeValue(forKey: "themes") as? NSArray)
        let old = RawJSON(try JSONSerialization.data(withJSONObject: fixture))
        #expect(throws: DecodingError.self) { try old.decode(MachineThemeAnswer.self) }
    }

    @Test func personalOverridesBuiltinsAndBuiltinsOverrideGhostty() throws {
        let files = [
            ["name": "Fig", "source": "personal", "text": ThemeFile.text(.light)],
            ["name": "Fig", "source": "ghostty", "text": ThemeFile.text(.dark)],
            ["name": "Loopflow Light", "source": "ghostty", "text": ThemeFile.text(.dark)],
        ]
        let library = try library(files)
        #expect(library.resolve("Fig")?.terminal == ThemeDefinition.light.terminal)
        #expect(library.resolve("Loopflow Light") == .light)
    }

    @Test func malformedPersonalFileLeavesTheGhosttyFileAvailable() throws {
        let library = try library([
            ["name": "Latte", "source": "personal", "text": "broken"],
            ["name": "Latte", "source": "ghostty", "text": "background=eff1f5\nforeground=4c4f69"]
        ])
        #expect(library.problems.count == 1)
        #expect(library.resolve("Latte")?.terminal.background.hex == 0xEFF1F5)
    }

    private func library(_ files: [[String: String]]) throws -> ThemeLibrary {
        var fixture = try loadFixture("theme_declaration.json")
        fixture["themes"] = files
        return try RawJSON(JSONSerialization.data(withJSONObject: fixture)).decode(MachineThemeAnswer.self).library
    }
}
