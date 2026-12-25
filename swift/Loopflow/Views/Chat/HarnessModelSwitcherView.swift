import LoopflowDesign
import SwiftUI
import Observation

public struct HarnessModelSwitcherView: View {
    public enum LabelStyle: Sendable { case full, compact, icon }

    let model: SessionChatModel
    let session: TranscriptSession
    let switcher: SessionChatActions.ModelSwitcher
    let connected: Bool
    let labelStyle: LabelStyle

    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density
    @State private var presented = false
    @State private var selection = HarnessModelSelection()
    private let store = HarnessCatalogStore.shared

    public init(model: SessionChatModel, session: TranscriptSession, switcher: SessionChatActions.ModelSwitcher,
                connected: Bool, labelStyle: LabelStyle) {
        self.model = model
        self.session = session
        self.switcher = switcher
        self.connected = connected
        self.labelStyle = labelStyle
    }

    public var body: some View {
        if session.interactive {
            #if os(macOS)
            trigger(minHeight: density.controlHeight, showsHarness: labelStyle == .full)
                .popover(isPresented: $presented, arrowEdge: .top) {
                    picker().frame(idealHeight: 420, maxHeight: 420).frame(width: 328)
                }
            #else
            trigger(minHeight: HitTarget.touch, showsHarness: false)
                .sheet(isPresented: $presented) {
                    picker(showsCloseButton: true).presentationDragIndicator(.visible)
                }
            #endif
        }
    }

    private var available: Bool { connected && (model.lastReadSucceeded || model.reading.isLoading) }
    private var active: TranscriptSession { model.session ?? session }
    private var catalog: Reading<HarnessCatalog> { store.readings[switcher.machine] ?? .loading }

    private func trigger(minHeight: CGFloat, showsHarness: Bool) -> some View {
        let title = active.agentTitle(in: catalog.value)
        return Button {
            selection = HarnessModelSelection()
            presented = true
        } label: {
            if labelStyle == .icon {
                Image(systemName: "slider.horizontal.3")
                    .font(Typography.text)
                    .foregroundStyle(available ? palette.text : palette.textSecondary)
                    .frame(width: HitTarget.minimum, height: HitTarget.minimum)
                    .contentShape(Rectangle())
            } else {
                modelLabel(title, minHeight: minHeight, showsHarness: showsHarness)
            }
        }
        .buttonStyle(.plain)
        .disabled(!available || model.switchingAgent)
        .help(available ? "Harness & Model" : "Offline")
        .accessibilityLabel("Harness & Model")
        .accessibilityValue(title.full)
        .accessibilityHint(available ? "" : "Offline")
        .accessibilityIdentifier("harness-model-switcher")
        .onChange(of: available) { _, available in if !available { presented = false } }
        .onChange(of: switcher.machine) { presented = false }
    }

    private func modelLabel(_ title: (harness: String?, model: String?, full: String), minHeight: CGFloat, showsHarness: Bool) -> some View {
        HStack(spacing: Spacing.xs) {
            if showsHarness, let harness = title.harness, title.model != nil {
                Text(verbatim: harness).foregroundStyle(palette.textSecondary)
                Text("·").foregroundStyle(palette.textSecondary)
            }
            Text(verbatim: title.model ?? title.harness ?? "Choose harness & model")
                .foregroundStyle(available ? palette.text : palette.textSecondary)
            Image(systemName: "chevron.down")
                .foregroundStyle(palette.textSecondary)
                .accessibilityHidden(true)
        }
        .font(Typography.meta)
        .lineLimit(1)
        .padding(.horizontal, Spacing.xs)
        .frame(minHeight: minHeight)
        .contentShape(Rectangle())
    }

