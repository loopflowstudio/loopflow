import Foundation

public enum TerminalHyperlink: Equatable, Sendable {
    public struct File: Equatable, Sendable {
        public let path: String
        public let host: String?
        public let lines: ClosedRange<Int>?

        public init(path: String, host: String?, lines: ClosedRange<Int>?) {
            self.path = path
            self.host = host
            self.lines = lines
        }
    }

    case defaultApp(URL)
    case work(URL)
    case file(File)
    case externalScheme(URL)
    case refused(String)

    public init(target: String?) {
        guard let target, !target.isEmpty, !Self.hasUnsafeCharacters(target) else {
            self = .refused("Invalid terminal link.")
            return
        }
        if target.hasPrefix("/"), !target.hasPrefix("//") {
            let parts = target.split(separator: "#", maxSplits: 1, omittingEmptySubsequences: false)
            self = Self.fileLink(path: String(parts[0]), host: nil, fragment: parts.dropFirst().first.map(String.init))
            return
        }
        guard let decoded = target.removingPercentEncoding, !Self.hasUnsafeCharacters(decoded),
              !target.contains("\\"),
              let url = URL(string: target, encodingInvalidCharacters: false),
              let parts = URLComponents(url: url, resolvingAgainstBaseURL: false),
              let scheme = parts.scheme?.lowercased() else {
            self = .refused("Invalid terminal link.")
            return
        }
        switch scheme {
        case "http", "https":
            guard let host = parts.host, !host.isEmpty, parts.user == nil, parts.password == nil else {
                self = .refused("Invalid web link.")
                return
            }
            self = .defaultApp(url)
        case "mailto":
            self = parts.host == nil && !parts.path.isEmpty ? .defaultApp(url) : .refused("Invalid mail link.")
        case "file":
            guard target.dropFirst("file:".count).hasPrefix("//"), parts.user == nil,
                  parts.password == nil, parts.port == nil, parts.query == nil else {
                self = .refused("Invalid file link.")
                return
            }
            self = Self.fileLink(path: parts.path, host: parts.host, fragment: parts.fragment)
        case "loopflow":
            self = .work(url)
        default:
            self = .externalScheme(url)
        }
    }

    public var refusal: String? {
        if case .refused(let reason) = self { return reason }
        return nil
    }

    public static func copyTarget(_ bytes: UnsafePointer<CChar>?, count: Int) -> String? {
        guard let bytes, count > 0 else { return nil }
        // Keep an invalid target distinct from Ghostty clearing the hover.
        return String(validating: UnsafeRawBufferPointer(start: bytes, count: count), as: UTF8.self) ?? ""
    }

    public static func externalSchemeMessage(for url: URL) -> String {
        "Terminal links cannot start apps. Open it yourself: \(url.absoluteString)"
    }

    private static func hasUnsafeCharacters(_ text: String) -> Bool {
        text.unicodeScalars.contains {
            CharacterSet.controlCharacters.contains($0)
                || $0.properties.isBidiControl
                || $0.value == 0x2028 || $0.value == 0x2029
        }
    }

    private static func fileLink(path: String, host: String?, fragment: String?) -> Self {
        guard path.hasPrefix("/"), !path.hasPrefix("//") else {
            return .refused("File links need an absolute path.")
        }
        guard !path.split(separator: "/").contains("..") else {
            return .refused("File links need a path without parent-directory segments.")
        }
        var lines: ClosedRange<Int>?
        if let fragment {
            guard let parsed = Self.parseLineRange(fragment) else {
                return .refused("Use #L followed by a valid line number in a file link.")
            }
            lines = parsed
        }
        return .file(File(path: path, host: host?.isEmpty == true ? nil : host, lines: lines))
    }

    private static func parseLineRange(_ fragment: String) -> ClosedRange<Int>? {
        func parseNumber(_ text: Substring) -> Int? {
            guard !text.isEmpty, text.utf8.allSatisfy({ (48...57).contains($0) }),
                  let number = Int(text), (1..<NSNotFound).contains(number) else { return nil }
            return number
        }
        guard fragment.hasPrefix("L") else { return nil }
        let body = fragment.dropFirst()
        let parts = body.split(separator: "-", maxSplits: 1, omittingEmptySubsequences: false)
        guard let start = parseNumber(parts[0]) else { return nil }
        guard parts.count == 2 else { return start...start }
        let endText = parts[1].hasPrefix("L") ? parts[1].dropFirst() : parts[1]
        guard let end = parseNumber(endText), end >= start else { return nil }
        return start...end
    }
}
