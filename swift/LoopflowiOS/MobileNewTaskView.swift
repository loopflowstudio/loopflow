import LoopflowDesign
import Loopflow
import SwiftUI
import LoopflowMobile

struct MobileNewTaskView: View {
    @State private var model: MobileTaskCreation
    @State private var action: Task<Void, Never>?
    @Environment(\.theme) private var theme
    let onFinish: (MobileTask?) -> Void
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var scenePhase
    @FocusState private var editing: Bool

    init(model: MobileTaskCreation, onFinish: @escaping (MobileTask?) -> Void) {
        _model = State(initialValue: model)
        self.onFinish = onFinish
    }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: Spacing.xxl) {
                    VStack(alignment: .leading, spacing: Spacing.md) {
                        Text("What do you want?")
                            .font(Typography.lede)
                            .accessibilityAddTraits(.isHeader)
                        Text("Type or use your keyboard’s microphone to dictate. You can edit before starting.")
                            .font(Typography.meta)
                            .foregroundStyle(theme.palette.textSecondary)
                        TextEditor(text: Binding(get: { model.instructions }, set: { model.editText($0) }))
                            .font(Typography.lede)
                            .scrollContentBackground(.hidden)
                            .frame(minHeight: 170)
                            .padding(Spacing.sm)
                            .background(theme.palette.surface, in: RoundedRectangle(cornerRadius: CornerRadius.pane))
                            .overlay(RoundedRectangle(cornerRadius: CornerRadius.pane).stroke(theme.palette.border))
                            .focused($editing)
                            .disabled(model.starting || model.storageUnavailable)
                            .accessibilityLabel("Work instructions")
                        if model.instructionsTooLong {
                            Text("Shorten these instructions before starting.")
                                .font(Typography.meta).foregroundStyle(theme.palette.warning)
                        }
                    }
                    destination
                    if let error = model.error {
                        Text(error).font(Typography.text).foregroundStyle(theme.palette.warning)
                            .accessibilityLabel("\(error)")
                    }
                }
                .padding(Spacing.xl)
            }
            .scrollDismissesKeyboard(.interactively)
            .background(theme.palette.background)
            .foregroundStyle(theme.palette.text)
            .safeAreaInset(edge: .bottom) { actions }
            .navigationTitle("New Work")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Close") {
                        if model.saveDraft() || model.storageUnavailable {
                            action?.cancel()
                            dismiss()
                        }
                    }
                }
            }
        }
        .tint(theme.palette.accentInk)
        .interactiveDismissDisabled(model.hasUnsavedChanges)
        .task { await model.prepare() }
        .task(id: model.draft.text) {
            do { try await Task.sleep(for: .milliseconds(350)); _ = model.saveDraft() }
            catch { /* The next edit or disappearance saves the latest draft. */ }
        }
        .onChange(of: model.draft.repository) { _, _ in _ = model.saveDraft() }
        .onChange(of: scenePhase) { _, phase in if phase != .active { _ = model.saveDraft() } }
        .onDisappear { action?.cancel(); _ = model.saveDraft() }
    }

    private var destination: some View {
        VStack(alignment: .leading, spacing: Spacing.md) {
            Text("On your Machine").font(Typography.meta).foregroundStyle(theme.palette.textSecondary)
            Label(model.context?.name
                ?? (model.busy ? "Connecting…" : "Machine unavailable"), systemImage: "desktopcomputer")
                .font(Typography.textStrong)
            if let context = model.context {
                NavigationLink {
                    MobileRepositoryPicker(model: model)
                } label: {
                    HStack(spacing: Spacing.md) {
                        Text(model.selectedRepository?.name ?? "Choose a repository")
                            .font(Typography.textStrong)
                            .fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 0)
                        Image(systemName: "chevron.right").font(Typography.meta).fontWeight(.semibold)
                    }
                    .frame(minHeight: HitTarget.touch)
                    .contentShape(Rectangle())
                }
                .disabled(model.busy || model.storageUnavailable)
                .accessibilityHint("Search repositories or refresh destinations on this Machine")
                if model.draft.repository != nil,
                   model.selectedRepository.map({ $0.error != nil }) ?? true {
                    Text("The saved repository is unavailable. Choose a destination.")
                        .font(Typography.text)
                }
            }
            if let detail = model.selectedRepository?.path {
                Text(detail)
                    .font(Typography.meta).foregroundStyle(theme.palette.textSecondary)
                    .textSelection(.enabled)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(Spacing.lg)
        .background(theme.palette.surface, in: RoundedRectangle(cornerRadius: CornerRadius.pane))
    }

    private var actions: some View {
        VStack(spacing: Spacing.sm) {
            if model.busy {
                ProgressView(model.starting ? "Starting…" : "Loading destinations…")
                    .frame(minHeight: HitTarget.touch)
            } else {
                Button("Create & start") { editing = false; action = Task { await model.submit(finish: onFinish) } }
                    .buttonStyle(LoopflowButtonStyle(.accent))
                    .disabled(!model.canCreate)
                if model.context == nil && !model.storageUnavailable {
                    Button("Retry connection") { action = Task { await model.prepare() } }
                        .buttonStyle(LoopflowButtonStyle())
                }
            }
        }
        .frame(maxWidth: .infinity).padding(Spacing.lg)
        .background(theme.palette.background)
    }
}
