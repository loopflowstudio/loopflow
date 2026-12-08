import Loopflow
import SwiftUI

private typealias Address = AtlasTreeProjection.SessionAddress

private extension Address {
    var paneId: String { "\(machine)/\(id)" }
    var terminal: TerminalIdentity { .session(id, machineId: machine) }
}

/// The window keeps pane layouts, but only the visible deck keeps Session viewers.
@MainActor @Observable
final class AtlasTerminalDeckStore {
    let surfaces = GhosttySurfacePool()
    private var workspaces: [AtlasSelection: SessionsWorkspace] = [:]
    private var sessionAddresses: Set<Address> = []
    private var statusSurfaces: [Address: ProgramStatusSurface] = [:]
    private var attachments: [Address: AtlasTerminalAttachment] = [:]

    func workspace(for selection: AtlasSelection, title: String, sessions: [AtlasTreeProjection.SessionAddress]) -> SessionsWorkspace? {
        let panes = sessions.map { PaneState(id: $0.paneId, content: .session(id: $0.id)) }
        guard let first = panes.first else { return nil }
        let workspace = workspaces[selection] ?? SessionsWorkspace(key: .atlas(selection), title: title,
            location: nil, localMachineId: nil, surfaces: surfaces, layout: .leaf(first))
        workspaces[selection] = workspace
        workspace.multiplexer.reconcileSessionPanes(panes)
        return workspace
    }

    func attachment(for address: AtlasTreeProjection.SessionAddress, from store: AtlasStore) async throws -> AtlasTerminalAttachment? {
        if let attachment = attachments[address] { return attachment }
        await surfaces.retirement(of: address.terminal)?.value
        try Task.checkCancellation()
        let attachment = try await store.attachment(for: address)
        try Task.checkCancellation()
        attachments[address] = attachment
        return attachment
    }

    var programStatuses: [AtlasTreeProjection.SessionAddress: ProgramStatusState] {
        statusSurfaces.compactMapValues { surface in
            guard let state = surface.snapshot.summary?.state, state == .blocked || state == .error else { return nil }
            return state
        }
    }

    fileprivate func trackProgramStatus(_ address: Address) {
        guard sessionAddresses.contains(address) else { return }
        statusSurfaces[address] = surfaces.programStatus(for: address.terminal)
    }

    func retain(_ sessions: Set<AtlasTreeProjection.SessionAddress>) {
        for address in sessionAddresses.subtracting(sessions) {
            attachments.removeValue(forKey: address)
            statusSurfaces.removeValue(forKey: address)
            surfaces.release(address.terminal)
        }
        sessionAddresses = sessions
    }
}

struct AtlasPage: View {
    let store: AtlasStore
    let selection: AtlasSelection
    let deck: AtlasTerminalDeckStore
    @Environment(\.palette) private var palette

    @State private var readings: [Address: Session] = [:]
    @State private var errors: [Address: String] = [:]
    @State private var workspace: SessionsWorkspace?
    @State private var layout: AtlasPageLayout = .both
    @State private var pendingTerminalFocus: Address?
    @State private var wantsPageFocus = false

    var body: some View {
        let candidates = store.projection.liveSessions(for: selection)
        let live = candidates.filter { address in
            if case .workspace(_, let id) = selection { return readings[address]?.workspaceId == id }
            return true
        }
        let visibleTerminals = Set(live.filter { address in
            guard layout != .page, let panes = workspace?.multiplexer,
                  let pane = panes.layout.pane(for: address.paneId) else { return false }
            return panes.isVisible(pane)
        })
        let focused = live.first { $0.paneId == workspace?.multiplexer.focusedPaneId } ?? live.first
        VStack(alignment: .leading, spacing: 0) {
            ForEach(candidates.filter { errors[$0] != nil }, id: \.self) { address in
                Text("Session \(address.id) unavailable · \(errors[address] ?? "")")
                    .font(Typography.meta)
                    .foregroundStyle(palette.textSecondary)
                    .padding(.horizontal, Spacing.xxl)
            }
            HSplitView {
                if live.isEmpty || layout != .terminal {
                    AtlasWorkDetailView(store: store, selection: selection,
                        layout: live.isEmpty ? nil : $layout).frame(minWidth: 250)
                }
                if !live.isEmpty, layout != .page, let workspace {
                    AtlasTerminalDeckView(store: store, deck: deck, selection: selection, workspace: workspace, readings: readings,
                        live: live, layout: $layout, wantsPageFocus: wantsPageFocus,
                        onTerminalFocus: { wantsPageFocus = false })
                        .frame(minWidth: 280)
                }
            }
            AtlasInputLineView(store: store, selection: selection,
                workspaceSession: focused.flatMap { address in
                    store.projection.liveSession(at: address).map { (address, $0.title) }
                })
        }
        .background {
            ForEach(candidates, id: \.self) { address in
                Color.clear.task { await read(address) }
            }
        }
        .onChange(of: candidates) { _, current in
            let current = Set(current)
            readings = readings.filter { current.contains($0.key) }
            errors = errors.filter { current.contains($0.key) }
        }
        .onChange(of: live, initial: true) { _, current in
            workspace = deck.workspace(for: selection, title: store.projection.title(for: selection), sessions: current)
            restoreTerminalFocus(in: current)
        }
        .onChange(of: visibleTerminals, initial: true) { _, current in
            if store.canvas.selection == selection { deck.retain(current) }
        }
        .onChange(of: store.navigationGeneration, initial: true) { _, _ in
            guard store.canvas.selection == selection else { return }
            let focus = store.restoringVisit.focus
            wantsPageFocus = focus == .page || focus == .composer
            if focus == .page, layout == .terminal { layout = .both }
            if case .terminal(let address) = focus {
                pendingTerminalFocus = address
                restoreTerminalFocus(in: live)
            } else {
                pendingTerminalFocus = nil
            }
        }
    }

