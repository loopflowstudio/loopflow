import LoopflowDesign
import Loopflow
import SwiftUI

struct WorkspaceActionsView: View {
    let window: WorkWindow
    let selection: ViewAddress.Place
    @Environment(\.palette) private var palette
    @State private var pending: WorkspaceAction?
    @State private var moving = false
    @State private var receipt: String?
    @State private var error: String?

    var body: some View {
        if let report = window.store.projection.workspace(selection), report.machine == window.store.localMachineId {
            let live = window.store.canOperateWorkspace(selection)
            HStack(spacing: Spacing.sm) {
                Button(pending == .sync ? "Syncing…" : "Sync") { perform(.sync) }
                Button(pending == .publish ? "Publishing…" : "Publish") { perform(.publish) }
                    .disabled(report.value.pullRequest?.phase == .publishing)
                if report.value.workId != nil {
                    Button("Move…") { moving = true }
                        .disabled(window.store.workspaceDestinations(from: selection).isEmpty)
                }
            }
            .buttonStyle(LoopflowButtonStyle())
            .disabled(!live || pending != nil)
            .help(live ? "Actions for this Workspace" : "Workspace actions require a live checkout")
            .sheet(isPresented: $moving) {
                WorkspaceActionSheet(window: window, selection: selection, workspace: report.value, perform: perform)
            }
            if let error { Text(error).foregroundStyle(palette.failure) }
            else if let receipt { Text(receipt).font(Typography.meta).foregroundStyle(palette.textSecondary) }
        }
    }

    private func perform(_ action: WorkspaceAction) {
        pending = action
        error = nil
        receipt = nil
        Task {
            defer { pending = nil }
            do {
                let workspace = try await window.perform(action, on: selection)
                receipt = switch action {
                case .sync: "Synced \(workspace.branch)."
                case .publish: workspace.pullRequest?.number.map { "Published PR #\($0)." } ?? "Publication requested."
                case .move(let to): "Moved to \(window.store.machineName(to))."
                }
            } catch {
                self.error = error.localizedDescription
            }
        }
    }
}

private struct WorkspaceActionSheet: View {
    let window: WorkWindow
    let selection: ViewAddress.Place
    let workspace: Workspace
    let perform: (WorkspaceAction) -> Void
    @Environment(\.dismiss) private var dismiss
    @Environment(\.palette) private var palette
    @State private var destination: String?

    private var action: WorkspaceAction? {
        destination.flatMap { window.store.workspaceDestinations(from: selection).contains($0) ? .move(to: $0) : nil }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.md) {
            Text("Move Workspace").font(Typography.lede)
            Text(workspace.branch).font(Typography.mono)
            Picker("Destination", selection: $destination) {
                Text("Choose a Machine").tag(nil as String?)
                ForEach(window.store.workspaceDestinations(from: selection), id: \.self) { id in
                    Text(window.store.machineName(id)).tag(Optional(id))
                }
            }
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }
                    .buttonStyle(LoopflowButtonStyle()).keyboardShortcut(.cancelAction)
                Button("Move") {
                    guard let action else { return }
                    perform(action)
                    dismiss()
                }
                .buttonStyle(LoopflowButtonStyle(.accent))
                .keyboardShortcut(.defaultAction)
                .disabled(!window.store.canOperateWorkspace(selection) || action == nil)
            }
        }
        .padding(Spacing.xl)
        .frame(minWidth: 420)
    }
}
