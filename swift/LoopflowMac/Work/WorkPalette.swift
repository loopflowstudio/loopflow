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
        let keywords: String
        let destination: Destination
    }

    private enum CatalogItem {
        case place(ViewAddress.Place)
        case repositories
        case command(WorkAction)
    }

    private struct CatalogEntry {
        let item: CatalogItem
        let asciiRange: Range<Int>?
    }

    private struct Catalog {
        let projection: WorkTreeProjection
        let attended: Set<WorkId>
        let entries: [CatalogEntry]
        let buffer: ASCIISearchBuffer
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
                       keywords: "", destination: .shell(checkout))
            }
            index = 0
            message = nil
            return
        }
        if mode != .search {
            results = recent.map { Self.paletteResult($0, in: store.projection) }
            index = recent.firstIndex(of: place) ?? 0
            message = nil
            return
        }
        checkout = store.projection.workID(for: place) == nil ? nil
            : store.companion(for: place).resolve(store.projection.checkouts(for: place))
        let projection = store.projection
        let attended = store.attendedWork
        let commands = WorkAction.commands.filter { $0.enabled(store) }
        let allEntries = projection.catalog
        let sessions = projection.retainedSessions.sorted { ($0.machine, $0.id) < ($1.machine, $1.id) }
        var entries: [CatalogEntry] = []
        entries.reserveCapacity(recent.count + commands.count + allEntries.count + sessions.count)
        var buffer = ASCIISearchBuffer(minimumCapacity: (recent.count + allEntries.count + sessions.count) * 64 + commands.count * 24)

        let split = min(5, recent.count)
        for recentPlace in recent.prefix(split) {
            entries.append(Self.indexPlace(recentPlace, in: projection, buffer: &buffer))
        }
        for action in commands {
            let range = buffer.appendJoined(Self.commandPrefix(action), action.title)
            entries.append(CatalogEntry(item: .command(action), asciiRange: range))
        }
        if store.openRepositoriesWindow != nil {
            let range = buffer.appendJoined("Command", Self.repositoriesTitle)
            entries.append(CatalogEntry(item: .repositories, asciiRange: range))
        }
        for recentPlace in recent.dropFirst(split) {
            entries.append(Self.indexPlace(recentPlace, in: projection, buffer: &buffer))
        }
        var seen = Set(recent)
        seen.formUnion(projection.setAsideWork(attended: attended).lazy.map(ViewAddress.Place.work))
        for entry in allEntries {
            let target = ViewAddress.Place.work(entry.id)
            if seen.insert(target).inserted {
                let range = PlaceDescriptor(work: entry.work).append(to: &buffer)
                entries.append(CatalogEntry(item: .place(target), asciiRange: range))
            }
        }
        for session in sessions {
            let target = ViewAddress.Place.session(machineId: session.machine, id: session.id)
            if seen.insert(target).inserted {
                entries.append(Self.indexPlace(target, in: projection, buffer: &buffer))
            }
        }
        catalog = Catalog(projection: projection, attended: attended, entries: entries, buffer: buffer)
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
                return Result(row: .init(path, symbol: "doc", detail: "File"), keywords: path,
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
            return catalog.entries.prefix(limit).map { Self.materialize($0.item, in: projection) }
        }
        var matched: [Result] = []
        matched.reserveCapacity(limit)
        catalog.buffer.withScanner(for: PreparedQuery(query).asciiNeedle) { scanner in
            for entry in catalog.entries {
                let result: Result
                if scanner.canMatchASCII, let range = entry.asciiRange {
                    guard scanner.contains(in: range) else { continue }
                    result = Self.materialize(entry.item, in: projection)
                } else {
                    result = Self.materialize(entry.item, in: projection)
                    guard result.keywords.localizedStandardContains(query) else { continue }
                }
                matched.append(result)
                if matched.count == limit { break }
            }
        }
        if matched.count < limit,
           let title = projection.setAsideMatchLabel(.init(attended: catalog.attended, search: query)) {
            matched.append(Result(row: .init(title, symbol: "list.bullet", detail: "All records"),
                                  keywords: query, destination: .setAsideRecords(search: query)))
        }
        return matched
    }

    private struct PlaceDescriptor {
        let title: String
        let symbol: String
        let detail: String
        let k1: String
        let k2: String?
        let k3: String?

        init(place: ViewAddress.Place, in projection: WorkTreeProjection) {
            title = projection.title(for: place)
            switch place {
            case .portfolio:
                (symbol, detail, k1, k2, k3) = ("list.bullet", "Work", "", nil, nil)
            case .work(let id):
                let work = projection.work(id)
                (symbol, detail, k1, k2, k3) = ("doc.text", "Work", id.rawValue, work?.title, work?.repository?.remoteUrl)
            case .workspace(let machine, let id):
                (symbol, detail, k1, k2, k3) = ("folder", projection.machines[machine]?.label ?? machine, "Workspace", id.rawValue, nil)
            case .session(let machine, let id):
                (symbol, detail, k1, k2, k3) = ("bubble.left", projection.machines[machine]?.label ?? machine, "Session", "Conversation", id)
            }
        }

        init(work: Work) {
            title = work.displayName
            symbol = "doc.text"
            detail = "Work"
            k1 = work.id.rawValue
            k2 = work.title
            k3 = work.repository?.remoteUrl
        }

        func append(to buffer: inout ASCIISearchBuffer) -> Range<Int>? {
            buffer.appendJoined(title, detail, k1, k2, k3)
        }

        func result(for place: ViewAddress.Place) -> Result {
            let keywords = [title, detail, k1, k2, k3].compactMap { $0 }.joined(separator: " ")
            return Result(
                row: .init(title, symbol: symbol, detail: detail),
                keywords: keywords,
                destination: .visit(.init(place: place))
            )
        }
    }

    private static func commandPrefix(_ action: WorkAction) -> String {
        CompanionMode(rawValue: action.title) == nil ? "Command" : "Companion"
    }

    private static func indexPlace(
        _ place: ViewAddress.Place,
        in projection: WorkTreeProjection,
        buffer: inout ASCIISearchBuffer
    ) -> CatalogEntry {
        CatalogEntry(item: .place(place), asciiRange: PlaceDescriptor(place: place, in: projection).append(to: &buffer))
    }

    private static let repositoriesTitle = "Open Repositories"

    private static func materialize(_ item: CatalogItem, in projection: WorkTreeProjection) -> Result {
        switch item {
        case .repositories:
            return Result(row: .init(repositoriesTitle, symbol: "folder"),
                          keywords: "Command " + repositoriesTitle, destination: .repositories)
        case .command(let action):
            let mode = CompanionMode(rawValue: action.title)
            return Result(
                row: .init(action.title, symbol: mode?.symbol ?? "command", detail: action.key.display),
                keywords: "\(commandPrefix(action)) \(action.title)",
                destination: .command(action)
            )
        case .place(let place):
            return paletteResult(place, in: projection)
        }
    }

    private static func paletteResult(_ place: ViewAddress.Place, in projection: WorkTreeProjection) -> Result {
        PlaceDescriptor(place: place, in: projection).result(for: place)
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
