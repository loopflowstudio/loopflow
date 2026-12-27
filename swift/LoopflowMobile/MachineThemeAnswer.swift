import Foundation
import Loopflow
import LoopflowDesign

struct ChosenThemeFile: Codable, Sendable {
    enum Source: String, Codable, Sendable { case personal, ghostty }

    let name: String
    let source: Source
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

    public func resolved() -> (light: ThemeDefinition, dark: ThemeDefinition) {
        var library = ThemeLibrary()
        for file in themes {
            guard let theme = try? ThemeFile.parse(Data(file.text.utf8), name: file.name).theme else { continue }
            switch file.source {
            case .personal: library.yours[file.name] = theme
            case .ghostty: library.ghostty[file.name] = theme
            }
        }

        func readable(_ name: String) -> ThemeDefinition? {
            guard let theme = library.resolve(name), theme.readabilityErrors.isEmpty else { return nil }
            return theme
        }
        switch file.text.flatMap(ThemeChoice.parse) {
        case .single(let name):
            let theme = readable(name)
            return (theme ?? .light, theme ?? .dark)
        case .pair(let light, let dark):
            return (light.flatMap(readable) ?? .light, dark.flatMap(readable) ?? .dark)
        case nil:
            return (.light, .dark)
        }
    }
}
