import Loopflow
import Observation

/// In-place drill-down over the deck. Only the top page can display a child Chat.
@MainActor
@Observable
public final class MobileSheetStack {
    public enum Page: Hashable {
        case fileReference(CheckoutFileReference)
        case file(path: String, line: Int? = nil)
        case reviewPage(path: String, fragment: String? = nil)
        case diff(path: String, line: Int? = nil)
        case directory(path: String)
        case headlessSessions
        case headlessSession(TaskSession)

        public var withoutFragment: Page {
            guard case .reviewPage(let path, _) = self else { return self }
            return .reviewPage(path: path)
        }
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

    public func showReviewPage(path: String, fragment: String? = nil) {
        let page = Page.reviewPage(path: path, fragment: fragment)
        if let top, top.withoutFragment == page.withoutFragment {
            replace(top, with: page)
        } else {
            push(page)
        }
    }

    public func noteReviewFragment(_ fragment: String?, path: String) {
        guard let top, top.withoutFragment == .reviewPage(path: path) else { return }
        replace(top, with: .reviewPage(path: path, fragment: fragment))
    }

    public func replace(_ page: Page, with replacement: Page) {
        guard top == page else { return }
        pages[pages.count - 1] = replacement
    }
    public func pop() { if canGoBack { pages.removeLast() } }
    public func dismissAll() { pages = [] }
}
