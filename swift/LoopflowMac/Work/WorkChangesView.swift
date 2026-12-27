import AppKit
import Loopflow
import LoopflowDesign
import SwiftUI

struct DiffPosition {
    var path: String?
    var row: Int?
    var whole = false

    mutating func moveFile(_ offset: Int, in files: [TaskChangedFile]) {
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
    let snapshot: TaskDiffSnapshot
    let file: ReviewFile?
    let rows: [DiffSurface.Row]
    let hunks: [Int]
    let maximum: Int

    init(_ snapshot: TaskDiffSnapshot) {
        self.snapshot = snapshot
        let file = ReviewDiff.parse(snapshot.patch).files.first
        self.file = file
        let rows = (file?.rows ?? []).map { row -> DiffSurface.Row in
            switch row.content {
            case .hunk(let header): .init(old: nil, new: nil, text: header)
            case .line(let line, let segments): .init(line, segments: segments)
            }
        }
        self.rows = rows
        hunks = rows.indices.filter { rows[$0].isHunk }
        maximum = rows.reduce(0) { max($0, $1.old ?? 0, $1.new ?? 0) }
    }

    var after: String { snapshot.headCommit ?? "working tree" }

    func source(at index: Int?) -> (path: String, line: Int?, revision: String?) {
        let row = index.flatMap { rows.indices.contains($0) ? rows[$0] : nil }
        let old = file?.status == .deleted || (row?.old != nil && row?.new == nil)
        let path = snapshot.path ?? file?.path ?? ""
        let span = row.flatMap { $0.isHunk ? ReviewDiff.hunkSpan($0.text) : nil }
        if old { return (file?.oldPath ?? path, row?.old ?? span?.old, snapshot.baseCommit) }
        return (path, row?.new ?? span?.new, snapshot.headCommit)
    }

    private func anchor(at index: Int, path: String) -> (path: String, source: ReviewSelection.Source, line: Int)? {
        let row = rows[index]
        if let line = row.new { return (path, .diff(side: .new, revision: after), line) }
        guard let line = row.old else { return nil }
        return (file?.oldPath ?? path, .diff(side: .old, revision: snapshot.baseCommit), line)
    }

    @MainActor func select(_ index: Int, path: String, comments: ReviewComments, extend: Bool) {
        guard let anchor = anchor(at: index, path: path) else { return }
        comments.select(path: anchor.path, source: anchor.source, line: anchor.line, extend: extend)
    }

    @MainActor func selected(by comments: ReviewComments, path: String) -> Set<Int> {
        let ranges = [comments.selection].compactMap { $0 } + comments.items.compactMap(\.original)
        guard !ranges.isEmpty else { return [] }
        return Set(rows.indices.filter { index in
            guard let anchor = anchor(at: index, path: path) else { return false }
            return ranges.contains {
                $0.path == anchor.path && $0.source == anchor.source && ($0.first...$0.last).contains(anchor.line)
            }
        })
    }
}

struct WorkChangesView: View {
    let window: WorkWindow
    let companion: WorkCompanionStore
    let files: WorkspaceAddress
    let work: WorkId
    let turn: ViewAddress.Turn?
    let query: RegistryQuery
    let comments: ReviewComments
    let focused: Bool
    @State private var changes: Reading<TaskChangesSnapshot> = .loading
    @State private var patch: Reading<CompanionPatch> = .loading
    @State private var attempt = 0
    @FocusState private var navigating: Bool

    private var selectedPatch: Reading<CompanionPatch> {
        if let value = patch.value, value.snapshot.path != companion.diff.path { return .loading }
        return patch
    }

    var body: some View {
        let live = window.store.isLive(files.machine)
        let listing = live ? changes : changes.failed(window.store.machineFreshness(files.machine))
        VStack(alignment: .leading, spacing: Spacing.sm) {
            if let turn {
                HStack {
                    MetaLine([.init("\(turn.before.prefix(8)) → \(turn.after.prefix(8))")])
                    Button("Work changes") {
                        window.navigate(to: .init(place: window.canvas, target: .changes(machineId: files.machine)))
                    }.buttonStyle(LoopflowButtonStyle(.quiet))
                }
            }
            ReadingView(listing, loading: "Reading changes…", unavailable: "Changes unavailable",
                        retry: { attempt += 1 }) { snapshot in
                if snapshot.files.isEmpty { StateView("No changes") { Button("Refresh") { attempt += 1 } } }
                else {
                    toolbar(snapshot.files)
                    if let path = companion.diff.path {
                        preview(path)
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
        .onChange(of: live) { _, live in
            if live { attempt += 1 }
        }
        .task(id: attempt) {
            do {
                let value = try await query.workChanges(work: work, base: turn?.before ?? "parent",
                                                        head: turn?.after, machine: files.machine)
                try Task.checkCancellation()
                if !value.files.contains(where: { $0.path == companion.diff.path }) {
                    companion.diff = .init(path: value.files.first?.path)
                }
                changes = .available(value)
            } catch {
                if !Task.isCancelled { changes = changes.failed(error.localizedDescription) }
            }
        }
    }

    private func toolbar(_ paths: [TaskChangedFile]) -> some View {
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

    @ViewBuilder private func preview(_ path: String) -> some View {
        ReadingView(selectedPatch, loading: "Reading diff…", unavailable: "Diff unavailable",
                    retry: { attempt += 1 }) { value in
            if companion.diff.whole {
                let source = value.source(at: companion.diff.row)
                WorkSourceView(files: files, query: query, path: source.path, line: source.line, revision: source.revision,
                               generation: attempt)
                    .id(source.path).id(source.revision)
            } else {
                if value.snapshot.truncated { InlineCallout("The patch is truncated.") }
                if value.snapshot.binary || value.file?.status == .binary { StateView("Binary file") }
                else if value.rows.isEmpty { StateView("No text changes") }
                else {
                    DiffSurface(rows: value.rows, maximum: value.maximum, cursor: companion.diff.row,
                                selected: value.selected(by: comments, path: path)) { index in
                        navigating = true
                        companion.diff.row = index
                        value.select(index, path: path, comments: comments, extend: NSEvent.modifierFlags.contains(.shift))
                    }
                    .focusable()
                    .focusEffectDisabled()
                    .focused($navigating)
                    .onChange(of: focused, initial: true) { _, value in navigating = value }
                    .help("Previous or next hunk (p / n). Shift-click to extend a note.")
                    if let selection = comments.selection, let file = value.file,
                       selection.path == path || selection.path == file.oldPath,
                       selection.source.revision == value.after || selection.source.revision == value.snapshot.baseCommit {
                        @Bindable var comments = comments
                        HStack {
                            InputField("Note on \(selection.range)", text: $comments.draft)
                            Button("Pin note") { comments.add(anchor: selection.excerpt(in: file)) }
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
            let snapshot = try await query.workDiff(work: work, path: path, base: turn?.before ?? "parent",
                                                    head: turn?.after, machine: files.machine)
            let value = await Task.detached { CompanionPatch(snapshot) }.value
            guard !Task.isCancelled, companion.diff.path == path else { return }
            comments.reconcile(path: value.file?.oldPath ?? path, revision: snapshot.baseCommit, file: value.file)
            comments.reconcile(path: path, revision: value.after, file: value.file)
            patch = .available(value)
        } catch {
            if !Task.isCancelled, companion.diff.path == path { patch = patch.failed(error.localizedDescription) }
        }
    }
}
