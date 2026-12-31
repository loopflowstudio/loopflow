import Foundation
import Loopflow
import UniformTypeIdentifiers

extension TerminalHyperlink.File {
    func isLocal(hostName: String = ProcessInfo.processInfo.hostName) -> Bool {
        guard let host, !host.isEmpty else { return true }
        return host.caseInsensitiveCompare("localhost") == .orderedSame
            || host.caseInsensitiveCompare(hostName) == .orderedSame
    }

    enum OpenError: StructuredError {
        case anotherMachine
        case missing
        case unsafe

        var failure: FailureText {
            switch self {
            case .anotherMachine: .sentence("File is on another Machine.")
            case .missing: .sentence("File is missing or unreadable.")
            case .unsafe: .sentence("Links cannot open apps, scripts, or executable files.")
            }
        }
    }

    static func localDirectory(_ relative: String, in checkout: String) throws -> URL? {
        guard checkout.hasPrefix("/") else { return nil }
        let root = URL(filePath: checkout, directoryHint: .isDirectory)
        let path = root.appending(path: relative).path
        var directory: ObjCBool = false
        guard FileManager.default.fileExists(atPath: path, isDirectory: &directory), directory.boolValue else { return nil }
        let folder = try inspectedURL(at: path)
        // Finder bypasses the Machine's workspace file reader, which normally confines symlinks.
        guard checkoutRelativePath(folder.path, in: root.resolvingSymlinksInPath().path) != nil else {
            throw RegistryQueryError("This link does not name a folder inside the Workspace.")
        }
        return folder
    }

    /// The inspected file or folder on this Mac that is safe to reveal in Finder.
    func openableURL() throws -> URL {
        guard isLocal() else { throw OpenError.anotherMachine }
        guard path.hasPrefix("/") else { throw OpenError.missing }
        return try Self.inspectedURL(at: path)
    }

    private static func inspectedURL(at path: String) throws -> URL {
        let url = URL(fileURLWithPath: path).resolvingSymlinksInPath()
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
