import Foundation

/// A reference the host resolves in the Session's checkout and repository.
public enum MarkdownReference: Equatable, Sendable {
    case file(path: String, line: Int?)
    case task(String)
    case pullRequest(UInt64)

    static let scheme = "loopflow-ref"
    private static let trackerPattern = #"\b[A-Z][A-Z0-9]{1,9}-[0-9]+\b"#
    private static let trackerIDs = try! NSRegularExpression(pattern: trackerPattern)
    private static let references = try! NSRegularExpression(pattern: #"""
        (?<![\w+.-])[A-Za-z][A-Za-z0-9+.-]*://[^\s<>()]+
        | (?<![^\s<>()])[^\s<>()]+@[A-Za-z0-9.-]+\.[A-Za-z]+
        | (?<![\w./-])(?<file>
            (?:~?/|\.\.?/)?(?:[\w.+-]+/)+[\w.+-]*[\w+-]
            | (?:~?/|\.\.?/)?[\w.+-]*[\w+-]\.[A-Za-z][\w+-]*
          )(?::(?<line>[0-9]+))?(?![\w/-])
        | (?<task>\#(trackerPattern))
        | (?<![\w\x23])\x23(?<pr>[0-9]+)\b
        """#, options: .allowCommentsAndWhitespace)

    public static func trackerIDs(in text: String) -> [String] {
        trackerIDs.matches(in: text, range: NSRange(text.startIndex..., in: text)).compactMap {
            Range($0.range, in: text).map { String(text[$0]) }
        }
    }

    var url: URL? {
        var components = URLComponents()
        components.scheme = Self.scheme
        switch self {
        case .file(let path, let line):
            components.host = "file"
            components.queryItems = [URLQueryItem(name: "path", value: path)]
                + (line.map { [URLQueryItem(name: "line", value: String($0))] } ?? [])
        case .task(let id):
            components.host = "task"
            components.queryItems = [URLQueryItem(name: "id", value: id)]
        case .pullRequest(let number):
            components.host = "pr"
            components.queryItems = [URLQueryItem(name: "number", value: String(number))]
        }
        return components.url
    }

    public init?(url: URL) {
        guard let parts = URLComponents(url: url, resolvingAgainstBaseURL: false),
              parts.scheme == Self.scheme, parts.path.isEmpty, parts.user == nil, parts.password == nil,
              parts.port == nil, parts.fragment == nil, let query = parts.queryItems else { return nil }
        switch (parts.host, query.map(\.name)) {
        case ("file", ["path"]), ("file", ["path", "line"]):
            guard let path = query[0].value, !path.isEmpty else { return nil }
            if query.count == 2 {
                guard let line = query[1].value.flatMap(Int.init), line > 0 else { return nil }
                self = .file(path: path, line: line)
            } else {
                self = .file(path: path, line: nil)
            }
        case ("task", ["id"]):
            guard let id = query[0].value, Self.trackerIDs(in: id) == [id] else { return nil }
            self = .task(id)
        case ("pr", ["number"]):
            guard let number = query[0].value.flatMap(UInt64.init), number > 0 else { return nil }
            self = .pullRequest(number)
        default:
            return nil
        }
    }

    static func linking(_ text: AttributedString, trackerPrefixes: Set<String>) -> AttributedString {
        // Only links generated from visible references reach the host router.
        var result = text.transformingAttributes(\.link) {
            if $0.value?.scheme?.lowercased() == scheme { $0.value = nil }
        }
        let plain = String(text.characters)
        for match in references.matches(in: plain, range: NSRange(plain.startIndex..., in: plain)) {
            func capture(_ name: String) -> String? {
                Range(match.range(withName: name), in: plain).map { String(plain[$0]) }
            }
            guard let range = Range(match.range, in: result),
                  !result[range].runs.contains(where: { $0.link != nil }) else { continue }
            let candidate = String(result[range].characters).trimmingCharacters(in: CharacterSet(charactersIn: ".,;!?"))
            if candidate.lowercased().hasPrefix("loopflow://"), let url = URL(string: candidate),
               let urlRange = result[range].range(of: candidate) {
                result[urlRange].link = url
                continue
            }
            let reference: MarkdownReference
            if let path = capture("file") {
                let line = capture("line")
                let number = line.flatMap(Int.init)
                guard line == nil || (number ?? 0) > 0 else { continue }
                reference = .file(path: path, line: number)
            } else if let id = capture("task"), let dash = id.firstIndex(of: "-"), trackerPrefixes.contains(String(id[..<dash])) {
                reference = .task(id)
            } else if let number = capture("pr").flatMap(UInt64.init), number > 0 {
                reference = .pullRequest(number)
            } else {
                continue
            }
            result[range].link = reference.url
        }
        return result
    }
}