    private func picker(showsCloseButton: Bool = false) -> some View {
        HarnessModelPicker(session: active, busy: model.isBusy, catalog: catalog,
                           loading: store.loading.contains(switcher.machine), selection: selection,
                           showsCloseButton: showsCloseButton,
                           close: { presented = false }, retry: {
                               Task { await store.load(switcher.machine, refresh: true, using: switcher.load) }
                           }, pick: { choice, confirmed in
                               let shown = active
                               presented = false
                               Task {
                                   await model.switchAgent(choice.id, label: choice.label, confirmed: confirmed,
                                                           session: shown, using: switcher.switchAgent)
                               }
                           })
            .task(id: switcher.machine) { await store.load(switcher.machine, using: switcher.load) }
    }
}

public struct HarnessModelSwitchFeedback: View {
    let model: SessionChatModel
    @Environment(\.palette) private var palette

    public init(model: SessionChatModel) { self.model = model }

    public var body: some View {
        if let feedback = model.switchFeedback {
            HStack(spacing: Spacing.sm) {
                switch feedback {
                case .receipt(let sentence):
                    Text(verbatim: sentence).foregroundStyle(palette.textSecondary)
                case .failure(let reason):
                    Text("Switch failed").foregroundStyle(palette.failure)
                    Text(verbatim: reason).foregroundStyle(palette.textSecondary).help(reason)
                    Spacer(minLength: 0)
                    Button("Dismiss", action: model.dismissSwitchFeedback).buttonStyle(LoopflowButtonStyle())
                }
            }
            .font(Typography.meta)
        }
    }
}

@MainActor
@Observable
final class HarnessModelSelection {
    var highlighted: String?
    var confirming: HarnessModelChoice?

    func step(_ step: Int, through rows: [HarnessModelChoice], session: TranscriptSession) {
        guard confirming == nil, let last = rows.indices.last else { return }
        let index = rows.firstIndex { $0.id == highlighted || (highlighted == nil && $0.isCurrent(in: session)) }
        let next = index.map { min(max($0 + step, 0), last) } ?? (step > 0 ? 0 : last)
        highlighted = rows[next].id
    }

    func selected(in rows: [HarnessModelChoice], session: TranscriptSession) -> HarnessModelChoice? {
        rows.first { $0.id == highlighted } ?? rows.first { $0.isCurrent(in: session) } ?? rows.first
    }
}

struct HarnessModelChoice: Identifiable, Equatable {
    let harness: String
    let harnessLabel: String
    let model: HarnessModelOption?

    var id: String { model.map { "\(harness):\($0.id)" } ?? harness }
    var label: String { model?.label ?? harnessLabel }

    func isCurrent(in session: TranscriptSession) -> Bool {
        harness == session.harness && model?.id == session.model
    }
}

extension HarnessDetail {
    func choices(matching query: String) -> [HarnessModelChoice] {
        guard installed else { return [] }
        let choices = models.isEmpty
            ? [HarnessModelChoice(harness: harness, harnessLabel: label, model: nil)]
            : models.map { HarnessModelChoice(harness: harness, harnessLabel: label, model: $0) }
        guard !query.isEmpty, !label.localizedCaseInsensitiveContains(query) else { return choices }
        return choices.filter {
            $0.label.localizedCaseInsensitiveContains(query) || $0.id.localizedCaseInsensitiveContains(query)
        }
    }
}

extension TranscriptSession {
    func switchCapability(for harness: String) -> ModelSwitchCapability? {
        guard let modelSwitch else { return nil }
        return self.harness == harness ? modelSwitch : .restartRequired
    }

    func agentTitle(in catalog: HarnessCatalog?) -> (harness: String?, model: String?, full: String) {
        let entry = catalog?.harnesses.first { $0.harness == self.harness }
        let harness = entry?.label ?? self.harness
        let model = entry?.models.first { $0.id == self.model }?.label ?? self.model
        return (harness, model, [harness, model].compactMap { $0 }.joined(separator: " · "))
    }
}

struct HarnessModelPicker: View {
    let session: TranscriptSession
    let busy: Bool
    let catalog: Reading<HarnessCatalog>
    let loading: Bool
    let selection: HarnessModelSelection
    var showsCloseButton = false
    let close: () -> Void
    let retry: () -> Void
    let pick: (HarnessModelChoice, Bool) -> Void

