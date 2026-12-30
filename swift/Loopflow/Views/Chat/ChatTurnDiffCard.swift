import LoopflowDesign
import SwiftUI

public extension EnvironmentValues {
    @Entry var extendsDiffSelection: @MainActor @Sendable () -> Bool = { false }
}

struct ChatTurnDiffCard: View {
    typealias ReadPatch = (String, String) async throws -> TaskDiffSnapshot
    typealias Fork = SessionChatActions.ForkTurn

    let interval: SessionTurnDiff
    var openChanges: ((String, String) -> Void)? = nil
    let read: ReadPatch?
    let fork: Fork?
    let comments: ReviewComments?
    let canNote: Bool
    let willToggleDisclosure: (Bool) -> Void

    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density
    @State private var expanded = false
    @State private var patch = Reading<(snapshot: TaskDiffSnapshot, diff: ReviewDiff)>.loading
    @State private var fileLimit = 12
    @State private var forking = false
    @State private var forked: TurnFork?
    @State private var forkFailure: String?

    static func summary(_ interval: SessionTurnDiff) -> String {
        if let reason = interval.missedReason { return "Snapshot skipped: \(reason)" }
        let files = interval.files == 1 ? "1 file" : "\(interval.files) files"
        return "Checkout changes observed between snapshots · \(files) · +\(interval.added) −\(interval.removed)"
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.sm) {
            if interval.missedReason == nil, read != nil, interval.beforeOID != nil, interval.afterOID != nil {
                Button {
                    willToggleDisclosure(expanded)
                    expanded.toggle()
                } label: {
                    HStack(alignment: .firstTextBaseline, spacing: 0) {
                        Image(systemName: expanded ? "chevron.down" : "chevron.right")
                            .font(Typography.meta)
                            .foregroundStyle(palette.textTertiary)
                            .frame(width: density.textInset, alignment: .leading)
                            .accessibilityHidden(true)
                        heading
                    }
                    .frame(maxWidth: .infinity, minHeight: HitTarget.control, alignment: .leading)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityValue(expanded ? "Expanded" : "Collapsed")
                if expanded {
                    VStack(alignment: .leading, spacing: Spacing.sm) { content }
                        .padding(Spacing.sm)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .codeWell()
                        .padding(.leading, density.textInset)
                }
            } else {
                heading.padding(.leading, density.textInset)
            }
        }
        .padding(.top, Spacing.sm)
        .task(id: expanded) {
            if expanded, patch.isLoading { await load() }
        }
    }

    private var heading: some View {
        Text(verbatim: Self.summary(interval))
            .font(Typography.meta)
            .foregroundStyle(palette.textSecondary)
            .fixedSize(horizontal: false, vertical: true)
    }

    @ViewBuilder private var content: some View {
        if let openChanges, let before = interval.beforeOID, let after = interval.afterOID {
            Button("Open in Changes") { openChanges(before, after) }.buttonStyle(LoopflowButtonStyle())
        }
        if let patch = patch.value {
            if patch.snapshot.truncated { InlineCallout.diffTruncation }
            if patch.diff.files.isEmpty {
                Text(patch.snapshot.binary ? "Binary changes" : "No text patch available")
            }
            ForEach(patch.diff.files.prefix(fileLimit), id: \.path) { file in
                ChatTurnDiffFile(file: file, before: patch.snapshot.baseCommit, after: patch.snapshot.headCommit,
                                 comments: comments, canNote: canNote)
            }
            if patch.diff.files.count > fileLimit {
                Button("Show more files") { fileLimit += 12 }.buttonStyle(LoopflowButtonStyle())
            }
        } else if let reason = patch.failure {
            if let sentence = reason.sentence { Text(verbatim: sentence).font(Typography.meta) }
            if let machine = reason.machine {
                Text(verbatim: machine).font(Typography.mono).textSelection(.enabled)
            }
            Button("Retry patch") { Task { await load() } }.buttonStyle(LoopflowButtonStyle())
        } else {
            ProgressView("Loading patch…").controlSize(.small)
        }
        if let fork, let after = interval.afterOID {
            HStack(spacing: Spacing.sm) {
                Button("Fork") { Task { await forkTurn(fork, after) } }
                    .buttonStyle(LoopflowButtonStyle())
                    .disabled(forking)
                if let forked {
                    ForkOutcomeRow(forked: forked)
                } else if let forkFailure {
                    Text(verbatim: forkFailure).font(Typography.meta).foregroundStyle(palette.textSecondary)
                }
            }
        }
    }

    private func forkTurn(_ fork: Fork, _ after: String) async {
        forking = true
        defer { forking = false }
        do {
            forked = try await fork(after)
            forkFailure = nil
        } catch {
            forkFailure = error.localizedDescription
        }
    }

    private func load() async {
        guard let read, let before = interval.beforeOID, let after = interval.afterOID else { return }
        do {
            let snapshot = try await read(before, after)
            let diff = await Task.detached { ReviewDiff.parse(snapshot.patch) }.value
            try Task.checkCancellation()
            patch = .available((snapshot, diff))
        } catch is CancellationError {
        } catch {
            guard !Task.isCancelled else { return }
            patch = patch.failed(FailureText(error))
        }
    }
}

struct ChatTurnDiffFile: View {
    let file: ReviewFile
    let before: String
    let after: String?
    let comments: ReviewComments?
    let canNote: Bool

