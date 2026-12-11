import Foundation
import Loopflow
import UniformTypeIdentifiers

enum TerminalHyperlink: Equatable {
    struct File: Equatable {
        let path: String
        let host: String?
        let lines: ClosedRange<Int>?

        func isLocal(hostName: String = ProcessInfo.processInfo.hostName) -> Bool {
            guard let host, !host.isEmpty else { return true }
            return host.caseInsensitiveCompare("localhost") == .orderedSame
                || host.caseInsensitiveCompare(hostName) == .orderedSame
        }
    }

    case defaultApp(URL)
    case work(URL)
    case file(File)
    case externalScheme(URL)
    case refused(String)

    init(target: String?) {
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

    var refusal: String? {
        if case .refused(let reason) = self { return reason }
        return nil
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

extension TerminalHyperlink.File {
    enum OpenError: LocalizedError {
        case anotherMachine
        case missing
        case unsafe

        var errorDescription: String? {
            switch self {
            case .anotherMachine: "File is on another Machine."
            case .missing: "File is missing or unreadable."
            case .unsafe: "Terminal links cannot open apps, scripts, or executable files."
            }
        }
    }

    /// The inspected file or folder on this Mac that is safe to hand to Finder or its app.
    func openableURL() throws -> URL {
        guard isLocal() else { throw OpenError.anotherMachine }
        func resolved(_ path: String) -> URL { URL(fileURLWithPath: path).resolvingSymlinksInPath() }
        let url = resolved(path)
        guard let info = try? url.resourceValues(forKeys: [.isRegularFileKey, .isDirectoryKey,
                                                          .isPackageKey, .isAliasFileKey, .contentTypeKey]) else {
            throw OpenError.missing
        }
        // Launch Services / Finder only receives a resolved, inspected non-executable path.
        guard info.isPackage != true, info.isAliasFile != true,
              !Self.launcherExtensions.contains(url.pathExtension.lowercased()),
              info.contentType.map({ !Self.unsafeContentTypes.contains($0.identifier) }) ?? true else { throw OpenError.unsafe }
        if info.isDirectory == true { return url }
        guard info.isRegularFile == true,
              !FileManager.default.isExecutableFile(atPath: url.path),
              info.contentType?.conforms(to: .executable) != true,
              info.contentType?.conforms(to: .script) != true else {
            throw OpenError.unsafe
        }
        guard let handle = try? FileHandle(forReadingFrom: url) else { throw OpenError.missing }
        defer { try? handle.close() }
        guard try handle.read(upToCount: 2) != Data("#!".utf8) else { throw OpenError.unsafe }
        return url
    }

    private static let unsafeContentTypes: Set<String> = [
        "com.apple.terminal.settings", "com.apple.terminal.session",
    ]

    private static let launcherExtensions: Set<String> = [
        "app", "scpt", "scptd", "applescript", "osa", "action", "command", "sh", "bash", "fish", "zsh", "csh", "ksh", "tcsh",
        "py", "pyw", "rb", "pl", "jar", "tool", "workflow", "terminal", "term", "mobileconfig",
        "dmg", "pkg", "mpkg", "iso", "prefpane", "saver", "webloc", "inetloc", "url", "lnk", "desktop",
    ]
}
