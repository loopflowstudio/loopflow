import Foundation

public enum TerminalHyperlink: Equatable, Sendable {
    public struct File: Equatable, Sendable {
        public let path: String
        public let host: String?
        public let line: Int?
        public internal(set) var directory: String?
    }

    case defaultApp(URL)
    case work(URL)
    case file(File)
    case externalScheme(URL)
    case refused(String)

    public func printed(in directory: String?) -> Self {
        guard case .file(var file) = self, !file.path.hasPrefix("/") else { return self }
        file.directory = directory.flatMap { Self.hasUnsafeCharacters($0) ? nil : $0 }
        return .file(file)
    }

    /// Only a fragment on the current document stays in WebKit.
    public init?(pageLink url: URL, from path: String, in document: URL) {
        let target = url.absoluteString
        guard let decoded = target.removingPercentEncoding, !Self.hasUnsafeCharacters(decoded) else {
            self = .refused("Invalid link.")
            return
        }
        let blank = document.absoluteString == "about:blank"
        // WebKit can encode the anchor separator itself on about:blank.
        if target.hasPrefix("#") || target.hasPrefix(document.absoluteString + "#")
            || (blank && target.hasPrefix("about:blank%23")) { return nil }

        // WebKit adds about:/ to relative links after a jump on about:blank.
        let aboutPath = blank && target.hasPrefix("about:/") && !target.hasPrefix("about://")
        guard aboutPath || url.scheme == nil || url.isFileURL else {
            self.init(url: url)
            return
        }
        let fileTarget = aboutPath ? String(target.dropFirst("about:/".count)) : target
        guard var parts = URLComponents(string: fileTarget), !parts.path.isEmpty, parts.query == nil,
              !aboutPath || parts.scheme == nil else {
            self = .refused("Invalid file link.")
            return
        }
        // Other pages' view state (e.g. #topic:7) isn't a source line.
        if parts.fragment?.hasPrefix("L") != true { parts.fragment = nil }
        guard let fileURL = parts.url else {
            self = .refused("Invalid link.")
            return
        }
        self.init(url: fileURL)
        guard case .file(let file) = self, file.host == nil else { return }
        var relative = file.path
        if file.path.hasPrefix("/") {
            guard document.isFileURL, url.isFileURL,
                  let local = checkoutRelativePath(file.path, in: document.deletingLastPathComponent().path) else { return }
            relative = local
        }
        let directory = (path as NSString).deletingLastPathComponent
        self = Self(path: directory.isEmpty ? relative : directory + "/" + relative, line: file.line)
    }

    /// Markdown percent-encodes relative paths. Decode once without reinterpreting a path as a URL.
    public init(url: URL) {
        if url.scheme != nil {
            self.init(target: url.absoluteString)
        } else if let path = url.absoluteString.removingPercentEncoding, !path.isEmpty,
                  !Self.hasUnsafeCharacters(path), let link = Self.rawFileLink(path) {
            self = link
        } else {
            self = .refused("Invalid link.")
        }
    }

    /// A printed path or tool reference already separated from its line number.
    public init(path: String, line: Int?) {
        guard !Self.hasUnsafeCharacters(path) else {
            self = .refused("Invalid link.")
            return
        }
        if let line, !(1..<NSNotFound).contains(line) {
            self = .refused("Use a positive line and column in a file link.")
            return
        }
        self = Self.fileLink(path: path, host: nil, line: line)
    }

    public init(target: String?) {
        guard let target, !target.isEmpty, !Self.hasUnsafeCharacters(target) else {
            self = .refused("Invalid link.")
            return
        }
        self = Self.rawFileLink(target) ?? Self.urlLink(target)
    }

    // A slashless name like AGENTS.md:12 would otherwise parse as an app scheme.
    private static func rawFileLink(_ target: String) -> Self? {
        let parts = target.split(separator: "#", maxSplits: 1, omittingEmptySubsequences: false)
        var path = parts[0]
        var position: [Substring] = []
        while position.count < 2, let colon = path.lastIndex(of: ":") {
            let digits = path[path.index(after: colon)...]
            guard !digits.isEmpty, digits.utf8.allSatisfy({ (48...57).contains($0) }) else { break }
            position.insert(digits, at: 0)
            path = path[..<colon]
        }
        let absolute = path.hasPrefix("/") && !path.hasPrefix("//")
        let relative = !path.hasPrefix("/") && !path.hasPrefix("~") && !path.contains(":")
            && (path.contains("/") || path.contains("."))
        guard absolute || relative else { return nil }
        return fileLink(path: String(path), host: nil, fragment: parts.dropFirst().first.map(String.init),
                        position: position)
    }

