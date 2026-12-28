import Foundation
import Loopflow
import LoopflowDesign

struct ChosenThemeFile: Codable, Sendable {
    let name: String
    let source: ThemeLibrary.Source
    let text: String
}

public struct MachineThemeAnswer: Decodable, Sendable {
    let file: ConfigurationFileValue
    let themes: [ChosenThemeFile]

    private enum CodingKeys: CodingKey { case themes }

    public init(from decoder: Decoder) throws {
        file = try ConfigurationFileValue(from: decoder)
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        themes = try fields.decode([ChosenThemeFile].self, forKey: .themes)
    }

    public func read() -> MachineTheme {
        var library = ThemeLibrary()
        for file in themes {
            library.add(file.name, from: file.source) {
                try ThemeFile.parse(Data(file.text.utf8), name: file.name)
            }
        }
        let resolved = ThemeChoice.resolve(file.text, in: library)
        return MachineTheme(resolved: resolved, notice: ThemeNotice(resolved.problems, places: .away(config: file.path)))
    }
}

public struct MachineTheme: Equatable, Sendable {
    public let resolved: ThemeChoice.Resolved
    public let notice: ThemeNotice?

    public static let defaults = MachineTheme(resolved: ThemeChoice.resolve(nil, in: ThemeLibrary()), notice: nil)
}
