import AppKit
import Loopflow
import LoopflowDesign
import SwiftUI

enum ChangesSource {
    case workspace(WorkspaceAddress)
    case turn(ViewAddress.Turn)
}

private extension ViewAddress.Turn {
    var address: WorkTreeProjection.SessionAddress { .init(machine: machine, id: session) }
}

private struct ChangesFileRow: Identifiable {
    let path: String
    let lines: ChangedLines?
    var id: String { path }
}

struct DiffPosition {
    var path: String?
    var row: Int?
    var whole = false

    fileprivate mutating func moveFile(_ offset: Int, in files: [ChangesFileRow]) {
        guard let index = files.firstIndex(where: { $0.path == path }), files.indices.contains(index + offset) else { return }
        self = .init(path: files[index + offset].path)
    }

    mutating func moveHunk(_ offset: Int, in patch: CompanionPatch) {
        let current = row ?? -1
        let next = offset > 0 ? patch.hunks.first { $0 > current } : patch.hunks.last { $0 < current }
        if let next { row = next; whole = false }
    }
}

struct CompanionPatch: Sendable {
    let before: String
    let afterRevision: String?
    let path: String
    let binary: Bool
    let truncated: Bool
    let file: ReviewFile?
    let rows: [DiffSurface.Row]
    let hunks: [Int]
    let maximum: Int

    init(patch: String, binary: Bool, truncated: Bool, before: String, afterRevision: String?, path: String) {
        self.before = before
        self.afterRevision = afterRevision
        self.path = path
        self.binary = binary
        self.truncated = truncated
        let file = ReviewDiff.parse(patch).files.first
        self.file = file
        let rows = file?.rows ?? []
        self.rows = rows
        hunks = rows.indices.filter { rows[$0].isHunk }
        maximum = rows.reduce(0) { max($0, $1.old ?? 0, $1.new ?? 0) }
    }

    var after: String { afterRevision ?? "working tree" }

    func source(at index: Int?) -> (path: String, line: Int?, revision: String?, side: ReviewSelection.Side) {
        let row = index.flatMap { rows.indices.contains($0) ? rows[$0] : nil }
        let old = file?.status == .deleted || (row?.old != nil && row?.new == nil)
        let span = row.flatMap { $0.isHunk ? ReviewDiff.hunkSpan($0.text) : nil }
        if old { return (file?.oldPath ?? path, row?.old ?? span?.old, before, .old) }
        return (path, row?.new ?? span?.new, afterRevision, .new)
    }

    func anchor(at index: Int) -> DiffLineAnchor? {
        DiffLineAnchor(rows[index], path: path, oldPath: file?.oldPath, before: before, after: after)
    }

    func contains(_ range: ReviewSelection) -> Bool {
        switch range.side {
        case .new: range.path == path && range.revision == after
        case .old: range.path == (file?.oldPath ?? path) && range.revision == before
        }
    }

    @MainActor func selected(by comments: ReviewComments) -> Set<Int> {
        var numbered: [ReviewSelection.Side: [Int: String]] = [:]
        var ranges = (comments.items + comments.sent.map(\.note)).compactMap { note -> ReviewSelection? in
            guard let range = note.original, contains(range), let file else { return nil }
            let lines = numbered[range.side] ?? range.numbered(in: file)
            numbered[range.side] = lines
            return note.anchored(in: lines)
        }
        if let selection = comments.selection, contains(selection) { ranges.append(selection) }
        guard !ranges.isEmpty else { return [] }
        return Set(rows.indices.lazy.filter { anchor(at: $0)?.isCovered(by: ranges) == true })
    }
}

struct WorkChangesView: View {
    let window: WorkWindow
    let companion: WorkCompanionStore
    let source: ChangesSource
    let focused: Bool
    private var query: RegistryQuery { window.deck.query }

    private var location: (machine: String, checkout: WorkspaceAddress?) {
        switch source {
        case .workspace(let files): (files.machine, files)
        case .turn(let turn): (turn.machine, window.store.projection.checkout(for: turn.address))
        }
    }

