import AppKit
import Loopflow
import LoopflowDesign
import SwiftUI

struct DiffPosition {
    var path: String?
    var row: Int?
    var whole = false

    mutating func moveFile(_ offset: Int, in files: [WorkspaceChangedFile]) {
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
    let snapshot: WorkspaceDiffSnapshot
    let file: ReviewFile?
    let rows: [DiffSurface.Row]
    let hunks: [Int]
    let maximum: Int

    init(_ snapshot: WorkspaceDiffSnapshot) {
        self.snapshot = snapshot
        let file = ReviewDiff.parse(snapshot.patch).files.first
        self.file = file
        let rows = file?.rows ?? []
        self.rows = rows
        hunks = rows.indices.filter { rows[$0].isHunk }
        maximum = rows.reduce(0) { max($0, $1.old ?? 0, $1.new ?? 0) }
    }

    private var path: String { snapshot.path ?? file?.path ?? "" }
    var after: String { snapshot.headCommit ?? "working tree" }

    func source(at index: Int?) -> (path: String, line: Int?, revision: String?) {
        let row = index.flatMap { rows.indices.contains($0) ? rows[$0] : nil }
        let old = file?.status == .deleted || (row?.old != nil && row?.new == nil)
        let span = row.flatMap { $0.isHunk ? ReviewDiff.hunkSpan($0.text) : nil }
        if old { return (file?.oldPath ?? path, row?.old ?? span?.old, snapshot.baseCommit) }
        return (path, row?.new ?? span?.new, snapshot.headCommit)
    }

    func anchor(at index: Int) -> DiffLineAnchor? {
        DiffLineAnchor(rows[index], path: path, oldPath: file?.oldPath, before: snapshot.baseCommit, after: after)
    }

    func contains(_ range: ReviewSelection) -> Bool {
        switch range.side {
        case .new: range.path == path && range.revision == after
        case .old: range.path == (file?.oldPath ?? path) && range.revision == snapshot.baseCommit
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
    let files: WorkspaceAddress
    let comments: ReviewComments?
    let turn: ViewAddress.Turn?
    let focused: Bool
    private var query: RegistryQuery { window.deck.query }
    @State private var changes: Reading<WorkspaceChangesSnapshot> = .loading
    @State private var patch: Reading<CompanionPatch> = .loading
    @State private var attempt = 0
    @FocusState private var navigating: Bool

    private var selectedPatch: Reading<CompanionPatch> {
        if let value = patch.value, value.snapshot.path != companion.diff.path { return .loading }
        return patch
    }

    var body: some View {
        let failure = window.store.machineUnavailability(files.machine)
        let listing = failure.map(changes.failed) ?? changes
        VStack(alignment: .leading, spacing: Spacing.sm) {
            if let turn {
                HStack {
                    MetaLine([.init("\(turn.before.prefix(8)) → \(turn.after.prefix(8))")])
                    Button("Workspace changes") {
                        window.navigate(to: .init(place: window.canvas, target: .changes(checkout: files)))
                    }.buttonStyle(LoopflowButtonStyle(.quiet))
                }
            }
            ReadingView(listing, loading: "Reading changes…", unavailable: "Changes unavailable",
                        retry: { attempt += 1 }) { snapshot in
                if snapshot.files.isEmpty { StateView("No changes") { Button("Refresh") { attempt += 1 } } }
                else {
                    toolbar(snapshot.files)
                    if let path = companion.diff.path {
                        preview()
                            .task(id: attempt) { await load(path) }
                            .id(path)
                    }
                }
            }
        }
        .padding(Spacing.md)
        .onKeyPress(phases: [.down, .repeat]) { key in
            guard key.modifiers.isEmpty, navigating, let files = changes.value?.files else { return .ignored }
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
                let value = try await query.workspaceChanges(files, base: turn?.before ?? "parent", head: turn?.after)
                try Task.checkCancellation()
                if !value.files.contains(where: { $0.path == companion.diff.path }) {
                    companion.diff = .init(path: value.files.first?.path)
                }
                changes = .available(value)
            } catch {
                if !Task.isCancelled { changes = changes.failed(FailureText(error)) }
            }
        }
    }

    private func toolbar(_ paths: [WorkspaceChangedFile]) -> some View {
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

    @ViewBuilder private func preview() -> some View {
        ReadingView(selectedPatch, loading: "Reading diff…", unavailable: "Diff unavailable",
                    retry: { attempt += 1 }) { value in
            if companion.diff.whole {
                let source = value.source(at: companion.diff.row)
                WorkSourceView(files: files, query: query, path: source.path, line: source.line, revision: source.revision,
                               generation: attempt)
                    .id(source.path).id(source.revision)
            } else if value.snapshot.binary || value.file?.status == .binary {
                StateView("Binary file")
            } else {
                if value.snapshot.truncated { InlineCallout.diffTruncation }
                if value.rows.isEmpty {
                    StateView("No text changes")
                } else {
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
        if patch.value?.snapshot.path != path { patch = .loading }
        do {
            let snapshot = try await query.workspaceDiff(files, path: path, base: turn?.before ?? "parent",
                                                          head: turn?.after)
            let value = await Task.detached { CompanionPatch(snapshot) }.value
            guard !Task.isCancelled, companion.diff.path == path else { return }
            comments?.reconcile(path: value.file?.oldPath ?? path, revision: snapshot.baseCommit, file: value.file)
            comments?.reconcile(path: path, revision: value.after, file: value.file)
            patch = .available(value)
        } catch {
            if !Task.isCancelled, companion.diff.path == path { patch = patch.failed(FailureText(error)) }
        }
    }
}
