import Foundation
import Loopflow

/// Files belong to the Task's checkout on its Machine, regardless of the link's host.
public enum HyperlinkDestination: Equatable, Sendable {
    case file(path: String, line: Int?)
    case work(URL)
    case leave(URL)
    case refuse(String)

    public static let outsideWorkspace = "This file reference is outside the Workspace."

    public init(_ link: TerminalHyperlink, checkout: String?) {
        switch link {
        case .file(let file):
            guard let path = Self.relativePath(file.path, checkout: checkout) else {
                self = .refuse(Self.outsideWorkspace)
                return
            }
            self = .file(path: path, line: file.lines?.lowerBound)
        case .work(let url): self = .work(url)
        case .defaultApp(let url): self = .leave(url)
        case .externalScheme(let url): self = .refuse(TerminalHyperlink.externalSchemeMessage(for: url))
        case .refused(let reason): self = .refuse(reason)
        }
    }

    public static func relativePath(_ path: String, checkout: String?) -> String? {
        let relative: Substring
        if path.hasPrefix("/") {
            guard let checkout, !checkout.isEmpty else { return nil }
            let prefix = checkout.hasSuffix("/") ? checkout : checkout + "/"
            guard path.hasPrefix(prefix) else { return nil }
            relative = path.dropFirst(prefix.count)
        } else {
            guard !path.hasPrefix("~/") else { return nil }
            relative = path[...]
        }
        let components = relative.split(separator: "/").filter { $0 != "." }
        guard !components.isEmpty, !components.contains("..") else { return nil }
        return components.joined(separator: "/")
    }

    /// Name the destination before leaving the app. Keep international hosts in ASCII.
    public static func shown(_ url: URL) -> String {
        guard let parts = URLComponents(url: url, resolvingAgainstBaseURL: false) else { return url.absoluteString }
        if parts.scheme?.lowercased() == "mailto" { return parts.path }
        guard let host = parts.encodedHost, !host.isEmpty else { return url.absoluteString }
        let port = parts.port.map { ":\($0)" } ?? ""
        return host + port + (parts.path == "/" ? "" : parts.path)
    }
}
