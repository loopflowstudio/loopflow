import Foundation
import Loopflow
import LoopflowDesign

enum ThemeFileSource: String, Codable, Sendable {
    case personal, ghostty
}

struct ChosenThemeFile: Codable, Sendable {
    let name: String
    let source: ThemeFileSource
    let text: String
}

/// The declaration and the matching files from the paired Machine's folders.
public struct MachineThemeAnswer: Decodable, Sendable {
    public let file: ConfigurationFileValue
    let themes: [ChosenThemeFile]

    private enum CodingKeys: CodingKey { case themes }

    public init(from decoder: Decoder) throws {
        file = try ConfigurationFileValue(from: decoder)
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        themes = try fields.decode([ChosenThemeFile].self, forKey: .themes)
    }

    public var choice: ThemeChoice? { file.text.flatMap(ThemeChoice.parse) }

    public var library: ThemeLibrary {
        var library = ThemeLibrary()
        for file in themes {
            do {
                let theme = try ThemeFile.parse(Data(file.text.utf8), name: file.name).theme
                switch file.source {
                case .personal: library.yours[file.name] = theme
                case .ghostty: library.ghostty[file.name] = theme
                }
            } catch {
                library.problems.append("\(file.name): \(error.localizedDescription)")
            }
        }
        return library
    }
}
