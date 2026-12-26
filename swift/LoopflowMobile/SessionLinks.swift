import Foundation
import Loopflow

extension MobileSheetStack.Page {
    /// Chat and terminal paths name files on the Task's Machine.
    public init?(fileReference path: String, checkout: String?, line: Int? = nil) {
        guard let file = checkoutRelativePath(path, in: checkout) else { return nil }
        self = line == nil ? .fileReference(path: file) : .file(path: file, line: line)
    }
}

extension Notice {
    public static let outsideWorkspace = "This file reference is outside the Workspace."

    public init(terminalLink url: URL, open: @escaping @MainActor (URL) -> Void) {
        self.init(Self.destination(url), key: "terminal-link", action: .init("Open link") { open(url) })
    }

    /// Name the destination before leaving the app. Keep international hosts in ASCII.
    private static func destination(_ url: URL) -> String {
        guard let parts = URLComponents(url: url, resolvingAgainstBaseURL: false) else { return url.absoluteString }
        if parts.scheme?.lowercased() == "mailto" { return parts.path }
        guard let host = parts.encodedHost, !host.isEmpty else { return url.absoluteString }
        let port = parts.port.map { ":\($0)" } ?? ""
        return host + port + (parts.path == "/" ? "" : parts.path)
    }
}
