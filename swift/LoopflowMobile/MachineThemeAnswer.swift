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

    public func read() -> MachineTheme {
        var library = ThemeLibrary()
        var personal: [(name: String, problem: MachineThemeNotice.Problem)] = []
        var ghostty: [String: MachineThemeNotice.Problem] = [:]
        for file in themes {
            do {
                let theme = try ThemeFile.parse(Data(file.text.utf8), name: file.name).theme
                switch file.source {
                case .personal: library.yours[file.name] = theme
                case .ghostty: library.ghostty[file.name] = theme
                }
            } catch {
                let detail = [error.localizedDescription]
                switch file.source {
                case .personal:
                    personal.append((file.name, .init(sentence: "Couldn’t read your theme file “\(file.name)”.", machine: detail)))
                case .ghostty:
                    ghostty[file.name] = .init(sentence: "Couldn’t read Ghostty theme file “\(file.name)”.", machine: detail)
                }
            }
        }

        let resolved = ThemeChoice.resolve(file.text, in: library)
        var problems = resolved.problems.map { problem -> MachineThemeNotice.Problem in
            switch problem {
            case .unknown(let name):
                // A broken file explains the missing name. Ghostty only wins if nothing else supplies it.
                if let index = personal.firstIndex(where: { $0.name == name }) {
                    return personal.remove(at: index).problem
                }
                if let failure = ghostty[name] { return failure }
                return .init(sentence: "No theme named “\(name)”. Using Loopflow’s default.", machine: [])
            case .unreadable(let name, let errors):
                return .init(sentence: "“\(name)” fails readability checks. Using Loopflow’s default.", machine: errors)
            }
        }
        // A personal override should have won even if a lower-priority theme drew successfully.
        problems.append(contentsOf: personal.map(\.problem))
        let notice = problems.isEmpty ? nil : MachineThemeNotice(problems: problems, fix:
            "Themes come from your Machine. Fix theme: in \(file.path), or choose a theme in Loopflow Desktop’s Settings → Appearance.")
        return MachineTheme(resolved: resolved, notice: notice)
    }
}

public struct MachineTheme: Equatable, Sendable {
    public let resolved: ThemeChoice.Resolved
    public let notice: MachineThemeNotice?

    public static let defaults = MachineTheme(resolved: ThemeChoice.resolve(nil, in: ThemeLibrary()), notice: nil)
}

public struct MachineThemeNotice: Equatable, Sendable {
    public struct Problem: Equatable, Sendable {
        public let sentence: String
        public let machine: [String]
    }

    public let problems: [Problem]
    public let fix: String
    public var title: String { problems.count == 1 ? "Theme problem" : "\(problems.count) theme problems" }
}