    @Environment(\.palette) private var palette
    @Environment(\.extendsDiffSelection) private var extendsDiffSelection
    @State private var rowLimit = 200

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            Text(verbatim: file.path)
                .font(Typography.textStrong)
                .foregroundStyle(palette.text)
                .accessibilityAddTraits(.isHeader)
            if file.blocks.isEmpty { Text(file.status == .binary ? "Binary file" : "No text hunks") }
            VStack(alignment: .leading, spacing: 0) {
                let rows = file.rows
                let sent = comments?.sent ?? []
                let ranges = (comments?.noteRanges ?? []) + sent.compactMap { $0.note.original }
                ForEach(rows.prefix(rowLimit).indices, id: \.self) { index in
                    let row = rows[index]
                    if row.isHunk {
                        Text(verbatim: row.text)
                            .font(Typography.mono)
                            .padding(.vertical, Spacing.xxs)
                    } else {
                        diffLine(row, ranges: ranges, sent: sent)
                    }
                }
                if rows.count > rowLimit {
                    Button("Show more lines") { rowLimit += 200 }.buttonStyle(LoopflowButtonStyle())
                }
            }
        }
        .font(Typography.meta)
        .foregroundStyle(palette.textSecondary)
    }

    private func noteText(_ note: ReviewComment, status: String) -> some View {
        VStack(alignment: .leading, spacing: Spacing.xxs) {
            if let selection = note.original {
                Text(verbatim: "\(selection.path):\(selection.range)").font(Typography.mono)
            }
            Text(verbatim: note.text).foregroundStyle(palette.text).textSelection(.enabled)
            Text(verbatim: status)
        }
    }

    private func noteEditor(_ selection: ReviewSelection, comments: ReviewComments) -> some View {
        @Bindable var comments = comments
        return VStack(alignment: .leading, spacing: Spacing.xs) {
            Text(verbatim: "\(selection.path):\(selection.range)").font(Typography.mono)
            InputField("Note for your next message", text: $comments.draft, lines: .growing(1...6))
                .prose()
            HStack {
                Button("Pin note") { comments.pin(in: file) }
                    .disabled(comments.draft.allSatisfy(\.isWhitespace))
                Button("Cancel") { comments.selection = nil }
            }
            .buttonStyle(LoopflowButtonStyle())
        }
    }

    @ViewBuilder private func diffLine(_ line: DiffSurface.Row, ranges: [ReviewSelection],
                                       sent: [ReviewDelivery.SentNote]) -> some View {
        let anchor = DiffLineAnchor(line, path: file.path, oldPath: file.oldPath, before: before, after: after)
        let row = lineLabel(line, selected: anchor?.isCovered(by: ranges) == true)

        if canNote, let comments, let anchor {
            Button {
                anchor.select(in: comments, extend: extendsDiffSelection())
            } label: { row }
                .buttonStyle(.plain)
                .contextMenu {
                    if let selection = comments.selection, anchor.matches(selection) {
                        Button("Extend range to line \(anchor.number)") {
                            anchor.select(in: comments, extend: true)
                        }
                    }
                }
            if let selection = comments.selection, anchor.ends(selection) {
                noteEditor(selection, comments: comments).padding(Spacing.sm)
            }
        } else {
            row
        }
        if let anchor {
            let pending = comments?.items ?? []
            ForEach(pending.filter { $0.original.map(anchor.ends) == true }) { note in
                VStack(alignment: .leading, spacing: Spacing.xxs) {
                    noteText(note, status: "Goes with your next message")
                    Button("Remove note") { comments?.items.removeAll { $0.id == note.id } }
                        .buttonStyle(LoopflowButtonStyle())
                }
                .padding(Spacing.sm)
            }
            ForEach(sent.filter { $0.note.original.map(anchor.ends) == true }, id: \.note.id) { note, route, date in
                let verb = route == .terminal ? "Inserted" : "Sent"
                noteText(note, status: "\(verb) \(date.formatted(date: .omitted, time: .shortened))")
                    .padding(Spacing.sm)
            }
        }
    }

    private func cut(_ line: DiffSurface.Row) -> DiffSurface.Row {
        let text = line.text
        let limit = text.utf16.prefix(1_000).endIndex
        guard limit != text.endIndex else { return line }
        let end = text.rangeOfComposedCharacterSequence(at: limit).lowerBound
        return .init(old: line.old, new: line.new, text: text[..<end] + " …")
    }

    private func lineLabel(_ line: DiffSurface.Row, selected: Bool) -> some View {
        let paint = palette.diffLine(cut(line), selected: selected)
        return HStack(alignment: .firstTextBaseline, spacing: Spacing.xs) {
            Text(verbatim: line.old.map(String.init) ?? "").frame(minWidth: 28, alignment: .trailing)
            Text(verbatim: line.new.map(String.init) ?? "").frame(minWidth: 28, alignment: .trailing)
            Text(verbatim: paint.marker)
                .accessibilityHidden(true)
            HighlightedText(paint.code)
                .foregroundStyle(palette.text)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .font(Typography.mono)
        .foregroundStyle(paint.gutter)
        .padding(.vertical, Spacing.xxs)
        .background(paint.fill, in: RoundedRectangle(cornerRadius: CornerRadius.row))
        .contentShape(Rectangle())
    }
}

struct ForkOutcomeRow: View {
    let forked: TurnFork
    @Environment(\.palette) private var palette
    @Environment(\.openURL) private var openURL

    var body: some View {
        Button("Forked into \(forked.identifier)") {
            if let url = URL(string: forked.url) { openURL(url) }
        }
        .buttonStyle(.plain)
        .font(Typography.meta)
        .foregroundStyle(palette.accentInk)
    }
}
