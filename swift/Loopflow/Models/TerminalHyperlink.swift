import Foundation

extension URL {
    /// WebKit can encode the anchor separator itself on about:blank.
    func reviewAnchor(in document: URL) -> String? {
        let base = document.absoluteString
        guard absoluteString.hasPrefix(base) else { return nil }
        let suffix = absoluteString.dropFirst(base.count)
        if suffix.hasPrefix("#") { return String(suffix.dropFirst()) }
        if base == "about:blank", suffix.hasPrefix("%23") { return String(suffix.dropFirst(3)) }
        return nil
    }
}

public enum TerminalHyperlink: Equatable, Sendable {
    public struct File: Equatable, Sendable {
        public let path: String
        public let host: String?
        public let line: Int?
        var directories: [String] = []

        public func reference(in checkout: String) -> CheckoutFileReference? {
            var candidates: [String] = []
            func append(_ target: String) {
                if let relative = checkoutRelativePath(target, in: checkout), !candidates.contains(relative) {
                    candidates.append(relative)
                }
            }
            for directory in directories { append(directory + "/" + path) }
            append(path)
            guard let first = candidates.first else { return nil }
            return CheckoutFileReference(path: first, fallbacks: Array(candidates.dropFirst()), line: line)
        }
    }

    case web(URL)
    case mail(URL)
    case work(URL)
    case file(File)
    case page(path: String, fragment: String?)
    case externalScheme(URL)
    case refused(String)

    /// Only a fragment on the current document stays in WebKit.
    public init?(pageLink url: URL, from path: String, in document: URL) {
        let target = url.absoluteString
        guard let decoded = target.removingPercentEncoding, !Self.hasUnsafeCharacters(decoded) else {
            self = .refused("Invalid link.")
            return
        }
        let blank = document.absoluteString == "about:blank"
        if target.hasPrefix("#") || url.reviewAnchor(in: document) != nil { return nil }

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
        let directory = (path as NSString).deletingLastPathComponent
        let base = document.isFileURL && url.isFileURL ? document.deletingLastPathComponent().path : ""
        func resolve(_ linkedPath: String) -> String? {
            guard let relative = checkoutRelativePath(linkedPath, in: base) else { return nil }
            return directory.isEmpty ? relative : directory + "/" + relative
        }

        // Even #L12 names a view on a compiled page. Validate the file URL
        // without asking the source-line parser to interpret that fragment.
        let fragment = parts.fragment
        let sibling = resolve(parts.path)
        let compiled = parts.host?.isEmpty != false && sibling.map(ReviewPageItem.isCompiledPath) == true
        if compiled || fragment?.hasPrefix("L") != true { parts.fragment = nil }
        guard let fileURL = parts.url else {
            self = .refused("Invalid link.")
            return
        }
        self.init(url: fileURL)
        guard case .file(let file) = self, file.host == nil else { return }
        if compiled, let sibling {
            self = .page(path: sibling, fragment: fragment == "" ? nil : fragment)
        } else if let resolved = resolve(file.path) {
            self = Self(path: resolved, line: file.line)
        }
    }

    /// Markdown percent-encodes relative paths. Decode once without reinterpreting a path as a URL.
    public init(url: URL, directories: [String] = []) {
        if url.scheme != nil {
            self.init(target: url.absoluteString, directories: directories)
        } else if let path = url.absoluteString.removingPercentEncoding, !path.isEmpty,
                  !Self.hasUnsafeCharacters(path), let link = Self.rawFileLink(path, directories: directories) {
            self = link
        } else {
            self = .refused("Invalid link.")
        }
    }

    /// A printed path or tool reference already separated from its line number.
    public init(path: String, line: Int?, directories: [String] = []) {
        guard !Self.hasUnsafeCharacters(path) else {
            self = .refused("Invalid link.")
            return
        }
        if let line, !(1..<NSNotFound).contains(line) {
            self = .refused("Use a positive line and column in a file link.")
            return
        }
        self = Self.fileLink(path: path, host: nil, line: line, directories: directories)
    }

