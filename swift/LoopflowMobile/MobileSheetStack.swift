import Loopflow
import Observation

/// In-place drill-down over the deck. Only the top page can display a child Chat.
@MainActor
@Observable
public final class MobileSheetStack {
    public enum Page: Hashable {
        case fileReference(path: String)
        case file(path: String, line: Int? = nil)
        case reviewPage(path: String)
        case diff(path: String)
        case directory(path: String)
        case headlessSessions
        case headlessSession(TaskSession)
    }

    public private(set) var pages: [Page] = []
    public var top: Page? { pages.last }
    public var canGoBack: Bool { pages.count > 1 }
    public var shownSession: TaskSession? {
        if case .headlessSession(let session) = top { return session }
        return nil
    }

    public init() {}

    public func present(_ page: Page) { pages = [page] }
    public func push(_ page: Page) { pages.append(page) }
    public func resolveFileReference(_ path: String, changed: Bool) {
        guard top == .fileReference(path: path) else { return }
        pages[pages.count - 1] = changed ? .diff(path: path) : .file(path: path)
    }
    public func pop() { if canGoBack { pages.removeLast() } }
    public func dismissAll() { pages = [] }
}
