import AppKit
import Loopflow
import LoopflowDesign
import SwiftUI

struct RepositoryCheckout: View {
    let store: RepositoriesStore
    let title: String
    let report: CheckoutReport
    var manuallyListed = false

    private enum Action { case locate, remove }
    @State private var action: Action?
    @State private var path = ""
    @State private var failure: String?
    @FocusState private var editing: Bool

    private var local: Bool { report.machine == store.work.localMachineId }
    private var missing: Bool { report.value.standing == .checkoutMissing }
    private var disabled: Bool { store.changing || report.cachedAt != nil }
    private var removeLabel: String { missing ? "Remove" : "Remove from this Mac" }

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            HStack(spacing: Spacing.xs) {
                MetaText(title)
                Spacer(minLength: 0)
                controls.disabled(disabled)
            }
            if report.value.standing == .current && report.cachedAt == nil {
                Text(verbatim: report.value.path).font(Typography.mono).textSelection(.enabled)
            } else {
                MetaText(report.value.sentence).textSelection(.enabled)
            }
            if let at = report.cachedAt { MetaText(MachineReport.asOf(at)) }
            if action == .remove {
                MetaText(store.removalSentence(for: report))
            } else if action == .locate {
                InputField("Checkout path on \(report.label)", text: $path, focus: $editing) {
                    if !path.isEmpty { relocate(path) }
                }
                .onAppear { editing = true }
                .disabled(disabled)
            } else if missing && report.value.foundAt.count > 1 {
                ForEach(report.value.foundAt, id: \.self) { foundPath in
                    HStack(spacing: Spacing.xs) {
                        Text(verbatim: foundPath).font(Typography.mono).textSelection(.enabled)
                        Spacer(minLength: 0)
                        Button("Reconnect") { relocate(foundPath) }
                            .accessibilityLabel(Text(verbatim: "Reconnect \(foundPath)"))
                            .disabled(disabled)
                    }
                }
            }
            if let failure {
                InlineCallout("Couldn’t update checkout", machine: failure) {
                    Button("Dismiss") { self.failure = nil }
                }
            }
        }
        .buttonStyle(LoopflowButtonStyle(.quiet))
        .onChange(of: manuallyListed) { _, _ in reset() }
        .onChange(of: report.value) { _, _ in reset() }
        .onChange(of: report.cachedAt != nil) { _, _ in reset() }
    }

    @ViewBuilder private var controls: some View {
        if let action {
            Button("Cancel") { reset() }
            switch action {
            case .remove:
                Button(removeLabel) { submit(.remove(path: report.value.path)) }
                    .buttonStyle(LoopflowButtonStyle(.destructive))
            case .locate:
                Button("Move") { relocate(path) }.disabled(path.isEmpty)
            }
        } else if missing {
            if report.value.foundAt.count == 1, let foundPath = report.value.foundAt.first {
                Button("Reconnect") { relocate(foundPath) }
            }
            Button("Locate…") { locate() }
            Button(removeLabel) { action = .remove }
        } else if local && report.value.standing == .current {
            RexIconButton("folder", "Show in Finder") {
                NSWorkspace.shared.activateFileViewerSelecting([URL(filePath: report.value.path)])
            }
            if manuallyListed {
                Button(removeLabel) { action = .remove }
            }
        }
    }

    private func reset() {
        action = nil
        path = ""
        failure = nil
    }

    private func locate() {
        guard local else {
            action = .locate
            return
        }
        let panel = NSOpenPanel()
        panel.canChooseFiles = false
        panel.canChooseDirectories = true
        panel.prompt = "Locate"
        if panel.runModal() == .OK, let folder = panel.url { relocate(folder.path) }
    }

    private func relocate(_ path: String) {
        submit(.relocate(repository: report.value.repositoryId, path: path))
    }

    private func submit(_ change: RepositoryChange) {
        Task {
            do {
                try await store.change(change, on: report)
                reset()
            } catch {
                failure = error.localizedDescription
            }
        }
    }
}

struct MissingCheckouts: View {
    let store: RepositoriesStore
    let group: WorkTreeProjection.Report<[RepositoryRegistration]>
    @State private var limit = 0

    var body: some View {
        let count = group.value.count
        let machine = group.machine == store.work.localMachineId ? "this Mac" : group.label
        VStack(alignment: .leading, spacing: Spacing.sm) {
            HStack(spacing: Spacing.xs) {
                MetaText("\(count) \(count == 1 ? "checkout is" : "checkouts are") missing on \(machine).")
                Button(limit == 0 ? "Fix or remove" : "Hide") { limit = limit == 0 ? 4 : 0 }
            }
            ForEach(group.value.prefix(limit), id: \.repositoryId) { record in
                RepositoryCheckout(store: store, title: store.work.projection.title(for: .work(record.repositoryId)),
                                   report: group.withValue(record))
            }
            if limit > 0 && count > limit {
                Button("Show \(min(4, count - limit)) more") { limit += 4 }
                    .padding(.leading, -Spacing.sm)
            }
        }
    }
}
