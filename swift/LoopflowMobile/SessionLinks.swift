import Foundation
import Loopflow

@MainActor
public struct MobileLinks {
    public enum Files {
        case workspace(checkout: String, open: @MainActor (MobileSheetStack.Page) -> Void)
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

    public func open(_ link: TerminalHyperlink) {
        switch link {
        case .file(let file):
            switch files {
            case .unavailable(let reason):
                notices.post(Notice(reason, key: "link"))
            case .workspace(let checkout, let open):
                guard let page = MobileSheetStack.Page(fileReference: file.path, checkout: checkout, line: file.line) else {
                    notices.post(Notice(Notice.outsideWorkspace, key: "link"))
                    return
                }
                open(page)
            }
        case .work(let url):
            openWork(url)
        case .defaultApp(let url):
            notices.post(Notice(leaving: url, open: leave))
        case .externalScheme(let url):
            notices.post(Notice(TerminalHyperlink.externalSchemeMessage(for: url), key: "link"))
        case .refused(let reason):
            notices.post(Notice(reason, key: "link"))
        }
    }
}

extension MobileSheetStack.Page {
    /// Chat and terminal paths name files on the Task's Machine.
    public init?(fileReference path: String, checkout: String?, line: Int? = nil) {
        guard let file = checkoutRelativePath(path, in: checkout) else { return nil }
        self = .fileReference(path: file, line: line)
    }
}

extension Notice {
    public static let outsideWorkspace = "This file reference is outside the Workspace."

    public init(leaving url: URL, open: @escaping @MainActor (URL) -> Void) {
        self.init(Self.destination(url), key: "link", action: .init("Open link") { open(url) })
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
