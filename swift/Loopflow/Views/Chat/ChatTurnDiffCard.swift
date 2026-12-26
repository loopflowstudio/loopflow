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
    let model: SessionChatModel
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
                        .background(palette.codeWell, in: RoundedRectangle(cornerRadius: CornerRadius.row))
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
            if patch.snapshot.truncated { Text("Patch preview is truncated").foregroundStyle(palette.warning) }
            if patch.diff.files.isEmpty {
                Text(patch.snapshot.binary ? "Binary changes" : "No text patch available")
            }
            ForEach(patch.diff.files.prefix(fileLimit), id: \.path) { file in
                ChatTurnDiffFile(file: file, before: patch.snapshot.baseCommit, after: patch.snapshot.headCommit,
                                 comments: comments, sent: model.sentLineNotes, canNote: canNote)
            }
            if patch.diff.files.count > fileLimit {
                Button("Show more files") { fileLimit += 12 }.buttonStyle(LoopflowButtonStyle())
            }
        } else if let reason = patch.failure {
            Text(verbatim: reason)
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
            patch = patch.failed(error.localizedDescription)
        }
    }
}

private struct ChatTurnDiffFile: View {
    let file: ReviewFile
    let before: String
    let after: String?
    let comments: ReviewComments?
    let sent: [(ReviewComment, Date)]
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
                let rows = file.turnDiffRows
                ForEach(rows.prefix(rowLimit)) { row in
                    switch row.content {
                    case .hunk(let header):
                        Text(verbatim: header)
                            .font(Typography.mono)
                            .padding(.vertical, Spacing.xxs)
                    case .line(let line, let segments):
                        diffLine(line, segments: segments)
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
            TextField("Note for your next message", text: $comments.draft, axis: .vertical)
                .font(Typography.text)
            HStack {
                Button("Pin note") { comments.add(anchor: selection.excerpt(in: file)) }
                    .disabled(comments.draft.allSatisfy(\.isWhitespace))
                Button("Cancel") { comments.selection = nil }
            }
            .buttonStyle(LoopflowButtonStyle())
        }
    }

    @ViewBuilder private func diffLine(_ line: ReviewLine, segments: [ReviewSegment]?) -> some View {
        let side: ReviewSelection.Side = line.kind == .removed ? .old : .new
        let number = side == .old ? line.old : line.new
        let path = side == .old ? file.oldPath ?? file.path : file.path
        let revision = side == .old ? before : after
        let source = revision.map { ReviewSelection.Source.diff(side: side, revision: $0) }
        let selection = comments?.selection
        let pending = comments?.items ?? []
        let matches: (ReviewSelection) -> Bool = { $0.path == path && $0.source == source }
        let ranges = ([selection].compactMap { $0 } + pending.compactMap(\.original)
                      + sent.compactMap { $0.0.original }).filter(matches)
        let selected = number.map { n in ranges.contains { ($0.first...$0.last).contains(n) } } ?? false
        let row = lineLabel(line, segments: segments, selected: selected)

        if canNote, let comments, let source, let number {
            Button {
                comments.select(path: path, source: source, line: number, extend: extendsDiffSelection())
            } label: { row }
                .buttonStyle(.plain)
                .contextMenu {
                    if let selection, matches(selection) {
                        Button("Extend range to line \(number)") {
                            comments.select(path: path, source: source, line: number, extend: true)
                        }
                    }
                }
            if let selection, matches(selection), selection.last == number {
                noteEditor(selection, comments: comments).padding(Spacing.sm)
            }
        } else {
            row
        }
        if let number {
            ForEach(pending.filter { note in
                note.original.map { matches($0) && $0.last == number } == true
            }) { note in
                VStack(alignment: .leading, spacing: Spacing.xxs) {
                    noteText(note, status: "Goes with your next message")
                    Button("Remove note") { comments?.items.removeAll { $0.id == note.id } }
                        .buttonStyle(LoopflowButtonStyle())
                }
                .padding(Spacing.sm)
            }
            ForEach(sent.filter { note, _ in
                note.original.map { matches($0) && $0.last == number } == true
            }, id: \.0.id) { note, date in
                noteText(note, status: "Sent \(date.formatted(date: .omitted, time: .shortened))")
                    .padding(Spacing.sm)
            }
        }
    }

    private func lineLabel(_ line: ReviewLine, segments: [ReviewSegment]?, selected: Bool) -> some View {
        let tone: ThemeTone? = switch line.kind {
        case .added: palette.successTone
        case .removed: palette.failureTone
        case .context: nil
        }
        return HStack(alignment: .firstTextBaseline, spacing: Spacing.xs) {
            Text(verbatim: line.old.map(String.init) ?? "").frame(minWidth: 28, alignment: .trailing)
            Text(verbatim: line.new.map(String.init) ?? "").frame(minWidth: 28, alignment: .trailing)
            Text(verbatim: line.kind == .added ? "+" : line.kind == .removed ? "−" : " ")
                .accessibilityHidden(true)
            Text(colored(line, segments: segments, tone: tone))
                .foregroundStyle(palette.text)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .font(Typography.mono)
        .foregroundStyle(tone?.ink ?? palette.textSecondary)
        .padding(.vertical, Spacing.xxs)
        .background(selected ? palette.keyboardFocus.opacity(PaletteDefinition.selectedLineOpacity) : (tone?.fill ?? .clear),
                    in: RoundedRectangle(cornerRadius: CornerRadius.row))
        .contentShape(Rectangle())
    }

    private func colored(_ line: ReviewLine, segments: [ReviewSegment]?, tone: ThemeTone?) -> AttributedString {
        if let cut = line.cut { return AttributedString(cut.shown + " …") }
        guard let segments, let tone else { return AttributedString(line.text.isEmpty ? " " : line.text) }
        var text = AttributedString()
        for segment in segments {
            var part = AttributedString(segment.text)
            if segment.changed {
                part.backgroundColor = tone.ink.opacity(0.18)
                part.foregroundColor = tone.ink
            }
            text.append(part)
        }
        return text
    }
}

extension ReviewFile {
    struct TurnDiffRow: Identifiable {
        enum Content {
            case hunk(String)
            case line(ReviewLine, [ReviewSegment]?)
        }
        let id: String
        let content: Content
    }

    var turnDiffRows: [TurnDiffRow] {
        func row(_ line: ReviewLine, _ segments: [ReviewSegment]? = nil) -> TurnDiffRow {
            TurnDiffRow(id: line.id(in: path), content: .line(line, segments))
        }
        return blocks.flatMap { block in
            switch block {
            case .hunk(let header): [TurnDiffRow(id: block.id(in: path), content: .hunk(header))]
            case .context(let line): [row(line)]
            case .moved(let move): move.lines.map { row($0) }
            case .change(let change):
                change.pairs.compactMap { pair in pair.removed.map { row($0, pair.removedSegments) } }
                    + change.pairs.compactMap { pair in pair.added.map { row($0, pair.addedSegments) } }
            }
        }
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
