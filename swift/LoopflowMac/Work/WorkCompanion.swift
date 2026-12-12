import Loopflow
import Observation

enum WorkCompanionView: Hashable {
    case page
    case changes(WorkChangeRange)
    case files
    case reviewPage(path: String)
}

@MainActor @Observable
final class WorkCompanion {
    let files: WorkCheckoutBrowser
    let changes: WorkChangesReading
    private(set) var checkout: WorkCheckout?
    private(set) var view: WorkCompanionView = .page
    private var previous: WorkCompanionView = .page

    init(query: RegistryQuery) {
        files = WorkCheckoutBrowser(query: query)
        changes = WorkChangesReading(query: query)
    }

    func follow(_ checkout: WorkCheckout?) {
        guard self.checkout != checkout else { return }
        self.checkout = checkout
        files.follow(checkout)
        changes.follow(checkout)
        previous = .page
        switch view {
        case .changes where checkout != nil: show(.changes(.branch))
        case .files where checkout != nil: break
        default: show(.page)
        }
    }

    func show(_ view: WorkCompanionView) {
        if case .reviewPage = view {
            switch self.view {
            case .reviewPage: break
            default: previous = self.view
            }
        }
        self.view = view
        if case .changes(let range) = view { changes.select(range) }
    }

    func closePage() {
        if case .reviewPage = view { show(previous) }
    }
}