    @Environment(\.palette) private var palette
    @Environment(\.hardwareKeyboardConnected) private var keyboard
    @State private var filter = ""
    @FocusState private var focus: Focus?

    private enum Focus { case filter, list }

    private var harnesses: [HarnessDetail] { catalog.value?.harnesses ?? [] }
    private var hasFilter: Bool { harnesses.reduce(0) { $0 + $1.models.count } > 16 }
    private var query: String { filter.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var rows: [HarnessModelChoice] { harnesses.flatMap { $0.choices(matching: query) } }

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.sm) {
            header
            if hasFilter {
                TextField("Filter models", text: $filter)
                    .textFieldStyle(.plain)
                    .padding(Spacing.sm)
                    .background(palette.stage, in: RoundedRectangle(cornerRadius: CornerRadius.control))
                    .focused($focus, equals: .filter)
                    .disabled(selection.confirming != nil)
                    .onKeyPress(keys: [.upArrow, .downArrow, .escape], action: key)
                    .onSubmit(selectHighlighted)
                    .onChange(of: filter) { selection.highlighted = rows.first?.id }
            }
            if let confirming = selection.confirming { confirmation(confirming) }
            if let reason = catalog.failure { discoveryFailure(reason) }
            if loading && catalog.value == nil {
                ProgressView().accessibilityLabel("Discovering models")
                    .frame(maxWidth: .infinity, minHeight: HitTarget.control)
            }
            modelList
        }
        .font(Typography.meta)
        .foregroundStyle(palette.text)
        .padding(Spacing.md)
        .background(palette.surface, in: RoundedRectangle(cornerRadius: CornerRadius.floating))
        .overlay {
            RoundedRectangle(cornerRadius: CornerRadius.floating).strokeBorder(palette.borderStrong)
                .allowsHitTesting(false)
        }
        .onChange(of: hasFilter, initial: true) { focusPicker() }
        .onChange(of: selection.confirming) { focusPicker() }
    }

    private var header: some View {
        HStack(alignment: .top) {
            VStack(alignment: .leading, spacing: Spacing.xxs) {
                let title = session.agentTitle(in: catalog.value).full
                Text(verbatim: title.isEmpty ? "Harness & Model" : title).font(Typography.textStrong)
                Text(session.modelSwitch == nil ? "Applies at next start" : busy ? "Turn running" : "Session held")
                    .foregroundStyle(palette.textSecondary)
            }
            if showsCloseButton {
                Spacer()
                Button("Close", action: close).buttonStyle(LoopflowButtonStyle())
            }
        }
    }

    private var modelList: some View {
        ScrollViewReader { scroll in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: Spacing.md) {
                    if !query.isEmpty && rows.isEmpty {
                        Text("No models match").foregroundStyle(palette.textSecondary)
                    }
                    ForEach(harnesses, id: \.harness) { entry in
                        let choices = entry.choices(matching: query)
                        if query.isEmpty || !choices.isEmpty { group(entry, choices: choices) }
                    }
                }
            }
            .focusable()
            .focused($focus, equals: .list)
            .onKeyPress(keys: [.upArrow, .downArrow, .return, .escape], action: key)
            .onChange(of: selection.highlighted) { if let id = selection.highlighted { scroll.scrollTo(id) } }
        }
    }

    private func group(_ entry: HarnessDetail, choices: [HarnessModelChoice]) -> some View {
        VStack(alignment: .leading, spacing: Spacing.xxs) {
            HStack {
                Text(verbatim: entry.label).font(Typography.textStrong)
                Spacer(minLength: Spacing.xs)
                if let caption = caption(for: entry) {
                    Text(verbatim: caption).foregroundStyle(palette.textSecondary)
                }
            }
            if let reason = entry.modelsError, entry.installed { discoveryFailure(reason) }
            ForEach(choices) { choice in
                row(choice).id(choice.id)
            }
        }
    }

    private func caption(for entry: HarnessDetail) -> String? {
        guard entry.installed else { return "Not installed" }
        switch session.switchCapability(for: entry.harness) {
        case .liveModelSwitch: return "live · same process"
        case .restartRequired: return entry.harness == session.harness ? "model change restarts" : "restarts process"
        case nil: return nil
        }
    }

    private func row(_ choice: HarnessModelChoice) -> some View {
        let current = choice.isCurrent(in: session)
        return Button { select(choice) } label: {
            HStack(spacing: Spacing.sm) {
                Text(verbatim: choice.model?.label ?? "Use \(choice.harnessLabel)")
                    .font(choice.model?.monospace == true ? Typography.mono : Typography.meta)
                Spacer(minLength: Spacing.xs)
                if current { Text("current").foregroundStyle(palette.textSecondary) }
            }
            .padding(.horizontal, Spacing.sm)
            .frame(minHeight: HitTarget.control)
            .background(current || selection.highlighted == choice.id ? palette.selectionFill : .clear,
                        in: RoundedRectangle(cornerRadius: CornerRadius.row))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(selection.confirming != nil)
        .accessibilityAddTraits(current ? .isSelected : [])
    }

    private func discoveryFailure(_ reason: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: Spacing.sm) {
            Text(verbatim: reason).foregroundStyle(palette.textSecondary)
            Spacer(minLength: 0)
            Button("Retry", action: retry).buttonStyle(LoopflowButtonStyle())
                .disabled(loading || selection.confirming != nil)
        }
    }

    private func confirmation(_ choice: HarnessModelChoice) -> some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            Text(verbatim: [choice.harnessLabel, choice.model?.label].compactMap { $0 }.joined(separator: " · "))
                .font(Typography.textStrong)
            Text(busy ? "Switches when this turn ends · keeps transcript & draft"
                      : "Restarts process · keeps transcript & draft")
                .foregroundStyle(palette.textSecondary)
            ViewThatFits(in: .horizontal) {
                HStack(spacing: Spacing.sm) { confirmationButtons(choice) }
                VStack(alignment: .leading, spacing: Spacing.xs) { confirmationButtons(choice) }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder
    private func confirmationButtons(_ choice: HarnessModelChoice) -> some View {
        Button(busy ? "Switch after turn" : "Restart with \(choice.harnessLabel)") { pick(choice, true) }
            .buttonStyle(LoopflowButtonStyle(.accent))
        let current = session.agentTitle(in: catalog.value)
        Button(current.harness.map { "Keep \($0)" } ?? "Keep current", action: keep)
            .buttonStyle(LoopflowButtonStyle())
    }

    private func keep() {
        selection.confirming = nil
    }

    private func focusPicker() {
        if keyboard { focus = hasFilter && selection.confirming == nil ? .filter : .list }
    }

    private func select(_ choice: HarnessModelChoice) {
        if choice.isCurrent(in: session) { close() }
        else if session.switchCapability(for: choice.harness) == .restartRequired {
            selection.highlighted = choice.id
            selection.confirming = choice
        } else {
            pick(choice, false)
        }
    }

    private func selectHighlighted() {
        if let confirming = selection.confirming { pick(confirming, true); return }
        if let choice = selection.selected(in: rows, session: session) { select(choice) }
    }

    private func key(_ press: KeyPress) -> KeyPress.Result {
        guard keyboard, press.modifiers.isEmpty else { return .ignored }
        return handle(press.key)
    }

    @discardableResult
    func handle(_ key: KeyEquivalent) -> KeyPress.Result {
        switch key {
        case .escape:
            if selection.confirming == nil { close() } else { keep() }
        case .return: selectHighlighted()
        case .upArrow: selection.step(-1, through: rows, session: session)
        case .downArrow: selection.step(1, through: rows, session: session)
        default: return .ignored
        }
        return .handled
    }
}