    /// Resolve a Chat #number in the repository of the Workspace’s GitHub PR.
    public init(pullRequest number: UInt64, beside known: String?) {
        let url = Self(target: known).webURL
        guard url?.host?.lowercased() == "github.com", let parts = url?.pathComponents,
              parts.count == 5, parts[3] == "pull", UInt64(parts[4]) != nil,
              let github = URL(string: "https://github.com") else {
            self = .refused("No pull request link is available for #\(number).")
            return
        }
        self.init(url: github.appending(component: parts[1]).appending(component: parts[2])
            .appending(path: "pull/\(number)"))
    }

    /// Capture the loaded Session and OSC 7 at activation, before dispatching the link.
    public init(target: String?, transcript: ChatTranscript?, reportedDirectory: String?) {
        var directories = transcript?.toolWorkingDirectories() ?? []
        if let reportedDirectory { directories.append(reportedDirectory) }
        self.init(target: target, directories: directories)
    }

    public init(target: String?, directories: [String] = []) {
        guard let target, !target.isEmpty, !Self.hasUnsafeCharacters(target) else {
            self = .refused("Invalid link.")
            return
        }
        self = Self.rawFileLink(target, directories: directories) ?? Self.urlLink(target)
    }

    // A slashless name like AGENTS.md:12 would otherwise parse as an app scheme.
    private static func rawFileLink(_ target: String, directories: [String] = []) -> Self? {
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
                        position: position, directories: directories)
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
            return .web(url)
        case "mailto":
            return parts.host == nil && !parts.path.isEmpty ? .mail(url) : .refused("Invalid mail link.")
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

    public var webURL: URL? {
        if case .web(let url) = self { return url }
        return nil
    }

    public var refusal: String? {
        if case .refused(let reason) = self { return reason }
        return nil
    }

    public static func copyDirectory(_ bytes: UnsafePointer<CChar>?) -> String? {
        guard let bytes, let path = String(validatingCString: bytes), path.hasPrefix("/") else { return nil }
        return path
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

    private static func fileLink(path: String, host: String?, fragment: String?,
                                 position: [Substring] = [], directories: [String] = []) -> Self {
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
        return fileLink(path: path, host: host, line: line, directories: directories)
    }

    private static func fileLink(path: String, host: String?, line: Int?, directories: [String] = []) -> Self {
        let components = path.split(separator: "/")
        guard path.hasPrefix("/") || components.contains(where: { $0 != "." }) else {
            return .refused("Invalid file link.")
        }
        let directories = path.hasPrefix("/") ? [] : directories.filter {
            !$0.isEmpty && !$0.hasPrefix("~") && !hasUnsafeCharacters($0)
        }
        guard !directories.isEmpty || !components.contains("..") else {
            return .refused("File links need a path without parent-directory segments.")
        }
        return .file(File(path: path, host: host?.isEmpty == true ? nil : host, line: line, directories: directories))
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

/// Ordered checkout paths for a single file link.
public struct CheckoutFileReference: Hashable, Sendable {
    public let path: String
    public let fallbacks: [String]
    public let line: Int?

    public init(path: String, fallbacks: [String] = [], line: Int? = nil) {
        self.path = path
        self.fallbacks = fallbacks
        self.line = line
    }

    public nonisolated(nonsending) func resolvedPath(
        isMissing: (String) async throws -> Bool
    ) async rethrows -> String {
        var candidate = path
        for next in fallbacks {
            guard try await isMissing(candidate) else { break }
            candidate = next
        }
        return candidate
    }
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
    var components: [Substring] = []
    for component in relative.split(separator: "/") where component != "." {
        if component == ".." {
            guard components.popLast() != nil else { return nil }
        } else {
            components.append(component)
        }
    }
    return components.isEmpty ? nil : components.joined(separator: "/")
}
