import Foundation

/// Personal files can override built-ins. Ghostty supplies any remaining names.
public struct ThemeLibrary: Sendable {
    public enum Source: String, CaseIterable, Codable, Sendable { case personal, ghostty }

    public struct Unparsed: Error, Hashable {
        public let name: String
        public let source: Source
        public let detail: String

        public init(name: String, source: Source, detail: String) {
            self.name = name
            self.source = source
            self.detail = detail
        }
    }

    private var files: [Source: [String: Result<ThemeDefinition, Unparsed>]] = [:]

    public init() {}

    public mutating func add(_ name: String, from source: Source, _ parse: () throws -> ThemeFile) {
        files[source, default: [:]][name] = Result { try parse().theme }.mapError {
            Unparsed(name: name, source: source, detail: $0.localizedDescription)
        }
    }

    public subscript(_ name: String, from source: Source) -> ThemeDefinition? {
        get { try? files[source]?[name]?.get() }
        set { files[source, default: [:]][name] = newValue.map(Result.success) }
    }

    public var fileNames: Set<String> { Set(files.values.flatMap(\.keys)) }

    public var unparsed: [Unparsed] {
        Source.allCases.flatMap { source in
            files[source, default: [:]].keys.compactMap { unparsed($0, from: source) }
                .sorted { $0.name < $1.name }
        }
    }

    func unparsed(_ name: String, from source: Source) -> Unparsed? {
        guard case .failure(let file) = files[source]?[name] else { return nil }
        return file
    }

    public func resolve(_ name: String) -> ThemeDefinition? {
        self[name, from: .personal] ?? ThemeDefinition.builtins.first { $0.name == name } ?? self[name, from: .ghostty]
    }

    public func isBuiltin(_ name: String) -> Bool { ThemeDefinition.builtins.contains { $0.name == name } }
}
