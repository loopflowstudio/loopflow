import Foundation

/// A Machine's `theme:` in its `~/.lf/config.yaml`, in Ghostty's value syntax: `light:A,dark:B`
/// or one name. Every surface reads it through that Machine's server.
public enum ThemeChoice: Equatable, Sendable {
    case single(String)
    case pair(light: String?, dark: String?)

    public static func parse(_ text: String) -> Self? {
        let text = text.trimmingCharacters(in: .whitespaces)
        guard !text.isEmpty else { return nil }
        var light: String?, dark: String?
        for part in text.split(separator: ",") {
            let pair = part.split(separator: ":", maxSplits: 1).map { $0.trimmingCharacters(in: .whitespaces) }
            switch (pair.first, pair.count) {
            case ("light", 2): light = pair[1]
            case ("dark", 2): dark = pair[1]
            default: return .single(text)
            }
        }
        return .pair(light: light, dark: dark)
    }
}

public extension ThemeChoice {
    enum Problem: Equatable, Sendable {
        case unknown(String)
        case unreadable(String, [String])
    }

    struct Resolved: Equatable, Sendable {
        public let light: ThemeDefinition
        public let dark: ThemeDefinition
        public let followsSystem: Bool
        /// Keep known names even when their colors fail, so the editor can repair them.
        public let declaredLight: String?
        public let declaredDark: String?
        public let problems: [Problem]

        public func theme(dark: Bool) -> ThemeDefinition { dark ? self.dark : light }
    }

    static func resolve(_ declaration: String?, in library: ThemeLibrary) -> Resolved {
        var problems: [Problem] = []
        func report(_ problem: Problem) {
            if !problems.contains(problem) { problems.append(problem) }
        }

        func lookup(_ name: String?) -> ThemeDefinition? {
            guard let name else { return nil }
            let theme = library.resolve(name)
            if theme == nil { report(.unknown(name)) }
            return theme
        }

        func readable(_ theme: ThemeDefinition) -> ThemeDefinition? {
            let errors = theme.readabilityErrors
            if errors.isEmpty { return theme }
            report(.unreadable(theme.name, errors))
            return nil
        }

        func draw(_ theme: ThemeDefinition?, default preset: ThemeDefinition) -> ThemeDefinition {
            if let valid = theme.flatMap(readable) { return valid }
            // A personal default can itself fail. The bundled preset always reads.
            if theme?.name == preset.name { return preset }
            return library.yours[preset.name].flatMap(readable) ?? preset
        }

        func followingSystem(light lightName: String? = nil, dark darkName: String? = nil) -> Resolved {
            let light = lookup(lightName)
            let drawnLight = draw(light, default: .light)
            let dark = lookup(darkName)
            let drawnDark = draw(dark, default: .dark)
            return Resolved(light: drawnLight, dark: drawnDark, followsSystem: true,
                            declaredLight: light?.name, declaredDark: dark?.name, problems: problems)
        }

        switch declaration.flatMap(parse) {
        case .single(let name):
            guard let theme = lookup(name) else { return followingSystem() }
            let pinned = draw(theme, default: theme.isDark ? .dark : .light)
            return Resolved(light: pinned, dark: pinned, followsSystem: false,
                            declaredLight: theme.isDark ? nil : name, declaredDark: theme.isDark ? name : nil,
                            problems: problems)
        case .pair(let light, let dark):
            return followingSystem(light: light, dark: dark)
        case nil:
            return followingSystem()
        }
    }
}