    var comments: ReviewComments? {
        let projection = window.store.projection
        let owner = projection.pageOwner(location.checkout, asking: projection.workID(for: window.canvas))
        return owner.map { window.deck.transcripts.reviewQueues[$0] }
    }

    @State private var changes: Reading<[ChangesFileRow]> = .loading
    @State private var patch: Reading<CompanionPatch> = .loading
    @State private var attempt = 0
    @FocusState private var navigating: Bool

    private var selectedPatch: Reading<CompanionPatch> {
        if let value = patch.value, value.path != companion.diff.path { return .loading }
        return patch
    }

    var body: some View {
        let (machine, live) = location
        let failure = window.store.machineUnavailability(machine)
        let listing = failure.map(changes.failed) ?? changes
        VStack(alignment: .leading, spacing: Spacing.sm) {
            if case .turn(let turn) = source {
                HStack {
                    MetaLine([.init("\(turn.before.prefix(8)) → \(turn.after.prefix(8))")])
                    if live != nil || !window.store.projection.checkouts(for: window.canvas).isEmpty {
                        Button("Workspace changes") {
                            window.navigate(to: .init(place: window.canvas, target: .changes(checkout: live)))
                        }.buttonStyle(LoopflowButtonStyle(.quiet))
                    }
                }
            }
            ReadingView(listing, loading: "Reading changes…", unavailable: "Changes unavailable",
                        retry: { attempt += 1 }) { files in
                if files.isEmpty { StateView("No changes") { Button("Refresh") { attempt += 1 } } }
                else {
                    toolbar(files)
                    if let path = companion.diff.path {
                        preview
                            .task(id: attempt) { await load(path) }
                            .id(path)
                    }
                }
            }
        }
        .padding(Spacing.md)
        .onKeyPress(phases: [.down, .repeat]) { key in
            guard key.modifiers.isEmpty, navigating, let files = changes.value else { return .ignored }
            switch key.characters {
            case "j", "k": companion.diff.moveFile(key.characters == "j" ? 1 : -1, in: files)
            case "n", "p":
                if let value = selectedPatch.value { companion.diff.moveHunk(key.characters == "n" ? 1 : -1, in: value) }
            default: return .ignored
            }
            return .handled
        }
        .onChange(of: failure == nil) { _, live in
            if live { attempt += 1 }
        }
        .task(id: attempt) {
            do {
                let files: [ChangesFileRow]
                switch source {
                case .workspace(let address):
                    files = try await query.workspaceChanges(address).files.map { .init(path: $0.path, lines: $0.lines) }
                case .turn(let turn):
                    let key = window.deck.transcriptKey(for: turn.address, in: window.store.projection)
                    files = try await query.sessionTurnChanges(session: key.sessionId, task: key.task, machine: key.machineId,
                                                               before: turn.before, after: turn.after)
                        .map { .init(path: $0.path, lines: $0.lines) }
                }
                try Task.checkCancellation()
                if !files.contains(where: { $0.path == companion.diff.path }) {
                    companion.diff = .init(path: files.first?.path)
                }
                changes = .available(files)
            } catch {
                if !Task.isCancelled { changes = changes.failed(FailureText(error)) }
            }
        }
    }

    private func toolbar(_ paths: [ChangesFileRow]) -> some View {
        HStack(spacing: Spacing.sm) {
            DropdownMenu(companion.diff.path ?? "Choose a file", truncates: true) {
                ForEach(paths) { file in
                    Button(file.path + (file.lines.map { "  +\($0.added) −\($0.removed)" } ?? "")) {
                        companion.diff = .init(path: file.path)
                    }
                }
            }
            .help("Previous or next file (k / j)")
            if let counts = paths.first(where: { $0.path == companion.diff.path })?.lines {
                MetaLine([.init("+\(counts.added) −\(counts.removed)")])
            }
            Spacer(minLength: 0)
            Button(companion.diff.whole ? "Back to diff" : "Whole file") { companion.diff.whole.toggle() }
                .disabled(selectedPatch.value == nil)
            RexIconButton("arrow.clockwise", "Refresh changes") { attempt += 1 }
        }
        .buttonStyle(LoopflowButtonStyle(.quiet))
    }