    private func restoreTerminalFocus(in live: [Address]) {
        guard let address = pendingTerminalFocus, live.contains(address), let workspace else { return }
        pendingTerminalFocus = nil
        if layout == .page { layout = .both }
        workspace.multiplexer.setFocusedPane(address.paneId)
        workspace.surfaces.focus(address.terminal)
    }

    private func read(_ address: Address) async {
        do {
            for try await session in await store.observeSession(address) {
                try Task.checkCancellation()
                readings[address] = session
                errors.removeValue(forKey: address)
            }
            guard !Task.isCancelled else { return }
            readings.removeValue(forKey: address)
            errors[address] = "Session feed closed."
        } catch {
            guard !Task.isCancelled else { return }
            readings.removeValue(forKey: address)
            errors[address] = error.localizedDescription
        }
    }
}

enum AtlasPageLayout: String, CaseIterable {
    case both = "Page + Terminal"
    case terminal = "Terminal"
    case page = "Page"
}

struct AtlasPageLayoutPicker: View {
    @Binding var layout: AtlasPageLayout

    var body: some View {
        Picker("Page layout", selection: $layout) {
            ForEach(AtlasPageLayout.allCases, id: \.self) { Text($0.rawValue).tag($0) }
        }
    }
}

struct AtlasTerminalDeckView: View {
    let store: AtlasStore
    let deck: AtlasTerminalDeckStore
    let selection: AtlasSelection
    let workspace: SessionsWorkspace
    let readings: [AtlasTreeProjection.SessionAddress: Session]
    let live: [AtlasTreeProjection.SessionAddress]
    @Binding var layout: AtlasPageLayout
    let wantsPageFocus: Bool
    let onTerminalFocus: () -> Void

    var body: some View {
        let byPane = Dictionary(uniqueKeysWithValues: live.map { ($0.paneId, $0) })
        VStack(spacing: 0) {
            let collapsed = workspace.multiplexer.collapsedPaneIds
            if !collapsed.isEmpty {
                Menu("Show pane") {
                    ForEach(live.filter { collapsed.contains($0.paneId) }, id: \.self) { address in
                        Button(store.projection.liveSession(at: address)?.title ?? address.id) { focus(address) }
                    }
                }
                .fixedSize()
                .frame(maxWidth: .infinity, alignment: .trailing)
                .padding(.trailing, Spacing.sm)
            }
            WorkspacePaneLayout(workspace: workspace, isFocused: true,
                show: { workspace.multiplexer.setFocusedPane($0.id) }) { pane, focused in
                    if let address = byPane[pane.id], let presence = store.projection.liveSession(at: address) {
                        AtlasSessionPane(store: store, deck: deck, workspace: workspace, address: address,
                            presence: presence, viewers: readings[address]?.viewers, layout: $layout,
                            focused: focused, terminalFocused: focused && !wantsPageFocus,
                            focus: { focus(address) })
                    }
                } recovery: {
                    EmptyView()
                }
        }
    }

    private func focus(_ address: Address) {
        workspace.multiplexer.setFocusedPane(address.paneId)
        workspace.surfaces.focus(address.terminal)
        store.noteFocus(.terminal(address), on: .page(selection))
        onTerminalFocus()
    }
}

