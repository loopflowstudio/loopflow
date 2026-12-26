import Foundation

public enum TerminalHyperlink: Equatable, Sendable {
    public struct File: Equatable, Sendable {
        public let path: String
        public let host: String?
        public let line: Int?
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
        // A slashless name like AGENTS.md:12 would otherwise parse as an app scheme.
        let raw = target.split(separator: "#", maxSplits: 1, omittingEmptySubsequences: false)
        var path = raw[0]
        let last = Self.takeNumberSuffix(from: &path)
        let first = Self.takeNumberSuffix(from: &path)
        let absolute = path.hasPrefix("/") && !path.hasPrefix("//")
        let relative = !path.hasPrefix("/") && !path.hasPrefix("~") && !path.contains(":")
            && (path.contains("/") || path.contains("."))
        if absolute || relative {
            self = Self.fileLink(path: String(path), host: nil, fragment: raw.dropFirst().first.map(String.init),
                                 line: first ?? last, column: first == nil ? nil : last)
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
                  parts.password == nil, parts.port == nil, parts.query == nil,
                  parts.path.hasPrefix("/"), !parts.path.hasPrefix("//") else {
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

    private static func takeNumberSuffix(from path: inout Substring) -> Substring? {
        guard let colon = path.lastIndex(of: ":") else { return nil }
        let digits = path[path.index(after: colon)...]
        guard !digits.isEmpty, digits.utf8.allSatisfy({ (48...57).contains($0) }) else { return nil }
        path = path[..<colon]
        return digits
    }

    private static func fileLink(path: String, host: String?, fragment: String?,
                                 line: Substring? = nil, column: Substring? = nil) -> Self {
        let components = path.split(separator: "/")
        guard path.hasPrefix("/") || components.contains(where: { $0 != "." }) else {
            return .refused("Invalid file link.")
        }
        guard !components.contains("..") else {
            return .refused("File links need a path without parent-directory segments.")
        }
        let start: Int?
        if let line {
            guard fragment == nil else { return .refused("Use either :line or #L in a file link.") }
            guard let number = parseNumber(line), column.map({ parseNumber($0) != nil }) ?? true else {
                return .refused("Use a positive line and column in a file link.")
            }
            start = number
        } else if let fragment {
            guard let number = parseLineFragment(fragment) else {
                return .refused("Use #L followed by a valid line number in a file link.")
            }
            start = number
        } else {
            start = nil
        }
        return .file(File(path: path, host: host?.isEmpty == true ? nil : host, line: start))
    }

    private static func parseNumber(_ text: Substring) -> Int? {
        guard text.utf8.allSatisfy({ (48...57).contains($0) }),
              let number = Int(text), (1..<NSNotFound).contains(number) else { return nil }
        return number
    }

    private static func parseLineFragment(_ fragment: String) -> Int? {
        guard fragment.hasPrefix("L") else { return nil }
        let body = fragment.dropFirst()
        let parts = body.split(separator: "-", maxSplits: 1, omittingEmptySubsequences: false)
        guard let start = parseNumber(parts[0]) else { return nil }
        guard parts.count == 2 else { return start }
        let endText = parts[1].hasPrefix("L") ? parts[1].dropFirst() : parts[1]
        guard let end = parseNumber(endText), end >= start else { return nil }
        return start
    }
}

/// Resolve a printed or linked path from the checkout root on its owning Machine.
public func checkoutRelativePath(_ path: String, in checkout: String?) -> String? {
    guard !path.contains("\0") else { return nil }
    let relative: Substring
    if path.hasPrefix("/") {
        guard let checkout, !checkout.isEmpty else { return nil }
        let prefix = checkout.hasSuffix("/") ? checkout : checkout + "/"
        guard path.hasPrefix(prefix) else { return nil }
        relative = path.dropFirst(prefix.count)
    } else {
        guard path != "~", !path.hasPrefix("~/") else { return nil }
        relative = path[...]
    }
    let components = relative.split(separator: "/").filter { $0 != "." }
    guard !components.isEmpty, !components.contains("..") else { return nil }
    return components.joined(separator: "/")
}
