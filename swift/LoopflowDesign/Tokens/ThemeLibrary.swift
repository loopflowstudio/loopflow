import Foundation

/// Personal files can override built-ins. Ghostty supplies any remaining names.
public struct ThemeLibrary: Sendable {
    public enum Source: String, Codable, Sendable { case personal, ghostty }

    public struct Unparsed: Hashable, Sendable {
        public let name: String
        public let source: Source
        public let detail: String

        public init(name: String, source: Source, detail: String) {
            self.name = name
            self.source = source
            self.detail = detail
        }
    }

    public var yours: [String: ThemeDefinition] = [:]
    public var ghostty: [String: ThemeDefinition] = [:]
    public private(set) var unparsed: [Unparsed] = []

    public init() {}

    public mutating func add(_ name: String, from source: Source, _ parse: () throws -> ThemeFile) {
        do {
            let theme = try parse().theme
            switch source {
            case .personal: yours[name] = theme
            case .ghostty: ghostty[name] = theme
            }
        } catch {
            unparsed.append(Unparsed(name: name, source: source, detail: error.localizedDescription))
        }
    }

    public func unparsed(_ name: String, from source: Source) -> Unparsed? {
        unparsed.first { $0.name == name && $0.source == source }
    }

    public func resolve(_ name: String) -> ThemeDefinition? {
        yours[name] ?? ThemeDefinition.builtins.first { $0.name == name } ?? ghostty[name]
    }

    public func isBuiltin(_ name: String) -> Bool { ThemeDefinition.builtins.contains { $0.name == name } }
}
