import LoopflowDesign
import SwiftUI

public struct FollowUpSubmission: Sendable {
    public let id: String
    public let parent: WorkId
    public let write: ServedWrite
    let follows: WorkFollows

    init?(item: ReviewLanding, kind: FollowUpKind, note: String, id: String) {
        let note = note.trimmingCharacters(in: .whitespacesAndNewlines)
        let row = item.row
        let title: String?
        let request: String
        switch kind {
        case .followUp:
            guard !note.isEmpty else { return nil }
            // Work creation derives the title from the first line of the brief.
            title = nil
            request = "\(note)\n\nFollow up on #\(row.number) (\(row.url))."
        case .revert:
            title = "Revert #\(row.number) — \(row.title)"
            let commit = item.mergeCommit.map { "Merge commit \($0)." }
                ?? "Look up the merge commit on the pull request."
            request = [
                "Open a pull request to revert #\(row.number) (\(row.url)).",
                commit,
                "Run the usual checks and leave the pull request open for review.",
                note.isEmpty ? nil : "\nReason for the revert\n\(note)",
            ].compactMap { $0 }.joined(separator: "\n")
        }
        self.id = id
        parent = row.parentId ?? row.repositoryId
        follows = WorkFollows(workId: row.workId, kind: kind)
        write = .workCreate(creationID: id, parent: parent, title: title,
                            request: request, flow: nil, session: nil, run: kind == .revert, follows: follows)
    }
}

extension FollowUp {
    public init(submission: FollowUpSubmission, task: TaskCreateReceipt.CreatedTask) {
        follows = submission.follows.workId
        workId = WorkId(task.id)
        title = task.title
        kind = submission.follows.kind
        pullRequest = nil
    }

    var label: String {
        switch kind {
        case .followUp: "Follow-up filed"
        case .revert:
            if let pr = pullRequest, pr.phase == .merged {
                "Reverted by #\(pr.number)"
            } else {
                "Revert opened"
            }
        }
    }
}

public struct LandedDetail: View {
    private let item: ReviewLanding
    private let proof: () async throws -> WorkProof
    private let open: (WorkId) -> Void
    private let file: (FollowUpSubmission) async throws -> Void
    @State private var action: FollowUpKind?
    @Environment(\.palette) private var palette

    public init(item: ReviewLanding, proof: @escaping () async throws -> WorkProof,
                open: @escaping (WorkId) -> Void, file: @escaping (FollowUpSubmission) async throws -> Void) {
        self.item = item
        self.proof = proof
        self.open = open
        self.file = file
    }

    public var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Spacing.md) {
                header
                if let summary = item.row.body ?? item.row.brief {
                    MarkdownBlocks(source: summary)
                        .environment(\.openURL, OpenURLAction { url in
                            Self.isWebURL(url) ? .systemAction : .discarded
                        })
                }
                ProofOfWorkStrip(revision: item.proofMachine, read: proof)
                    .id(item.proofMachine)
                ForEach(item.followUps, id: \.workId) { link in
                    Button { open(link.workId) } label: {
                        Label("\(link.label) · \(link.title)", systemImage: "arrow.right")
                    }
                    .buttonStyle(LoopflowButtonStyle(.quiet))
                    .help(link.title)
                }
                if let action {
                    FollowUpForm(item: item, kind: action, file: file, close: { self.action = nil })
                } else {
                    HStack(spacing: Spacing.sm) {
                        Button("File follow-up") { action = .followUp }
                            .buttonStyle(LoopflowButtonStyle())
                        Button("Revert…") { action = .revert }
                            .buttonStyle(LoopflowButtonStyle(.quiet))
                    }
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(Spacing.sm)
        }
    }

    static func isWebURL(_ url: URL) -> Bool {
        guard let scheme = url.scheme?.lowercased(), let host = url.host, !host.isEmpty else { return false }
        return scheme == "https" || scheme == "http"
    }

    private var header: some View {
        let facts = ["#\(item.row.number)", item.time, item.parent].compactMap { $0 }
        let metadata = MetaLine(facts.map { .init($0) })
        return VStack(alignment: .leading, spacing: Spacing.xs) {
            Text(verbatim: item.row.title).font(Typography.textStrong).foregroundStyle(palette.text)
            if let url = URL(string: item.row.url), Self.isWebURL(url) {
                Link(destination: url) {
                    HStack(spacing: Spacing.xs) {
                        metadata
                        Image(systemName: "arrow.up.right").metadataStyle(palette)
                    }
                }
                .buttonStyle(.plain)
                .help("Open pull request #\(item.row.number)")
            } else {
                metadata
            }
        }
    }
}

private struct FollowUpForm: View {
    let item: ReviewLanding
    let kind: FollowUpKind
    let file: (FollowUpSubmission) async throws -> Void
    let close: () -> Void

    @State private var note = ""
    @State private var retry: FollowUpSubmission?
    @State private var submitting = false
    @State private var failure: String?
    @FocusState private var focused: Bool

    var body: some View {
        let reverting = kind == .revert
        let emptyNote = note.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        VStack(alignment: .leading, spacing: Spacing.sm) {
            if reverting {
                Text("Start a Run to open a PR reverting #\(item.row.number)? The PR goes through normal checks before merge.")
                    .font(Typography.text)
                    .fixedSize(horizontal: false, vertical: true)
            }
            InputField(reverting ? "Reason (optional)" : "What needs following up?", text: $note, focus: $focused)
            if let failure {
                InlineCallout("Could not confirm creation", detail: failure)
            }
            HStack(spacing: Spacing.sm) {
                Button(reverting ? "Open revert PR" : "File Work") {
                    submit()
                }
                .buttonStyle(LoopflowButtonStyle(reverting ? .destructive : .neutral))
                .disabled(!reverting && emptyNote)
                Button("Cancel", action: close).buttonStyle(LoopflowButtonStyle(.quiet))
            }
        }
        .disabled(submitting)
        .onAppear { focused = true }
        .onChange(of: note) {
            failure = nil
            retry = nil
        }
    }

    private func submit() {
        // Reuse the entire request after a lost reply, even if the Machine
        // supplying the merge commit changed while the form was open.
        guard let submission = retry ?? FollowUpSubmission(item: item, kind: kind, note: note, id: UUID().uuidString) else { return }
        submitting = true
        Task {
            defer { submitting = false }
            do {
                try await file(submission)
                close()
            } catch {
                retry = submission
                failure = error.localizedDescription
            }
        }
    }
}