    private static func urlLink(_ target: String) -> Self {
        guard let decoded = target.removingPercentEncoding, !Self.hasUnsafeCharacters(decoded),
              !target.contains("\\"),
              let url = URL(string: target, encodingInvalidCharacters: false),
              let parts = URLComponents(url: url, resolvingAgainstBaseURL: false),
              let scheme = parts.scheme?.lowercased() else {
            return .refused("Invalid link.")
        }
        switch scheme {
        case "http", "https":
            guard let host = parts.host, !host.isEmpty, parts.user == nil, parts.password == nil else {
                return .refused("Invalid web link.")
            }
            return .defaultApp(url)
        case "mailto":
            return parts.host == nil && !parts.path.isEmpty ? .defaultApp(url) : .refused("Invalid mail link.")
        case "file":
            guard target.dropFirst("file:".count).hasPrefix("//"), parts.user == nil,
                  parts.password == nil, parts.port == nil, parts.query == nil,
                  parts.path.hasPrefix("/"), !parts.path.hasPrefix("//") else {
                return .refused("Invalid file link.")
            }
            return Self.fileLink(path: parts.path, host: parts.host, fragment: parts.fragment)
        case "loopflow":
            return .work(url)
        default:
            return .externalScheme(url)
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
        "App link blocked · \(url.absoluteString)"
    }

    private static func hasUnsafeCharacters(_ text: String) -> Bool {
        text.unicodeScalars.contains {
            CharacterSet.controlCharacters.contains($0)
                || $0.properties.isBidiControl
                || $0.value == 0x2028 || $0.value == 0x2029
        }
    }

    private static func fileLink(path: String, host: String?, fragment: String?, position: [Substring] = []) -> Self {
        let line: Int?
        if let fragment {
            guard position.isEmpty else { return .refused("Use either :line or #L in a file link.") }
            guard let start = parseLineFragment(fragment) else {
                return .refused("Use #L followed by a valid line number in a file link.")
            }
            line = start
        } else {
            let numbers = position.compactMap(parseNumber)
            guard numbers.count == position.count else {
                return .refused("Use a positive line and column in a file link.")
            }
            line = numbers.first
        }
        return fileLink(path: path, host: host, line: line)
    }

    private static func fileLink(path: String, host: String?, line: Int?) -> Self {
        let components = path.split(separator: "/")
        guard path.hasPrefix("/") || components.contains(where: { $0 != "." }) else {
            return .refused("Invalid file link.")
        }
        guard !components.contains("..") else {
            return .refused("File links need a path without parent-directory segments.")
        }
        return .file(File(path: path, host: host?.isEmpty == true ? nil : host, line: line))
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

/// A terminal may print paths relative to its prompt or to the checkout (e.g. git diff).
public func checkoutCandidates(_ file: TerminalHyperlink.File, in checkout: String) -> [String] {
    guard let direct = checkoutRelativePath(file.path, in: checkout) else { return [] }
    guard let directory = file.directory, directory.hasPrefix("/"), !file.path.hasPrefix("/"),
          let subdir = checkoutRelativePath(directory, in: checkout),
          let nested = checkoutRelativePath(subdir + "/" + direct, in: checkout) else { return [direct] }
    return [nested, direct]
}

/// Only a confirmed absence justifies switching to the checkout root.
public nonisolated(nonsending) func presentCandidate(
    _ candidates: [String], state: (String) async throws -> TaskFileState
) async rethrows -> String? {
    guard let first = candidates.first, candidates.count == 2 else { return candidates.first }
    return try await state(first) == .missing ? candidates[1] : first
}

/// Resolve a printed or linked path from the checkout root on its owning Machine.
public func checkoutRelativePath(_ path: String, in checkout: String) -> String? {
    guard !path.contains("\0") else { return nil }
    let relative: Substring
    if path.hasPrefix("/") {
        guard !checkout.isEmpty else { return nil }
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
