import AppKit
import Darwin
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
    }

    struct Result {
        let row: PaletteShell.Row
        let keywords: String
        let destination: Destination
    }

    private enum CatalogItem {
        case place(ViewAddress.Place)
        case command(WorkAction)
    }

    private struct CatalogEntry {
        let item: CatalogItem
        let asciiRange: Range<Int>?
    }

    private(set) var mode: Mode?
    private(set) var index = 0
    private(set) var results: [Result] = [] {
        didSet { rows = results.map(\.row) }
    }
    private(set) var rows: [PaletteShell.Row] = []
    private(set) var message: String?
    @ObservationIgnored private var catalog: [CatalogEntry] = []
    @ObservationIgnored private var catalogBuffer = ASCIISearchBuffer()
    @ObservationIgnored private var catalogProjection: WorkTreeProjection?
    private var checkout: WorkspaceAddress?
    private var place: ViewAddress.Place = .allWork
    @ObservationIgnored private weak var previousFirstResponder: NSView?
    @ObservationIgnored private weak var window: NSWindow?
    @ObservationIgnored private var selection: NSRange?

    var text = "" {
        didSet {
            guard mode == .search else { return }
            let query = term
            if let projection = catalogProjection {
                results = matchCatalog(query: query, in: projection)
            } else {
                results = []
            }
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
            results = recent.map(store.paletteResult)
            index = recent.firstIndex(of: place) ?? 0
            message = nil
            return
        }
        checkout = store.projection.workID(for: place) == nil ? nil
            : store.companion(for: place).resolve(store.projection.checkouts(for: place))
        let projection = store.projection
        let commands = WorkAction.commands.filter { $0.enabled(store) }
        let allEntries = projection.entries(.all)
        let sessions = projection.retainedSessions.sorted { ($0.machine, $0.id) < ($1.machine, $1.id) }
        var seen = Set(recent)
        var entries: [CatalogEntry] = []
        entries.reserveCapacity(recent.count + commands.count + allEntries.count + sessions.count)
        var buffer = ASCIISearchBuffer(minimumCapacity: (recent.count + allEntries.count + sessions.count) * 64 + commands.count * 24)

        let split = min(5, recent.count)
        for recentPlace in recent.prefix(split) {
            entries.append(Self.indexPlace(recentPlace, in: projection, buffer: &buffer))
        }
        for action in commands {
            let prefix = CompanionMode(rawValue: action.title) == nil ? "Command" : "Companion"
            let range = buffer.appendJoined(prefix, action.title)
            entries.append(CatalogEntry(item: .command(action), asciiRange: range))
        }
        for recentPlace in recent.dropFirst(split) {
            entries.append(Self.indexPlace(recentPlace, in: projection, buffer: &buffer))
        }
        for entry in allEntries {
            let target = ViewAddress.Place.work(entry.id)
            if seen.insert(target).inserted {
                let work = entry.work
                let title = work.shortName ?? work.title
                let range = buffer.appendJoined(title, "Work", work.id.rawValue, work.title, work.repository?.remoteUrl)
                entries.append(CatalogEntry(item: .place(target), asciiRange: range))
            }
        }
        for session in sessions {
            let target = ViewAddress.Place.session(machineId: session.machine, id: session.id)
            if seen.insert(target).inserted {
                entries.append(Self.indexPlace(target, in: projection, buffer: &buffer))
            }
        }
        catalogProjection = projection
        catalogBuffer = buffer
        catalog = entries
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
            if store.canvas == .allWork && offset > 0 { return }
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
        catalog = []
        catalogBuffer = ASCIISearchBuffer()
        catalogProjection = nil
        index = 0
        text = ""
        checkout = nil
        message = nil
        previousFirstResponder = nil
        selection = nil
        window = nil
    }

    private func matchCatalog(query: String, in projection: WorkTreeProjection) -> [Result] {
        if query.isEmpty {
            return catalog.prefix(80).map { Self.materialize($0.item, in: projection) }
        }
        let prepared = PreparedQuery(query)
        var matched: [Result] = []
        matched.reserveCapacity(80)
        func scan(hayBase: UnsafePointer<UInt8>?, needleBase: UnsafePointer<UInt8>?, needleCount: Int) {
            for entry in catalog {
                let hits: Bool
                if let range = entry.asciiRange, let hayBase, let needleBase {
                    hits = range.count >= needleCount
                        && Darwin.memmem(hayBase + range.lowerBound, range.count, needleBase, needleCount) != nil
                } else {
                    hits = Self.keywords(for: entry.item, in: projection).localizedStandardContains(query)
                }
                if hits {
                    matched.append(Self.materialize(entry.item, in: projection))
                    if matched.count == 80 { break }
                }
            }
        }
        if let needle = prepared.asciiNeedle {
            catalogBuffer.withBaseAddress { hayBase in
                needle.withUnsafeBufferPointer { needleBuf in
                    scan(hayBase: hayBase, needleBase: needleBuf.baseAddress, needleCount: needleBuf.count)
                }
            }
        } else {
            scan(hayBase: nil, needleBase: nil, needleCount: 0)
        }
        return matched
    }

    private static func indexPlace(
        _ place: ViewAddress.Place,
        in projection: WorkTreeProjection,
        buffer: inout ASCIISearchBuffer
    ) -> CatalogEntry {
        let title = projection.title(for: place)
        let range: Range<Int>? = switch place {
        case .allWork:
            buffer.appendJoined(title, "Work", "")
        case .work(let id):
            if let work = projection.work(id) {
                buffer.appendJoined(title, "Work", id.rawValue, work.title, work.repository?.remoteUrl)
            } else {
                buffer.appendJoined(title, "Work", id.rawValue)
            }
        case .workspace(let machine, let id):
            buffer.appendJoined(title, machineName(machine, in: projection), "Workspace", id.rawValue)
        case .session(let machine, let id):
            buffer.appendJoined(title, machineName(machine, in: projection), "Session", "Conversation", id)
        }
        return CatalogEntry(item: .place(place), asciiRange: range)
    }

    private static func keywords(for item: CatalogItem, in projection: WorkTreeProjection) -> String {
        switch item {
        case .command(let action):
            let prefix = CompanionMode(rawValue: action.title) == nil ? "Command " : "Companion "
            return prefix + action.title
        case .place(let place):
            return paletteResult(place, in: projection).keywords
        }
    }

    private static func materialize(_ item: CatalogItem, in projection: WorkTreeProjection) -> Result {
        switch item {
        case .command(let action):
            let mode = CompanionMode(rawValue: action.title)
            return Result(
                row: .init(action.title, symbol: mode?.symbol ?? "command", detail: action.key.display),
                keywords: (mode == nil ? "Command " : "Companion ") + action.title,
                destination: .command(action)
            )
        case .place(let place):
            return paletteResult(place, in: projection)
        }
    }

    private static func machineName(_ id: String, in projection: WorkTreeProjection) -> String {
        projection.machines[id]?.label ?? id
    }

    fileprivate static func paletteResult(_ place: ViewAddress.Place, in projection: WorkTreeProjection) -> Result {
        let title = projection.title(for: place)
        let info: (symbol: String, detail: String, keywords: String)
        switch place {
        case .allWork: info = ("list.bullet", "Work", "")
        case .work(let id):
            let work = projection.work(id)
            info = ("doc.text", "Work", [id.rawValue, work?.title, work?.repository?.remoteUrl].compactMap { $0 }.joined(separator: " "))
        case .workspace(let machine, let id):
            info = ("folder", machineName(machine, in: projection), "Workspace " + id.rawValue)
        case .session(let machine, let id):
            info = ("bubble.left", machineName(machine, in: projection), "Session Conversation " + id)
        }
        return .init(row: .init(title, symbol: info.symbol, detail: info.detail),
                     keywords: [title, info.detail, info.keywords].joined(separator: " "), destination: .visit(.init(place: place)))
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

private extension WorkStore {
    func paletteResult(_ place: ViewAddress.Place) -> WorkPaletteController.Result {
        WorkPaletteController.paletteResult(place, in: projection)
    }
}
