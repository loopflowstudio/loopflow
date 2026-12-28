import Foundation
import Loopflow

@MainActor
public struct MobileLinks {
    public enum Files {
        case workspace(checkout: String, sheet: MobileSheetStack)
        case unavailable(String)
    }

    private let notices: NoticeCenter
    private let files: Files
    private let openWork: (URL) -> Void
    private let leave: @MainActor (URL) -> Void

    public init(notices: NoticeCenter, files: Files, openWork: @escaping (URL) -> Void,
                leave: @escaping @MainActor (URL) -> Void) {
        self.notices = notices
        self.files = files
        self.openWork = openWork
        self.leave = leave
    }

    public func withFiles(_ files: Files) -> Self {
        Self(notices: notices, files: files, openWork: openWork, leave: leave)
    }

    public func reviewHandler(openPage: @escaping (String, String?) -> Void) -> @MainActor (TerminalHyperlink) -> Void {
        { link in
            if case .page(let path, let fragment) = link { openPage(path, fragment) }
            else { open(link) }
        }
    }

    public func openPullRequest(_ number: UInt64, beside known: String?) {
        let link = TerminalHyperlink(pullRequest: number, beside: known)
        if let url = link.webURL { leave(url) }
        else { open(link) }
    }

    public func open(_ link: TerminalHyperlink) {
        switch link {
        case .page(let path, _):
            open(TerminalHyperlink(path: path, line: nil))
        case .file(let file):
            switch files {
            case .unavailable(let reason):
                notices.post(Notice(reason, key: "link"))
            case .workspace(let checkout, let sheet):
                guard let reference = file.reference(in: checkout) else {
                    notices.post(Notice("This file reference is outside the Workspace.", key: "link"))
                    return
                }
                sheet.push(.fileReference(reference))
            }
        case .work(let url):
            openWork(url)
        case .defaultApp(let url):
            let action = Notice.Action("Open link") { [leave] in leave(url) }
            notices.post(Notice(Self.destination(url), key: "link", action: action))
        case .externalScheme(let url):
            notices.post(Notice(TerminalHyperlink.externalSchemeMessage(for: url), key: "link"))
        case .refused(let reason):
            notices.post(Notice(reason, key: "link"))
        }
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
