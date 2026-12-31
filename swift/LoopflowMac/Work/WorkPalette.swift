import AppKit
import Loopflow
import LoopflowDesign
import SwiftUI

@MainActor @Observable
final class WorkPaletteController {
    enum Mode { case held, picker, search, shell }

    enum Destination {
        case visit(ViewAddress)
        case command(WorkAction)
        case shell(WorkspaceAddress)
        case setAsideRecords(search: String)
        case repositories
        case abandon(WorkId)
    }

    struct Result {
        let row: PaletteShell.Row
        let destination: Destination
    }

    private enum CatalogItem {
        case work(Work)
        case missingWork(WorkId)
        case keywords(Result, String)
    }

    private struct Catalog {
        let projection: WorkTreeProjection
        let attended: Set<WorkId>
        let labels: [WorkId: String]
        var items: [CatalogItem] = []
        var identityPositions: [String: [Int]] = [:]

        func item(for place: ViewAddress.Place) -> CatalogItem {
            let destination = Destination.visit(.init(place: place))
            func visit(_ row: PaletteShell.Row, _ keywords: String) -> CatalogItem {
                .keywords(Result(row: row, destination: destination), keywords)
            }

            switch place {
            case .work(let id):
                if let work = projection.work(id) { return .work(work) }
                return .missingWork(id)
            case .portfolio:
                let title = projection.title(for: place)
                return visit(.init(title, symbol: "list.bullet", detail: "Work"), "\(title) Work")
            case .workspace(let machine, let id):
                let title = projection.title(for: place)
                let label = projection.machineName(machine)
                return visit(.init(title, symbol: "folder", detail: label), "\(title) \(label) Workspace \(id.rawValue)")
            case .session(let machine, let id):
                let title = projection.title(for: place)
                let label = projection.machineName(machine)
                return visit(.init(title, symbol: "bubble.left", detail: label), "\(title) \(label) Session Conversation \(id)")
            }
        }

        func result(_ item: CatalogItem) -> Result {
            switch item {
            case .work(let work):
                let row = PaletteShell.Row(work.displayName, note: labels[work.id], symbol: "doc.text", detail: "Work")
                return Result(row: row, destination: .visit(.init(place: .work(work.id))))
            case .missingWork(let id):
                return Result(row: .init(id.rawValue, symbol: "doc.text", detail: "Work"),
                              destination: .visit(.init(place: .work(id))))
            case .keywords(let result, _): return result
            }
        }

        mutating func append(_ item: CatalogItem) {
            if case .work(let work) = item {
                let id = work.id.rawValue.lowercased()
                identityPositions[id, default: []].append(items.count)
                if let tracker = work.tracker?.identifier?.lowercased(), tracker != id {
                    identityPositions[tracker, default: []].append(items.count)
                }
            }
            items.append(item)
        }

        func matches(_ query: String) -> [Result] {
            let limit = 80
            if query.isEmpty { return items.prefix(limit).map(result) }

            // Exact identities already follow visit then tree order, even beyond the cap.
            let exact = identityPositions[query.lowercased()] ?? []
            var matched = exact.prefix(limit).map { result(items[$0]) }
            let prepared = PreparedQuery(query)
            projection.searchIndex.withMatcher(for: prepared) { matcher in
                for (position, item) in items.enumerated() {
                    if matched.count == limit { break }
                    switch item {
                    case .work(let work):
                        guard matcher.match(work) != nil, !exact.contains(position) else { continue }
                    case .missingWork(let id):
                        guard prepared.matches(id) else { continue }
                    case .keywords(_, let keywords):
                        guard prepared.matches(keywords) else { continue }
                    }
                    matched.append(result(item))
                }
            }
            if matched.count < limit,
               let title = projection.setAsideMatchLabel(.init(attended: attended, search: query)) {
                matched.append(Result(row: .init(title, symbol: "list.bullet", detail: "All records"),
                                      destination: .setAsideRecords(search: query)))
            }
            return matched
        }
    }

