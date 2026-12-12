import Foundation
import Loopflow
import Observation

enum WorkCompanionView: Hashable {
    case page
    case changes(WorkChangeRange)
    case files
    case reviewPage(path: String)
}

struct ReviewPageIdentity: Hashable {
    let checkout: WorkCheckout
    let path: String

    var title: String { URL(fileURLWithPath: path).lastPathComponent }
}

@MainActor @Observable
final class WorkCompanion {
    struct PageRequest: Hashable {
        let identity: ReviewPageIdentity
        let revision: Int
    }

    let files: WorkCheckoutBrowser
    let changes: WorkChangesReading
    private let query: RegistryQuery
    var layout: WorkPageLayout = .both
    var splitRatio = 0.62
    private(set) var checkout: WorkCheckout?
    private(set) var view: WorkCompanionView = .page
    private(set) var availablePages: Reading<[String]> = .loading
    private(set) var pageFailure: String?
    private var previous: WorkCompanionView = .page
    private var pageHTML: [String: String] = [:]
    @ObservationIgnored private var pageOffsets: [String: CGPoint] = [:]
    private var pageRevision = 0
    private var discoveryRevision = 0

    init(query: RegistryQuery) {
        self.query = query
        files = WorkCheckoutBrowser(query: query)
        changes = WorkChangesReading(query: query)
    }

    func follow(_ checkout: WorkCheckout?) {
        guard self.checkout != checkout else { return }
        self.checkout = checkout
        files.follow(checkout)
        changes.follow(checkout)
        discoveryRevision += 1
        availablePages = .loading
        pageHTML.removeAll()
        pageOffsets.removeAll()
        pageFailure = nil
        previous = .page
        switch view {
        case .changes where checkout != nil: show(.changes(.branch))
        case .files where checkout != nil: break
        default: show(.page)
        }
    }

    func show(_ view: WorkCompanionView) {
        if case .reviewPage = view {
            guard checkout != nil else { return }
            if pageRequest == nil { previous = self.view }
            reloadPage()
        }
        self.view = view
        if case .changes(let range) = view { changes.select(range) }
    }

    func open(_ view: WorkCompanionView, splitWidth: CGFloat) {
        show(view)
        guard view != .page else { return }
        if layout == .session { layout = .both }
        guard layout == .both, splitWidth > 0 else { return }
        let minimum = PaneGeometry.minimum.width
        let sizing = SplitSizing(extent: splitWidth, firstMinimum: minimum, secondMinimum: minimum)
        let target = 1 - (420 + sizing.divider / 2) / splitWidth
        splitRatio = min(splitRatio, sizing.constrain(target))
    }

    func closePage() {
        if case .reviewPage = view { show(previous) }
    }

    var pageRequest: PageRequest? {
        guard let checkout, case .reviewPage(let path) = view else { return nil }
        return PageRequest(identity: .init(checkout: checkout, path: path), revision: pageRevision)
    }

    var reviewHTML: String? { pageRequest.flatMap { pageHTML[$0.identity.path] } }

    func reloadPage() {
        pageFailure = nil
        pageRevision += 1
    }

    func savedOffset(for page: ReviewPageIdentity) -> CGPoint {
        pageOffsets[page.path] ?? .zero
    }

    func noteScroll(_ offset: CGPoint, for request: PageRequest) {
        if request == pageRequest { pageOffsets[request.identity.path] = offset }
    }

    func readPage(_ request: PageRequest) async {
        guard pageRequest == request else { return }
        let page = request.identity
        do {
            let file = try await query.workspaceFile(page.checkout.workspace, machine: page.checkout.machine,
                                                     path: page.path)
            guard !Task.isCancelled, pageRequest == request else { return }
            guard file.state == .text else { throw RegistryQueryError(file.state.title) }
            guard let html = file.content else { throw RegistryQueryError("The page has no readable HTML.") }
            pageHTML[page.path] = html
        } catch {
            guard !Task.isCancelled, pageRequest == request else { return }
            pageFailure = error.localizedDescription
        }
    }

    func discoverPages(for checkout: WorkCheckout) async {
        guard self.checkout == checkout else { return }
        discoveryRevision += 1
        let revision = discoveryRevision
        let reading: Reading<[String]>
        do {
            let inventory = try await query.workspaceFind(checkout.workspace, machine: checkout.machine, limit: 0)
            reading = .available(inventory.scratch.filter { path in
                let lower = path.lowercased()
                return lower.hasSuffix(".html") && !lower.hasSuffix(".page.html")
            })
        } catch {
            reading = availablePages.failed(error.localizedDescription)
        }
        guard !Task.isCancelled, discoveryRevision == revision else { return }
        availablePages = reading
    }
}