    private var preview: some View {
        ReadingView(selectedPatch, loading: "Reading diff…", unavailable: "Diff unavailable",
                    retry: { attempt += 1 }) { value in
            if companion.diff.whole {
                let file = value.source(at: companion.diff.row)
                WorkSourceView(line: file.line, generation: attempt) { maxBytes in
                    switch source {
                    case .workspace(let address):
                        return try await query.workspaceFile(address, path: file.path, at: file.revision, maxBytes: maxBytes)
                    case .turn(let turn):
                        let key = window.deck.transcriptKey(for: turn.address, in: window.store.projection)
                        return try await query.sessionTurnFile(session: key.sessionId, task: key.task, machine: key.machineId,
                                                               before: turn.before, after: turn.after, side: file.side,
                                                               path: file.path, maxBytes: maxBytes)
                    }
                }
                .id(file.path).id(file.revision)
            } else if value.binary || value.file?.status == .binary {
                StateView("Binary file")
            } else {
                if value.truncated { InlineCallout.diffTruncation }
                if value.rows.isEmpty {
                    StateView("No text changes")
                } else {
                    let comments = self.comments
                    DiffSurface(rows: value.rows, maximum: value.maximum, cursor: companion.diff.row,
                                selected: comments.map { value.selected(by: $0) } ?? []) { index in
                        navigating = true
                        companion.diff.row = index
                        if let comments {
                            value.anchor(at: index)?.select(in: comments, extend: NSEvent.modifierFlags.contains(.shift))
                        }
                    }
                    .focusable()
                    .focusEffectDisabled()
                    .focused($navigating)
                    .onChange(of: focused, initial: true) { _, value in navigating = value }
                    .help(comments == nil ? "Previous or next hunk (p / n)" : "Previous or next hunk (p / n). Shift-click to extend a note.")
                    if let comments, let selection = comments.selection, value.contains(selection), let file = value.file {
                        @Bindable var comments = comments
                        HStack {
                            InputField("Note on \(selection.range)", text: $comments.draft)
                            Button("Pin note") { comments.pin(in: file) }
                                .disabled(comments.draft.allSatisfy(\.isWhitespace))
                            RexIconButton("xmark", "Cancel note") { comments.selection = nil }
                        }
                        .buttonStyle(LoopflowButtonStyle())
                    }
                }
            }
        }
    }

    private func load(_ path: String) async {
        if patch.value?.path != path { patch = .loading }
        do {
            let value: CompanionPatch
            switch source {
            case .workspace(let address):
                let diff = try await query.workspaceDiff(address, path: path)
                value = await Task.detached {
                    CompanionPatch(patch: diff.patch, binary: diff.binary, truncated: diff.truncated,
                                   before: diff.baseCommit, afterRevision: diff.headCommit, path: path)
                }.value
            case .turn(let turn):
                let key = window.deck.transcriptKey(for: turn.address, in: window.store.projection)
                let diff = try await query.sessionTurnPatch(session: key.sessionId, task: key.task, machine: key.machineId,
                                                            before: turn.before, after: turn.after, path: path)
                value = await Task.detached {
                    CompanionPatch(patch: diff.patch, binary: diff.binary, truncated: diff.truncated,
                                   before: turn.before, afterRevision: turn.after, path: path)
                }.value
            }
            guard !Task.isCancelled, companion.diff.path == path else { return }
            if let comments {
                comments.reconcile(path: value.file?.oldPath ?? path, revision: value.before, file: value.file)
                comments.reconcile(path: path, revision: value.after, file: value.file)
            }
            patch = .available(value)
        } catch {
            if !Task.isCancelled, companion.diff.path == path { patch = patch.failed(FailureText(error)) }
        }
    }
}