    private(set) var mode: Mode?
    private(set) var index = 0
    private(set) var results: [Result] = [] {
        didSet { rows = results.map(\.row) }
    }
    private(set) var rows: [PaletteShell.Row] = []
    private(set) var message: String?
    @ObservationIgnored private var catalog: Catalog?
    private var checkout: WorkspaceAddress?
    private var place: ViewAddress.Place = .portfolio
    @ObservationIgnored private weak var previousFirstResponder: NSView?
    @ObservationIgnored private weak var window: NSWindow?
    @ObservationIgnored private var selection: NSRange?

    var text = "" {
        didSet {
            guard mode == .search else { return }
            let query = term
            results = catalog?.matches(query) ?? []
            index = 0
            message = query.isEmpty || checkout == nil ? (results.isEmpty ? "No matches" : nil) : "Searching files…"
        }
    }

    var term: String { text.trimmingCharacters(in: .whitespacesAndNewlines) }

    var highlighted: ViewAddress.Place? {
        guard results.indices.contains(index), case .visit(let address) = results[index].destination else { return nil }
        return address.place
    }

    func open(_ mode: Mode, in workWindow: WorkWindow) {
        let recent = workWindow.recent
        guard mode == .search || mode == .shell || !recent.isEmpty else { return }
        if self.mode == nil {
            window = workWindow.nsWindow
            let responder = window?.firstResponder as? NSView
            if let editor = responder as? NSTextView, editor.isFieldEditor, let field = editor.delegate as? NSTextField {
                previousFirstResponder = field
                selection = editor.selectedRange()
            } else {
                previousFirstResponder = responder
            }
        }
        self.mode = mode
        place = workWindow.canvas
        if mode == .shell {
            results = workWindow.store.projection.checkouts(for: place).map { checkout in
                Result(row: .init(workWindow.store.checkoutLabel(checkout), symbol: "terminal", detail: "Open Shell"),
                       destination: .shell(checkout))
            }
            index = 0
            message = nil
            return
        }
        let projection = workWindow.store.projection
        let attended = workWindow.store.attendedWork
        let recentWork = recent.compactMap { place -> WorkId? in
            if case .work(let id) = place { return id }
            return nil
        }
        let labels = projection.repositoryLabels(attended: attended, alongside: recentWork)
        var catalog = Catalog(projection: projection, attended: attended, labels: labels)
        let visits = recent.map(catalog.item)
        if mode != .search {
            results = visits.map(catalog.result)
            index = recent.firstIndex(of: place) ?? 0
            message = nil
            return
        }
        checkout = workWindow.canShowCompanion(.files)
            ? workWindow.companion(for: place).resolve(projection.checkouts(for: place)) : nil
        let commands = WorkAction.commands.filter { $0.enabled(workWindow) }
        let sessions = projection.retainedSessions.sorted { ($0.machine, $0.id) < ($1.machine, $1.id) }
        catalog.items.reserveCapacity(recent.count + commands.count + projection.catalog.count + sessions.count)
        catalog.identityPositions.reserveCapacity(projection.catalog.count)

        for visit in visits.prefix(5) { catalog.append(visit) }
        for action in commands {
            let title = action.title(in: workWindow)
            let mode = action.companionMode
            let row = PaletteShell.Row(title, symbol: mode?.symbol ?? "command", detail: action.key.display)
            let prefix = mode == nil ? "Command" : "Companion"
            catalog.append(.keywords(Result(row: row, destination: .command(action)), "\(prefix) \(title)"))
        }
        if workWindow.store.openRepositoriesWindow != nil {
            let title = "Open Repositories"
            let row = PaletteShell.Row(title, symbol: "folder")
            catalog.append(.keywords(Result(row: row, destination: .repositories), "Command \(title)"))
        }
        if case .work(let id) = place, workWindow.canTriage(.abandon, selection: [id]) {
            let title = "Abandon Work…"
            let row = PaletteShell.Row(title, note: projection.title(for: place), symbol: "command")
            catalog.append(.keywords(Result(row: row, destination: .abandon(id)), "Command \(title)"))
        }
        for visit in visits.dropFirst(5) { catalog.append(visit) }
        let visited = Set(recent)
        for entry in projection.repositoryCatalog(attended: attended) where !visited.contains(.work(entry.id)) {
            catalog.append(.work(entry.work))
        }
        for session in sessions where !visited.contains(session.place) {
            catalog.append(catalog.item(for: session.place))
        }
        self.catalog = catalog
        text = ""
    }

