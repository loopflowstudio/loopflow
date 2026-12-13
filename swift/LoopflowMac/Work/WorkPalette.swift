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
        case shell(WorkCheckoutFiles)
    }

    struct Result {
        let row: PaletteShell.Row
        let keywords: String
        let destination: Destination
    }

    private(set) var mode: Mode?
    private(set) var index = 0
    private(set) var results: [Result] = []
    private(set) var message: String?
    private var catalog: [Result] = []
    private var checkout: WorkCheckoutFiles?
    private var place: ViewAddress.Place = .allWork
    @ObservationIgnored private weak var previousFirstResponder: NSView?
    @ObservationIgnored private weak var window: NSWindow?
    @ObservationIgnored private var selection: NSRange?

    var text = "" {
        didSet {
            guard mode == .search else { return }
            let query = term
            let matches = catalog.lazy.filter { query.isEmpty || $0.keywords.localizedStandardContains(query) }
            results = Array(matches.prefix(80))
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
            results = recent.map { store.paletteResult($0) }
            index = recent.firstIndex(of: place) ?? 0
            message = nil
            return
        }
        checkout = store.projection.workID(for: place) == nil ? nil
            : store.companion(for: place).resolve(store.projection.checkouts(for: place))
        let actions = WorkAction.commands.filter { action in
            ![WorkAction.search.id, WorkAction.reverse.id].contains(action.id) && action.enabled(store)
        }
        let commands = actions.map { action in
            let mode = CompanionMode(rawValue: action.title)
            return Result(row: .init(action.title, symbol: mode?.symbol ?? "command", detail: action.key.display),
                          keywords: (mode == nil ? "Command " : "Companion ") + action.title,
                          destination: .command(action))
        }
        var seen = Set(recent)
        catalog = recent.prefix(5).map { store.paletteResult($0) } + commands
        catalog += recent.dropFirst(5).map { store.paletteResult($0) }
        for entry in store.projection.entries(.all) {
            let target = ViewAddress.Place.work(entry.id)
            if seen.insert(target).inserted { catalog.append(store.paletteResult(target)) }
        }
        let sessions = store.projection.retainedSessions.sorted { ($0.machine, $0.id) < ($1.machine, $1.id) }
        for session in sessions {
            let target = ViewAddress.Place.session(machineId: session.machine, id: session.id)
            if seen.insert(target).inserted { catalog.append(store.paletteResult(target)) }
        }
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
        case .command(let action):
            if action.id == WorkAction.recent.id { store.openRecentPicker() }
            else { action.perform(store) }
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
    let store: WorkStore
    let query: RegistryQuery

    var body: some View {
        @Bindable var controller = store.switcher
        PaletteShell(search: controller.mode == .search ? $controller.text : nil,
                     placeholder: "Search Work, Conversations, files and commands",
                     rows: controller.results.map(\.row), selection: controller.index, message: controller.message,
                     choose: { controller.commit($0, in: store) }, cancel: controller.cancel)
            .task(id: controller.text) { await controller.findFiles(using: query) }
            .accessibilityIdentifier(controller.mode == .search ? "work-command-palette" : "work-recent-switcher")
    }
}

private extension WorkStore {
    func paletteResult(_ place: ViewAddress.Place) -> WorkPaletteController.Result {
        let title = projection.title(for: place)
        let info: (symbol: String, detail: String, keywords: String)
        switch place {
        case .allWork: info = ("list.bullet", "Work", "")
        case .work(let id):
            let work = projection.work(id)
            info = ("doc.text", "Work", [id.rawValue, work?.title, work?.repository?.remoteUrl].compactMap { $0 }.joined(separator: " "))
        case .workspace(let machine, let id):
            info = ("folder", machineName(machine), "Workspace " + id.rawValue)
        case .session(let machine, let id):
            info = ("bubble.left", machineName(machine), "Session Conversation " + id)
        }
        return .init(row: .init(title, symbol: info.symbol, detail: info.detail),
                     keywords: [title, info.detail, info.keywords].joined(separator: " "), destination: .visit(.init(place: place)))
    }
}
