import Loopflow
import SwiftUI

private typealias Address = AtlasTreeProjection.SessionAddress

private extension Address {
    var paneId: String { "\(machine)/\(id)" }
    var terminal: TerminalIdentity { .session(id, machineId: machine) }
}

struct AtlasPage: View {
    let store: AtlasStore
    let selection: AtlasSelection
    @Environment(\.palette) private var palette

    @State private var readings: [Address: Session] = [:]
    @State private var errors: [Address: String] = [:]
    @State private var workspace: SessionsWorkspace?
    @State private var layout: Layout = .both

    private enum Layout: String, CaseIterable {
        case both = "Page + Terminal"
        case terminal = "Terminal"
        case page = "Page"
    }

    var body: some View {
        let candidates = store.projection.liveSessions(for: selection)
        let live = candidates.filter { address in
            guard let session = readings[address], AtlasTreeProjection.isAttachable(session.presence) else { return false }
            if case .workspace(_, let id) = selection { return session.workspaceId == id }
            return true
        }
        let focused = live.first { $0.paneId == workspace?.multiplexer.focusedPaneId } ?? live.first
        VStack(alignment: .leading, spacing: 0) {
            if !live.isEmpty {
                Picker("Page layout", selection: $layout) {
                    ForEach(Layout.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .fixedSize()
                .padding(.horizontal, Spacing.xxl)
                .padding(.vertical, Spacing.xs)
            }
            ForEach(candidates.filter { errors[$0] != nil }, id: \.self) { address in
                Text("Session \(address.id) unavailable · \(errors[address] ?? "")")
                    .font(Typography.meta)
                    .foregroundStyle(palette.textSecondary)
                    .padding(.horizontal, Spacing.xxl)
            }
            HSplitView {
                if live.isEmpty || layout != .terminal {
                    AtlasWorkDetailView(store: store, selection: selection).frame(minWidth: 250)
                }
                if !live.isEmpty, layout != .page, let workspace {
                    AtlasTerminalDeckView(store: store, workspace: workspace, readings: readings, live: live)
                        .frame(minWidth: 280)
                }
            }
            AtlasInputLineView(store: store, selection: selection,
                workspaceSession: focused.flatMap { address in readings[address].map { (address, $0.presence.title) } })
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
        .onChange(of: live, initial: true) { previous, current in
            for address in Set(previous).subtracting(current) {
                workspace?.surfaces.release(address.terminal)
            }
            let panes = current.map { PaneState(id: $0.paneId, content: .session(id: $0.id)) }
            guard let first = panes.first else { return }
            let entry = workspace ?? SessionsWorkspace(key: workspaceKey, title: workspaceTitle, location: nil,
                localMachineId: nil, layout: .leaf(first))
            entry.multiplexer.reconcileSessionPanes(panes)
            workspace = entry
        }
    }

    private var workspaceKey: SessionsWorkspace.Key {
        switch selection {
        case .work(let id): .work(id)
        case .workspace(_, let id): .workspace(id)
        case .session(let machine, let id): .session(id, machineId: machine)
        }
    }

    private var workspaceTitle: String {
        switch selection {
        case .work(let id): store.projection.work(id)?.title ?? id.rawValue
        case .workspace(_, let id): store.projection.workspace(selection)?.value.branch ?? id.rawValue
        case .session(_, let id): store.projection.session(selection)?.value.title ?? id
        }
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

struct AtlasTerminalDeckView: View {
    let store: AtlasStore
    let workspace: SessionsWorkspace
    let readings: [AtlasTreeProjection.SessionAddress: Session]
    let live: [AtlasTreeProjection.SessionAddress]

    var body: some View {
        let byPane = Dictionary(uniqueKeysWithValues: live.map { ($0.paneId, $0) })
        VStack(spacing: 0) {
            let layout = workspace.multiplexer
            if !layout.collapsedPaneIds.isEmpty {
                Menu("Show pane") {
                    ForEach(live.filter { layout.collapsedPaneIds.contains($0.paneId) }, id: \.self) { address in
                        Button(readings[address]?.presence.title ?? address.id) { focus(address) }
                    }
                }
                .fixedSize()
                .frame(maxWidth: .infinity, alignment: .trailing)
                .padding(.trailing, Spacing.sm)
            }
            WorkspacePaneLayout(workspace: workspace, isFocused: true,
                show: { workspace.multiplexer.setFocusedPane($0.id) }) { pane, focused in
                    if let address = byPane[pane.id], let session = readings[address] {
                        AtlasSessionPane(store: store, workspace: workspace, address: address,
                            session: session, focused: focused, focus: { focus(address) })
                    }
                } recovery: {
                    EmptyView()
                }
        }
        .onDisappear {
            for address in live { workspace.surfaces.release(address.terminal) }
        }
    }

    private func focus(_ address: Address) {
        workspace.multiplexer.setFocusedPane(address.paneId)
        workspace.surfaces.focus(address.terminal)
    }
}

private struct AtlasSessionPane: View {
    let store: AtlasStore
    let workspace: SessionsWorkspace
    let address: Address
    let session: Session
    let focused: Bool
    let focus: () -> Void
    @Environment(\.theme) private var theme
    @State private var attachment: AtlasTerminalAttachment?
    @State private var readingAttachment = true
    @State private var message: String?

    var body: some View {
        VStack(spacing: 0) {
            AtlasTerminalStrip(session: session, machine: store.machineName(address.machine)) { viewer in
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
                    terminal: address.terminal, surfacePool: workspace.surfaces, isFocused: focused,
                    onSurfaceFailed: { message = $0 }, onFocus: focus)
                    .padding(PaneGeometry.inset)
            } else if readingAttachment {
                SessionOpeningView(screen: nil)
            } else {
                Spacer(minLength: 0)
            }
        }
        .background(theme.terminal.background.color)
        .clipShape(.rect(cornerRadius: PaneGeometry.cornerRadius))
        .overlay {
            RoundedRectangle(cornerRadius: PaneGeometry.cornerRadius)
                .strokeBorder(focused ? theme.palette.borderStrong : theme.palette.border, lineWidth: 1)
                .allowsHitTesting(false)
        }
        .task {
            guard attachment == nil else { return }
            readingAttachment = true
            defer { if !Task.isCancelled { readingAttachment = false } }
            do {
                let result = try await store.attachment(for: address)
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
    let session: Session
    let machine: String
    let open: (AtlasTerminalViewer) -> Void
    @Environment(\.palette) private var palette

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.xxs) {
            HStack(spacing: Spacing.sm) {
                Text(session.presence.title).font(Typography.textStrong).lineLimit(1)
                    .help(session.presence.title)
                Spacer(minLength: 0)
                Menu("Open in…") {
                    ForEach(AtlasTerminalViewer.allCases, id: \.self) { viewer in
                        Button("Open in \(viewer.rawValue)") { open(viewer) }
                    }
                }
                .menuStyle(.borderlessButton)
                .fixedSize()
            }
            HStack(spacing: Spacing.sm) {
                Text(machine).lineLimit(1)
                if let availability = session.presence.availability {
                    Text(availability.label).foregroundStyle(palette.available)
                }
                Spacer(minLength: 0)
                if let viewers = session.viewers {
                    let count = viewers.viewerCount
                    let views = "\(count) \(count == 1 ? "view" : "views")"
                    let label = viewers.sizeOwner.map { "Sized by \($0) · \(views)" } ?? views
                    Text(label).lineLimit(1).help(label)
                        .accessibilityIdentifier("atlas-terminal-viewers")
                }
            }
            .foregroundStyle(palette.textSecondary)
        }
        .font(Typography.meta)
        .padding(.horizontal, PaneGeometry.inset)
        .padding(.vertical, Spacing.xs)
        .contentShape(Rectangle())
    }
}