    func findFiles(using query: RegistryQuery) async {
        let term = term
        guard mode == .search, !term.isEmpty, let checkout else { return }
        do {
            try await Task.sleep(for: .milliseconds(150))
            let found = try await query.workspaceFind(checkout, query: term, limit: 20)
            guard !Task.isCancelled, mode == .search, term == self.term, checkout == self.checkout else { return }
            results += found.paths.map { path in
                let target = ViewAddress.Target.file(machineId: checkout.machine, workspace: checkout.workspace,
                                                     path: path, line: nil, revision: nil)
                return Result(row: .init(path, symbol: "doc", detail: "File"),
                              destination: .visit(.init(place: place, target: target)))
            }
            message = results.isEmpty ? "No matches" : found.truncated ? "Refine your search for more files" : nil
        } catch {
            if !Task.isCancelled, mode == .search, term == self.term, checkout == self.checkout {
                message = "Files unavailable · " + error.localizedDescription
            }
        }
    }

    func cycle(_ offset: Int, in workWindow: WorkWindow) {
        if mode == nil || mode == .shell {
            open(.held, in: workWindow)
            if workWindow.canvas == .portfolio && offset > 0 { return }
        }
        if mode == .picker { mode = .held }
        move(offset)
    }

    func move(_ offset: Int) {
        guard !results.isEmpty else { return }
        index = (index + offset + results.count) % results.count
    }

    func commit(_ choice: Int? = nil, in workWindow: WorkWindow) {
        let choice = choice ?? index
        guard results.indices.contains(choice) else { return }
        let destination = results[choice].destination
        if case .visit(let address) = destination, address.place == workWindow.canvas, address.target == nil {
            cancel()
            return
        }
        let recent = mode == .held || mode == .picker
        dismiss()
        switch destination {
        case .visit(let address):
            if recent { workWindow.revisit(address.place) }
            else { workWindow.navigate(to: address) }
        case .shell(let checkout):
            if place == workWindow.canvas { workWindow.openShell(in: checkout) }
        case .command(let action): action.choose(in: workWindow)
        case .repositories: workWindow.store.openRepositoriesWindow?()
        case .abandon(let id): Task { await workWindow.triage(.abandon, works: [id]) }
        case .setAsideRecords(let search): workWindow.store.showAllRecords(from: workWindow, search: search)
        }
    }

    func cancel() {
        defer { dismiss() }
        guard let window, let view = previousFirstResponder, view.window === window,
              !view.isHiddenOrHasHiddenAncestor, view.acceptsFirstResponder else { return }
        #if GHOSTTY_ENABLED
        if let terminal = view as? GhosttyMetalView {
            terminal.requestFocus()
            return
        }
        #endif
        if window.makeFirstResponder(view), let selection,
           let editor = (view as? NSTextField)?.currentEditor(), NSMaxRange(selection) <= editor.string.utf16.count {
            editor.selectedRange = selection
        }
    }

    private func dismiss() {
        mode = nil
        results = []
        catalog = nil
        index = 0
        text = ""
        checkout = nil
        message = nil
        previousFirstResponder = nil
        selection = nil
        window = nil
    }
}

struct WorkPaletteView: View {
    let window: WorkWindow
    let query: RegistryQuery

    var body: some View {
        @Bindable var controller = window.switcher
        PaletteShell(search: controller.mode == .search ? $controller.text : nil,
                     placeholder: "Search Work, Conversations, files and commands",
                     rows: controller.rows, selection: controller.index, message: controller.message,
                     choose: { controller.commit($0, in: window) }, cancel: controller.cancel)
            .task(id: controller.text) { await controller.findFiles(using: query) }
            .accessibilityIdentifier(controller.mode == .search ? "work-command-palette" : "work-recent-switcher")
    }
}
