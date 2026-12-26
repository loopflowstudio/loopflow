import Foundation
import Loopflow
import UniformTypeIdentifiers

extension TerminalHyperlink.File {
    func isLocal(hostName: String = ProcessInfo.processInfo.hostName) -> Bool {
        guard let host, !host.isEmpty else { return true }
        return host.caseInsensitiveCompare("localhost") == .orderedSame
            || host.caseInsensitiveCompare(hostName) == .orderedSame
    }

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
        guard path.hasPrefix("/") else { throw OpenError.missing }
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
