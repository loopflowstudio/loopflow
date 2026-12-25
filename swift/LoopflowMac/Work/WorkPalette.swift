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
    }

    struct Result {
        let row: PaletteShell.Row
        let destination: Destination
    }

    private enum CatalogItem {
        case work(Work)
        case keywords(Result, fields: [String], range: Range<Int>?)
    }

    @MainActor private struct Catalog {
        let projection: WorkTreeProjection
        let attended: Set<WorkId>
        let labels: [WorkId: String]
        var items: [CatalogItem] = []
        var positions: [WorkId: Int] = [:]
        var buffer = ASCIISearchBuffer()

        func result(_ item: CatalogItem) -> Result {
            switch item {
            case .work(let work):
                WorkPaletteController.placeResult(.work(work.id), in: projection, labels: labels)
            case .keywords(let result, _, _): result
            }
        }

        mutating func append(_ work: Work) {
            positions[work.id] = items.count
            items.append(.work(work))
        }

        mutating func append(_ result: Result, fields: [String]) {
            items.append(.keywords(result, fields: fields, range: buffer.appendJoined(fields)))
        }

        mutating func append(_ place: ViewAddress.Place) {
            if case .work(let id) = place, let work = projection.work(id) {
                append(work)
                return
            }
            let result = WorkPaletteController.placeResult(place, in: projection, labels: labels)
            let row = result.row
            let fields = switch place {
            case .portfolio: [row.title, row.detail]
            case .work(let id): [id.rawValue] // A visit missing from this snapshot.
            case .workspace(_, let id): [row.title, row.detail, "Workspace", id.rawValue]
            case .session(_, let id): [row.title, row.detail, "Session", "Conversation", id]
            }
            append(result, fields: fields)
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
            results = matchCatalog(query)
            index = 0
            message = query.isEmpty || checkout == nil ? (results.isEmpty ? "No matches" : nil) : "Searching files…"
        }
    }

    var term: String { text.trimmingCharacters(in: .whitespacesAndNewlines) }

    var highlighted: ViewAddress.Place? {
        guard results.indices.contains(index), case .visit(let address) = results[index].destination else { return nil }
        return address.place
    }

    func open(_ mode: Mode, in store: WorkStore) {
        guard mode == .search || mode == .shell || !store.recent.isEmpty else { return }
        if self.mode == nil {
            window = store.window
            let responder = window?.firstResponder as? NSView
            if let editor = responder as? NSTextView, editor.isFieldEditor, let field = editor.delegate as? NSTextField {
                previousFirstResponder = field
                selection = editor.selectedRange()
            } else {
                previousFirstResponder = responder
            }
        }
        self.mode = mode
        place = store.canvas
        let recent = store.recent
        if mode == .shell {
            results = store.projection.checkouts(for: place).map { checkout in
                Result(row: .init(store.checkoutLabel(checkout), symbol: "terminal", detail: "Open Shell"),
                       destination: .shell(checkout))
            }
            index = 0
            message = nil
            return
        }
        let projection = store.projection
        let attended = store.attendedWork
        let recentWork = recent.compactMap { place -> WorkId? in
            if case .work(let id) = place { return id }
            return nil
        }
        let labels = projection.projectLabels(attended: attended, alongside: recentWork)
        if mode != .search {
            results = recent.map { Self.placeResult($0, in: projection, labels: labels) }
            index = recent.firstIndex(of: place) ?? 0
            message = nil
            return
        }
        checkout = projection.workID(for: place) == nil ? nil
            : store.companion(for: place).resolve(projection.checkouts(for: place))
        let commands = WorkAction.commands.filter { $0.enabled(store) }
        let sessions = projection.retainedSessions.sorted { ($0.machine, $0.id) < ($1.machine, $1.id) }
        var catalog = Catalog(projection: projection, attended: attended, labels: labels)
        catalog.items.reserveCapacity(recent.count + commands.count + projection.catalog.count + sessions.count)
        catalog.positions.reserveCapacity(projection.catalog.count)
        catalog.buffer = ASCIISearchBuffer(minimumCapacity: (recent.count + sessions.count) * 64 + commands.count * 24)

        for place in recent.prefix(5) { catalog.append(place) }
        for action in commands {
            let mode = CompanionMode(rawValue: action.title)
            let row = PaletteShell.Row(action.title, symbol: mode?.symbol ?? "command", detail: action.key.display)
            catalog.append(Result(row: row, destination: .command(action)),
                           fields: [mode == nil ? "Command" : "Companion", action.title])
        }
        if store.openRepositoriesWindow != nil {
            let row = PaletteShell.Row("Open Repositories", symbol: "folder")
            catalog.append(Result(row: row, destination: .repositories), fields: ["Command", row.title])
        }
        for place in recent.dropFirst(5) { catalog.append(place) }
        let hidden = Set(projection.setAsideWork(attended: attended))
        for entry in projection.catalog where catalog.positions[entry.id] == nil && !hidden.contains(entry.id) {
            catalog.append(entry.work)
        }
        let visited = Set(recent)
        for session in sessions {
            let target = ViewAddress.Place.session(machineId: session.machine, id: session.id)
            if !visited.contains(target) { catalog.append(target) }
        }
        self.catalog = catalog
        text = ""
    }

    func findFiles(using query: RegistryQuery) async {
        let term = term
        guard mode == .search, !term.isEmpty, let checkout else { return }
        do {
            try await Task.sleep(for: .milliseconds(150))
            let found = try await query.workspaceFind(checkout.workspace, machine: checkout.machine, query: term, limit: 20)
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

    func cycle(_ offset: Int, in store: WorkStore) {
        if mode == nil || mode == .shell {
            open(.held, in: store)
            if store.canvas == .portfolio && offset > 0 { return }
        }
        if mode == .picker { mode = .held }
        move(offset)
    }

    func move(_ offset: Int) {
        guard !results.isEmpty else { return }
        index = (index + offset + results.count) % results.count
    }

    func commit(_ choice: Int? = nil, in store: WorkStore) {
        let choice = choice ?? index
        guard results.indices.contains(choice) else { return }
        let destination = results[choice].destination
        if case .visit(let address) = destination, address.place == store.canvas, address.target == nil {
            cancel()
            return
        }
        dismiss()
        switch destination {
        case .visit(let address): store.navigate(to: address)
        case .shell(let checkout):
            if place == store.canvas { store.openShell(in: checkout) }
        case .command(let action): action.choose(in: store)
        case .repositories: store.openRepositoriesWindow?()
        case .setAsideRecords(let search): store.showAllRecords(search: search)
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

    private func matchCatalog(_ query: String) -> [Result] {
        guard let catalog else { return [] }
        let limit = 80
        let projection = catalog.projection
        if query.isEmpty {
            return catalog.items.prefix(limit).map(catalog.result)
        }
        let prepared = PreparedQuery(query)
        let index = projection.searchIndex()
        // Resolve only visible identities, in visit then tree order, before applying the cap.
        let exact = index.exactIdentities(for: prepared).compactMap { catalog.positions[$0] }.sorted()
        var matched = exact.prefix(limit).map { catalog.result(catalog.items[$0]) }
        matched.reserveCapacity(limit)
        index.withMatcher(for: prepared) { matcher in
            catalog.buffer.withScanner(for: prepared.asciiNeedle) { scanner in
                for position in catalog.items.indices {
                    if matched.count == limit { break }
                    switch catalog.items[position] {
                    case .work(let work):
                        guard matcher.match(work) != nil, !exact.contains(position) else { continue }
                    case .keywords(_, let fields, let range):
                        if scanner.canMatchASCII, let range {
                            guard scanner.contains(in: range) else { continue }
                        } else {
                            guard fields.joined(separator: " ").localizedStandardContains(query) else { continue }
                        }
                    }
                    matched.append(catalog.result(catalog.items[position]))
                }
            }
        }
        if matched.count < limit,
           let title = projection.setAsideMatchLabel(.init(attended: catalog.attended, search: query)) {
            matched.append(Result(row: .init(title, symbol: "list.bullet", detail: "All records"),
                                  destination: .setAsideRecords(search: query)))
        }
        return matched
    }

    private static func placeResult(_ place: ViewAddress.Place, in projection: WorkTreeProjection,
                                    labels: [WorkId: String]) -> Result {
        let title = projection.title(for: place)
        let row: PaletteShell.Row = switch place {
        case .portfolio: .init(title, symbol: "list.bullet", detail: "Work")
        case .work(let id): .init(title, note: labels[id], symbol: "doc.text", detail: "Work")
        case .workspace(let machine, _): .init(title, symbol: "folder", detail: projection.machines[machine]?.label ?? machine)
        case .session(let machine, _): .init(title, symbol: "bubble.left", detail: projection.machines[machine]?.label ?? machine)
        }
        return Result(row: row, destination: .visit(.init(place: place)))
    }
}

struct WorkPaletteView: View {
    let store: WorkStore
    let query: RegistryQuery

    var body: some View {
        @Bindable var controller = store.switcher
        PaletteShell(search: controller.mode == .search ? $controller.text : nil,
                     placeholder: "Search Work, Conversations, files and commands",
                     rows: controller.rows, selection: controller.index, message: controller.message,
                     choose: { controller.commit($0, in: store) }, cancel: controller.cancel)
            .task(id: controller.text) { await controller.findFiles(using: query) }
            .accessibilityIdentifier(controller.mode == .search ? "work-command-palette" : "work-recent-switcher")
    }
}
