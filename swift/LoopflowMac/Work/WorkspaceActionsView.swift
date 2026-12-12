import LoopflowDesign
import Loopflow
import SwiftUI

struct WorkspaceActionsView: View {
    let store: WorkStore
    let selection: WorkPageSelection
    @Environment(\.palette) private var palette
    @State private var pending: WorkspaceAction?
    @State private var confirmation: WorkspaceActionConfirmation?
    @State private var receipt: String?
    @State private var error: String?

    var body: some View {
        if let report = store.projection.workspace(selection) {
            let live = store.canOperateWorkspace(selection)
            let publication = HStack(spacing: Spacing.sm) {
                Button(pending == .sync ? "Syncing…" : "Sync") { perform(.sync) }
                Button(pending == .publish ? "Publishing…" : "Publish") { perform(.publish) }
                    .disabled(report.value.pullRequest?.phase == .publishing)
            }
            let delivery = HStack(spacing: Spacing.sm) {
                Button("Land…") {
                    if let head = report.value.pullRequest?.headSha { confirmation = .land(head) }
                }
                    .disabled(report.value.pullRequest?.phase != .open || report.value.pullRequest?.headSha == nil)
                Button("Move…") { confirmation = .move }
                    .disabled(store.workspaceDestinations(from: selection).isEmpty)
            }
            ViewThatFits(in: .horizontal) {
                HStack(spacing: Spacing.sm) {
                    publication
                    delivery
                }
                .fixedSize(horizontal: true, vertical: false)
                VStack(alignment: .leading, spacing: Spacing.xs) {
                    publication
                    delivery
                }
            }
            .buttonStyle(LoopflowButtonStyle())
            .disabled(!live || pending != nil)
            .help(live ? "Actions for this Workspace" : "Workspace actions require a live checkout")
            if let error { Text(error).foregroundStyle(palette.failure) }
            else if let receipt { Text(receipt).font(Typography.meta).foregroundStyle(palette.textSecondary) }
        }
        Color.clear.frame(width: 0, height: 0).sheet(item: $confirmation) { choice in
            if let report = store.projection.workspace(selection) {
                WorkspaceActionSheet(store: store, selection: selection, workspace: report.value,
                    confirmation: choice, perform: perform)
            }
        }
    }

    private func perform(_ action: WorkspaceAction) {
        pending = action
        error = nil
        receipt = nil
        Task {
            defer { pending = nil }
            do {
                let workspace = try await store.perform(action, on: selection)
                receipt = switch action {
                case .sync: "Synced \(workspace.branch)."
                case .publish: workspace.pullRequest?.number.map { "Published PR #\($0)." } ?? "Publication requested."
                case .land: workspace.landing?.sentence ?? "Landing requested."
                case .move(let to): "Moved to \(store.machineName(to))."
                }
            } catch {
                self.error = error.localizedDescription
            }
        }
    }
}

private enum WorkspaceActionConfirmation: Identifiable {
    case land(String), move

    var id: String {
        switch self {
        case .land(let head): head
        case .move: "move"
        }
    }
}

private struct WorkspaceActionSheet: View {
    let store: WorkStore
    let selection: WorkPageSelection
    let workspace: Workspace
    let confirmation: WorkspaceActionConfirmation
    let perform: (WorkspaceAction) -> Void
    @Environment(\.dismiss) private var dismiss
    @Environment(\.palette) private var palette
    @State private var destination: String?

    private var action: WorkspaceAction? {
        switch confirmation {
        case .land(let head): .land(expectedHead: head)
        case .move:
            destination.flatMap { store.workspaceDestinations(from: selection).contains($0) ? .move(to: $0) : nil }
        }
    }

    var body: some View {
        let moving: Bool = if case .move = confirmation { true } else { false }
        VStack(alignment: .leading, spacing: Spacing.md) {
            Text(moving ? "Move Workspace" : "Request landing").font(Typography.lede)
            Text(workspace.branch).font(Typography.mono)
            switch confirmation {
            case .move:
                Picker("Destination", selection: $destination) {
                    Text("Choose a Machine").tag(nil as String?)
                    ForEach(store.workspaceDestinations(from: selection), id: \.self) { id in
                        Text(store.machineName(id)).tag(Optional(id))
                    }
                }
            case .land(let head):
                let pr = workspace.pullRequest?.number.map { " for PR #\($0)" } ?? ""
                Text("Watch \(String(head.prefix(12)))\(pr) and land it when required checks pass.")
                    .foregroundStyle(palette.textSecondary)
            }
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }
                    .buttonStyle(LoopflowButtonStyle()).keyboardShortcut(.cancelAction)
                Button(moving ? "Move" : "Request landing") {
                    guard let action else { return }
                    perform(action)
                    dismiss()
                }
                .buttonStyle(LoopflowButtonStyle(.accent))
                .keyboardShortcut(.defaultAction)
                .disabled(!store.canOperateWorkspace(selection) || action == nil)
            }
        }
        .padding(Spacing.xl)
        .frame(minWidth: 420)
    }
}
