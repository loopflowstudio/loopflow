public struct ThemeNotice: Equatable, Sendable {
    /// Desktop knows both folders. Mobile receives only the Machine's config path.
    public enum Places: Equatable, Sendable {
        case onMachine(config: String, themes: String, ghostty: String?)
        case away(config: String)

        public var config: String {
            switch self {
            case .onMachine(let path, _, _), .away(let path): path
            }
        }

        public func filePath(for file: ThemeLibrary.Unparsed) -> String? {
            guard case .onMachine(_, let themes, let ghostty) = self,
                  var folder = file.source == .personal ? themes : ghostty else { return nil }
            while folder.last == "/" { folder.removeLast() }
            return "\(folder)/\(file.name)"
        }
    }

    public let problems: [ThemeChoice.Problem]
    public let places: Places

    public init?(_ problems: [ThemeChoice.Problem], places: Places) {
        guard !problems.isEmpty else { return nil }
        self.problems = problems
        self.places = places
    }

    public var title: String { problems.count == 1 ? "Theme problem" : "\(problems.count) theme problems" }
    public var summary: String { problems.count == 1 ? problems[0].sentence : title }
}

public extension ThemeChoice.Problem {
    var sentence: String {
        switch self {
        case .unknown(let name): "No theme named “\(name)”. Using Loopflow’s default."
        case .unreadable(let name, _): "“\(name)” fails readability checks. Using Loopflow’s default."
        case .unparsed(let file):
            switch file.source {
            case .personal: "Couldn’t read your theme file “\(file.name)”."
            case .ghostty: "Couldn’t read Ghostty theme file “\(file.name)”."
            }
        }
    }

    var detail: String? {
        switch self {
        case .unknown: nil
        case .unreadable(_, let errors): errors.joined(separator: "\n")
        case .unparsed(let file): file.detail
        }
    }

    func fix(in places: ThemeNotice.Places) -> String {
        switch self {
        case .unknown:
            switch places {
            case .onMachine(let config, let themes, _):
                return "Fix theme: in \(config) with a built-in name or a file in \(themes)."
            case .away(let config):
                return "Fix theme: in \(config) on your Machine, or choose a theme in Loopflow Desktop’s Settings → Appearance."
            }
        case .unreadable(let name, _):
            switch places {
            case .onMachine: return "Customize “\(name)” to repair its colors, or pick another theme."
            case .away: return "Repair its colors in Loopflow Desktop’s Settings → Appearance."
            }
        case .unparsed(let file):
            let path = places.filePath(for: file)
            switch file.source {
            case .personal:
                if let path { return "Repair or remove \(path)." }
                return "Repair or remove “\(file.name)” in your Machine’s themes folder."
            case .ghostty:
                let location = path ?? "“\(file.name)” in Ghostty’s themes folder on your Machine"
                return "Repair \(location), or fix theme: in \(places.config)."
            }
        }
    }
}
