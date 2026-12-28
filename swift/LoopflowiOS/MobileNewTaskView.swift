import LoopflowDesign
import Loopflow
import SwiftUI
import LoopflowMobile

struct MobileNewTaskView: View {
    let model: MobileTaskCreation
    @State private var action: Task<Void, Never>?
    @Environment(\.theme) private var theme
    let onFinish: (MobileTask?) -> Void
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var scenePhase
    @FocusState private var editing: Bool
    @State private var scroll = ScrollPosition()

    var body: some View {
        let destinations = model.destinations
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
                            .textSelectionTint()
                            .font(Typography.lede)
                            .scrollContentBackground(.hidden)
                            .frame(minHeight: 170)
                            .padding(Spacing.sm)
                            .modifier(BorderedSurface())
                            .focused($editing)
                            .disabled(model.starting || model.storageUnavailable)
                            .accessibilityLabel("Work instructions")
                        if model.instructionsTooLong {
                            Text("Shorten these instructions before starting.")
                                .font(Typography.meta).foregroundStyle(theme.palette.warning)
                        }
                    }
                    destination(destinations)
                    if !model.agentChoices.isEmpty, let destinations {
                        InlineCallout("\(destinations.machineName) has no default agent.",
                                      detail: "Choose one to start this Work. Loopflow uses it on this Machine from now on.",
                                      tone: .neutral) {
                            AgentButtons {
                                ForEach(model.agentChoices, id: \.harness) { agent in
                                    Button(agent.label) { submit(defaultAgent: agent.harness) }
                                        .accessibilityHint("Save as the default on \(destinations.machineName) and start this Work")
                                }
                            }
                            .disabled(!destinations.canCreate)
                        }
                    }
                    if let error = model.error {
                        Text(error).font(Typography.text).foregroundStyle(theme.palette.warning)
                            .accessibilityLabel("\(error)")
                    }
                }
                .padding(Spacing.xl)
            }
            .scrollPosition($scroll)
            .onChange(of: model.agentChoices.isEmpty) { _, empty in
                if !empty { scroll.scrollTo(edge: .bottom) }
            }
            .onChange(of: destinations?.selected?.registration) { _, registration in
                if registration?.launchable == false { scroll.scrollTo(edge: .bottom) }
            }
            .onChange(of: model.error) { _, error in
                if error != nil { scroll.scrollTo(edge: .bottom) }
            }
            .scrollDismissesKeyboard(.interactively)
            .background(theme.palette.background)
            .foregroundStyle(theme.palette.text)
            .safeAreaInset(edge: .bottom) { actions(destinations) }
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
        .task(id: model.draft.text) {
            do { try await Task.sleep(for: .milliseconds(350)); model.saveDraft() }
            catch { /* The next edit or disappearance saves the latest draft. */ }
        }
        .onChange(of: scenePhase) { _, phase in if phase != .active { model.saveDraft() } }
        .onDisappear { action?.cancel(); model.saveDraft() }
    }

    private func destination(_ destinations: MobileDestinations?) -> some View {
        VStack(alignment: .leading, spacing: Spacing.md) {
            Text("On your Machine").font(Typography.meta).foregroundStyle(theme.palette.textSecondary)
            Label(destinations?.machineName
                ?? (model.busy ? "Connecting…" : "Machine unavailable"), systemImage: "desktopcomputer")
                .font(Typography.textStrong)
            if let destinations {
                let selected = destinations.selected
                NavigationLink {
                    MobileRepositoryPicker(model: model)
                } label: {
                    HStack(spacing: Spacing.md) {
                        Text(selected?.name ?? "Choose a repository")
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
                if let selected, selected.registration.launchable {
                    Text(verbatim: selected.registration.path)
                        .font(Typography.meta).foregroundStyle(theme.palette.textSecondary)
                        .textSelection(.enabled)
                } else if let selected {
                    MissingCheckoutReconnect(model: model, repository: selected, live: destinations.live)
                } else if model.draft.repository != nil {
                    Text("The saved repository is unavailable. Choose a destination.")
                        .font(Typography.text)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(Spacing.lg)
        .modifier(BorderedSurface())
    }

    private func submit(defaultAgent: String? = nil) {
        editing = false
        action = Task { await model.submit(defaultAgent: defaultAgent, finish: onFinish) }
    }

    private func actions(_ destinations: MobileDestinations?) -> some View {
        VStack(spacing: Spacing.sm) {
            if let progress = model.progress {
                ProgressView(progress)
                    .frame(minHeight: HitTarget.touch)
            } else {
                Button("Create & start") { submit() }
                    .buttonStyle(LoopflowButtonStyle(.accent))
                    .disabled(destinations?.canCreate != true)
                if destinations == nil && !model.storageUnavailable {
                    Button("Retry connection") { action = Task { await model.refreshDestinations() } }
                        .buttonStyle(LoopflowButtonStyle())
                }
            }
        }
        .frame(maxWidth: .infinity).padding(Spacing.lg)
        .background(theme.palette.background)
    }
}

/// Keep each harness label intact, moving whole buttons to the next line.
private struct AgentButtons: Layout {
    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        arrange(subviews, width: proposal.width ?? .infinity, origin: nil)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        _ = arrange(subviews, width: bounds.width, origin: bounds.origin)
    }

    private func arrange(_ subviews: Subviews, width: CGFloat, origin: CGPoint?) -> CGSize {
        var size = CGSize.zero
        var x: CGFloat = 0
        var y: CGFloat = 0
        for button in subviews {
            let ideal = button.sizeThatFits(.unspecified)
            if x > 0 && x + ideal.width > width {
                x = 0
                y = size.height + Spacing.sm
            }
            if let origin {
                button.place(at: CGPoint(x: origin.x + x, y: origin.y + y), proposal: .unspecified)
            }
            size.width = max(size.width, x + ideal.width)
            size.height = max(size.height, y + ideal.height)
            x += ideal.width + Spacing.sm
        }
        return size
    }
}
