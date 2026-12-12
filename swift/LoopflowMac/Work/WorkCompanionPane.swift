import AppKit
import Loopflow
import SwiftUI

struct WorkCompanionPane: View {
    let store: WorkStore
    let selection: WorkPageSelection
    @Bindable var companion: WorkCompanion
    let deck: WorkSessionDeckStore
    var hasSessions = false
    var focused = true
    var didFocus: () -> Void = {}
    var canNote = false
    let open: (WorkCompanionView) -> Void

    @State private var memoryRevision = 0
    @Environment(\.interfaceDensity) private var density
    @Environment(\.palette) private var palette

    private var work: Work? {
        if case .work(let id) = selection { return store.projection.work(id) }
        return nil
    }

    var body: some View {
        VStack(spacing: 0) {
            header
            Rectangle().fill(focused ? palette.stageEdge : .clear).frame(height: Mark.hairline)
            if case .changes(let range) = companion.view, let checkout = companion.checkout {
                WorkChangesView(changes: companion.changes, comments: deck.reviewComments(for: checkout.work),
                    sent: deck.transcripts.sentLineNotes(for: checkout.work),
                    canNote: canNote, showBranch: { open(.changes(.branch)) })
                    .id(checkout)
                    .id(range)
                    .environment(\.extendsDiffSelection, { NSEvent.modifierFlags.contains(.shift) })
                    .environment(\.stateTitleUsesSerif, false)
            } else {
                WorkDetailView(store: store, selection: selection, didFocus: didFocus,
                               query: deck.query, memoryRevision: memoryRevision)
            }
        }
    }

    private var header: some View {
        HStack(spacing: Spacing.sm) {
            if companion.checkout != nil {
                let changesSelected = if case .changes = companion.view { true } else { false }
                // The view switch selects the surface. The range row selects the comparison.
                ViewThatFits(in: .horizontal) {
                    SegmentedSwitch(items: [.init(false, "Page"), .init(true, "Changes")],
                                    selection: changesSelected, compact: true) { changes in
                        if changes != changesSelected { open(changes ? .changes(companion.changes.range) : .page) }
                    }
                    DropdownMenu(changesSelected ? "Changes" : "Page") {
                        Button("Page") { open(.page) }
                        Button("Changes") { open(.changes(companion.changes.range)) }
                    }
                }
            }
            Spacer(minLength: 0)
            HStack(spacing: Spacing.xs) {
                if let work {
                    let attended = store.isAttended(work.id)
                    Button(attended ? "Unattend" : "Attend") {
                        if attended { store.unattend(work.id) } else { store.attend(work.id) }
                    }
                    .buttonStyle(LoopflowButtonStyle(.quiet))
                    .fixedSize()
                    .disabled(!store.canSetAttended(work.id))
                    .help(attended ? store.unattendHelp(work.id) : "Attend")
                    if let repository = work.isRepository
                        ? work : store.projection.ancestors(of: work.id).first(where: \.isRepository) {
                        WorkMemoryButton(work: work, repository: repository.id, query: deck.query) {
                            memoryRevision += 1
                        }
                    }
                }
                if hasSessions {
                    Menu {
                        WorkPageLayoutPicker(layout: $companion.layout)
                    } label: {
                        Image(systemName: "ellipsis")
                            .font(Typography.meta)
                            .foregroundStyle(palette.textSecondary)
                            .frame(width: HitTarget.minimum, height: HitTarget.minimum)
                    }
                    .menuStyle(.button)
                    .buttonStyle(LoopflowButtonStyle(.quiet))
                    .menuIndicator(.hidden)
                    .fixedSize()
                    .accessibilityLabel("Page layout")
                }
            }
            .layoutPriority(1)
        }
        .padding(.horizontal, Spacing.sm)
        .frame(height: density.stripHeight)
    }
}
