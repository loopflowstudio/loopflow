/// Personal files can override built-ins. Ghostty supplies any remaining names.
public struct ThemeLibrary: Sendable {
    public var yours: [String: ThemeDefinition] = [:]
    public var ghostty: [String: ThemeDefinition] = [:]
    public var problems: [String] = []

    public init() {}

    public func resolve(_ name: String) -> ThemeDefinition? {
        yours[name] ?? ThemeDefinition.builtins.first { $0.name == name } ?? ghostty[name]
    }

    public func isBuiltin(_ name: String) -> Bool { ThemeDefinition.builtins.contains { $0.name == name } }
}
