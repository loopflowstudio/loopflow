import SwiftUI

struct ChatTurnDiffCard: View {
    typealias ReadPatch = (String, String) async throws -> TaskDiffSnapshot
    typealias Fork = SessionChatActions.ForkTurn

    let interval: SessionTurnDiff
    let read: ReadPatch?
    let fork: Fork?
    let comments: ReviewComments?
    let model: SessionChatModel
    let canNote: Bool
    let willToggleDisclosure: (Bool) -> Void
    var openChanges: ((String, String) -> Void)? = nil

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
            if interval.missedReason == nil, read != nil, let before = interval.beforeOID, let after = interval.afterOID {
                HStack(spacing: Spacing.xs) {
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
                    if let openChanges {
                        Button("Open in Changes") { openChanges(before, after) }
                            .buttonStyle(LoopflowButtonStyle(.quiet))
                            .fixedSize()
                    }
                }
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
        if let patch = patch.value {
            if patch.snapshot.truncated { Text("Patch preview is truncated").foregroundStyle(palette.warning) }
            if patch.diff.files.isEmpty {
                Text(patch.snapshot.binary ? "Binary changes" : "No text patch available")
            }
            ForEach(patch.diff.files.prefix(fileLimit), id: \.path) { file in
                ReviewFileView(file: file, before: patch.snapshot.baseCommit, after: patch.snapshot.headCommit,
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