private struct AtlasSessionPane: View {
    let store: AtlasStore
    let deck: AtlasTerminalDeckStore
    let workspace: SessionsWorkspace
    let address: Address
    let presence: SessionStatus
    let viewers: Viewers?
    @Binding var layout: AtlasPageLayout
    let focused: Bool
    let terminalFocused: Bool
    let focus: () -> Void
    @Environment(\.theme) private var theme
    @State private var attachment: AtlasTerminalAttachment?
    @State private var readingAttachment = true
    @State private var message: String?

    var body: some View {
        VStack(spacing: 0) {
            AtlasTerminalStrip(presence: presence, viewers: viewers,
                machine: address.machine == store.localMachineId ? nil : store.machineName(address.machine),
                layout: $layout) { viewer in
                Task {
                    do {
                        try await store.openViewer(viewer, for: address)
                        message = nil
                    } catch { message = error.localizedDescription }
                }
            }
            .onTapGesture(perform: focus)
            .contextMenu {
                Button(workspace.multiplexer.zoomedPaneId == nil ? "Zoom pane" : "Zoom out") {
                    workspace.toggleFocus(address.paneId)
                }
                .disabled(!workspace.multiplexer.canClose)
                Button("Hide pane") { workspace.setCollapsed(paneId: address.paneId, collapsed: true) }
                    .disabled(!workspace.multiplexer.canClose)
            }
            Rectangle().fill(theme.palette.border).frame(height: 1)
            if let message {
                Text(message).font(Typography.meta).padding(Spacing.xs)
            }
            if let attachment {
                GhosttyTerminalView(workingDirectory: attachment.workingDirectory, argv: attachment.argv,
                    terminal: address.terminal, surfacePool: workspace.surfaces, isFocused: terminalFocused,
                    onSurfaceCreated: { Task { deck.trackProgramStatus(address) } },
                    onSurfaceFailed: { message = $0 }, onFocus: focus)
                    .padding(PaneGeometry.inset)
            } else if readingAttachment {
                SessionOpeningView(screen: nil)
            } else {
                Spacer(minLength: 0)
            }
        }
        .background(focused ? theme.palette.stage : theme.palette.desk)
        .clipShape(.rect(cornerRadius: PaneGeometry.cornerRadius))
        .overlay {
            RoundedRectangle(cornerRadius: PaneGeometry.cornerRadius)
                .strokeBorder(focused ? theme.palette.stageEdge : theme.palette.border, lineWidth: Mark.hairline)
                .allowsHitTesting(false)
        }
        .task {
            guard attachment == nil else { return }
            readingAttachment = true
            defer { if !Task.isCancelled { readingAttachment = false } }
            do {
                let result = try await deck.attachment(for: address, from: store)
                try Task.checkCancellation()
                attachment = result
                if result == nil { message = "Terminal attachment unavailable. Use Open in… to try another viewer." }
            } catch {
                if !Task.isCancelled { message = error.localizedDescription }
            }
        }
    }
}

struct AtlasTerminalStrip: View {
    let presence: SessionStatus
    let viewers: Viewers?
    let machine: String?
    @Binding var layout: AtlasPageLayout
    let open: (AtlasTerminalViewer) -> Void
    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density

    var body: some View {
        HStack(spacing: Spacing.sm) {
            Text(presence.title).scaledPaneTitle()
                .lineLimit(1)
                .layoutPriority(1)
                .help(presence.title)
            if let machine {
                Text(machine).lineLimit(1).foregroundStyle(palette.textSecondary)
            }
            Spacer(minLength: 0)
            Menu {
                AtlasPageLayoutPicker(layout: $layout)
                Divider()
                Menu("Open in…") {
                    ForEach(AtlasTerminalViewer.allCases, id: \.self) { viewer in
                        Button("Open in \(viewer.rawValue)") { open(viewer) }
                    }
                }
                if let viewers {
                    let count = viewers.viewerCount
                    let views = "\(count) \(count == 1 ? "view" : "views")"
                    Divider()
                    Text(viewers.sizeOwner.map { "Sized by \($0) · \(views)" } ?? views)
                }
            } label: {
                Image(systemName: "ellipsis").frame(width: HitTarget.minimum)
            }
            .menuStyle(.borderlessButton)
            .menuIndicator(.hidden)
            .fixedSize()
            .accessibilityLabel("Pane options")
            .accessibilityIdentifier("atlas-terminal-options")
        }
        .font(Typography.meta)
        .frame(height: density.stripHeight)
        .padding(.horizontal, PaneGeometry.inset)
        .contentShape(Rectangle())
    }
}
