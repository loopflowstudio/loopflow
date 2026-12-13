import AppKit
import Loopflow
import LoopflowDesign
import SwiftUI

/// Only tab identities persist. A fresh viewer always attaches unless the
/// person has just requested a new shell in this window.
@MainActor @Observable
final class WorkShellDockStore {
    struct Viewer {
        enum Close: Equatable { case pending, failed(String) }
        var create = false
        var close: Close?
    }

    let checkout: WorkspaceAddress
    private(set) var tabs: [String]
    private(set) var selected: String
    private(set) var viewers: [String: Viewer] = [:]
    var mountedTabs: [String] { tabs.filter { viewers[$0] != nil } }
    var isDocked = true
    var previousFocus: PaneFocus = .companion

    init(checkout: WorkspaceAddress, saved: [String]) {
        self.checkout = checkout
        let first = saved.first ?? UUID().uuidString
        tabs = saved.isEmpty ? [first] : saved
        selected = first
        viewers[first] = Viewer(create: saved.isEmpty)
    }

    func terminal(_ id: String) -> TerminalIdentity {
        .shell(id, workspaceId: checkout.workspace, machineId: checkout.machine)
    }

    func attachment(_ id: String, using transport: any WorkTransport) async throws -> WorkTerminalAttachment {
        try await transport.shellAttachment(id, in: checkout.workspace, on: checkout.machine, create: viewers[id]?.create == true)
    }

    func launched(_ id: String) { viewers[id]?.create = false }

    private func mount(_ id: String) {
        selected = id
        if viewers[id] == nil { viewers[id] = Viewer() }
    }

    func select(_ id: String, in store: WorkStore) {
        mount(id)
        store.noteFocus(.shell, on: store.canvas)
    }

    func add(in store: WorkStore, replacingEnded ended: String? = nil) {
        let id = UUID().uuidString
        if let ended {
            guard let index = tabs.firstIndex(of: ended), viewers[ended]?.close != .pending else { return }
            tabs[index] = id
            viewers[ended] = nil
        } else {
            tabs.append(id)
        }
        viewers[id] = Viewer(create: true)
        store.preferences.shellTabs[checkout] = tabs
        select(id, in: store)
    }

    func close(_ id: String, in store: WorkStore) async {
        guard tabs.contains(id), viewers[id]?.close != .pending else { return }
        viewers[id, default: Viewer()].close = .pending
        do {
            try await store.transport.closeShell(id, in: checkout.workspace, on: checkout.machine)
        } catch let error as ServerError where error.code == .notFound && error.data["shell_id"] == .string("\(checkout.workspace.rawValue).\(id)") {
            // The owning Machine confirmed that this tab has no shell.
        } catch {
            viewers[id]?.close = .failed(error.localizedDescription)
            return
        }
        tabs.removeAll { $0 == id }
        viewers[id] = nil
        store.preferences.shellTabs[checkout]?.removeAll { $0 == id }
        if store.preferences.shellTabs[checkout]?.isEmpty == true { store.preferences.shellTabs[checkout] = nil }
        guard store.shellDock === self else { return }
        guard selected == id else { return }
        if let next = tabs.first {
            mount(next)
        } else {
            if store.visitFocus == .shell { store.noteFocus(previousFocus, on: store.canvas) }
            store.shellDock = nil
        }
    }
}

extension WorkStore {
    func toggleShell() {
        if let dock = shellDock {
            let singlePane = narrowCanvas || preferences.zoomed
            if dock.isDocked && (!singlePane || visitFocus == .shell) {
                dock.isDocked = false
                if visitFocus == .shell { noteFocus(dock.previousFocus, on: canvas) }
            } else {
                revealShell(dock)
            }
            return
        }
        let choices = projection.checkouts(for: canvas)
        if let checkout = companion(for: canvas).resolve(choices) ?? (choices.count == 1 ? choices.first : nil) {
            openShell(in: checkout)
        } else if choices.isEmpty {
            notices.post(Notice("No Workspace yet."))
        } else {
            switcher.open(.shell, in: self)
        }
    }

    func openShell(in checkout: WorkspaceAddress) {
        guard projection.checkouts(for: canvas).contains(checkout) else {
            notices.post(Notice("Workspace unavailable."))
            return
        }
        if let shellDock, shellDock.checkout == checkout {
            revealShell(shellDock)
            return
        }
        let dock = WorkShellDockStore(checkout: checkout, saved: preferences.shellTabs[checkout] ?? [])
        dock.previousFocus = shellDock?.previousFocus ?? .companion
        shellDock = dock
        preferences.shellTabs[checkout] = dock.tabs
        revealShell(dock)
    }

    private func revealShell(_ dock: WorkShellDockStore) {
        if visitFocus != .shell { dock.previousFocus = visitFocus ?? .companion }
        dock.isDocked = true
        noteFocus(.shell, on: canvas)
    }
}

struct WorkShellDockView: View {
    let store: WorkStore
    let deck: WorkSessionDeckStore
    let dock: WorkShellDockStore
    let id: String
    let focused: Bool
    let visible: Bool
    let destinationSwitcher: AnyView?
    @Environment(\.palette) private var palette
    @State private var attachment: WorkTerminalAttachment?
    @State private var status = ServerConnection()
    @State private var failure: String?
    @State private var attempt = 0

    private var terminal: TerminalIdentity { dock.terminal(id) }

    var body: some View {
        let close = dock.viewers[id]?.close
        Pane(isFocused: focused, isVisible: visible) {
            VStack(spacing: 0) {
                PaneHeader(label: "Shell", focused: focused, titleControl: AnyView(tabs)) {
                    RexIconButton("plus", "New shell") { dock.add(in: store) }
                    RexIconButton("chevron.down", "Hide Shell (⌘J)") { store.toggleShell() }
                    PaneOptionsMenu("Shell options") {
                        Button(store.preferences.zoomed ? "Restore panes" : "Zoom Shell") {
                            dock.select(id, in: store)
                            WorkAction.zoom.perform(store)
                        }
                        Button("Close shell") { Task { await dock.close(id, in: store) } }
                            .disabled(close == .pending || (failure == nil && status.reading.state == .connecting))
                    }
                }
                if case .failed(let error) = close {
                    InlineCallout("Could not confirm shell closure", detail: error) {
                        Button("Retry") { Task { await dock.close(id, in: store) } }
                    }
                }
                if status.reading.state == .ended {
                    StateView("Shell ended") {
                        Button("New shell") { dock.add(in: store, replacingEnded: id) }
                            .disabled(close == .pending)
                    }
                } else if let failure {
                    StateView("Shell unavailable", sentence: failure) {
                        Button("Reattach") { attempt += 1 }
                        Button("New shell") { dock.add(in: store) }
                    }
                } else if let attachment {
                    GhosttyTerminalView(workingDirectory: attachment.workingDirectory, argv: attachment.argv,
                        env: ["LF_SERVER_STATUS": status.path], terminal: terminal, surfacePool: deck.surfaces,
                        isFocused: focused && visible,
                        onSurfaceCreated: { dock.launched(id) },
                        onSurfaceFailed: { message in Task { failure = message } },
                        onFocus: { dock.select(id, in: store) },
                        onOpenLink: { store.openTerminalLink($0, machine: dock.checkout.machine, query: deck.query) })
                        .accessibilityElement(children: .contain)
                        .accessibilityLabel("Workspace shell")
                        .padding(Spacing.paneInset)
                } else {
                    StateView("Opening shell…")
                }
            }
        }
        .task(id: attempt) { await attach() }
        .onChange(of: status.reading.state) { _, state in
            if state == .unavailable { failure = status.reading.message ?? "Shell disconnected." }
        }
        .onReceive(NotificationCenter.default.publisher(for: .ghosttySurfaceClosed)) { note in
            guard note.object as? TerminalIdentity == terminal else { return }
            failure = note.userInfo?["output"] as? String ?? "Shell disconnected."
        }
        .onDisappear {
            status.stop()
            deck.surfaces.release(terminal)
        }
    }

    private var tabs: some View {
        HStack(spacing: Spacing.sm) {
            destinationSwitcher
            let choices = store.projection.checkouts(for: store.canvas)
            let label = store.checkoutLabel(dock.checkout)
            if choices.contains(where: { $0 != dock.checkout }) {
                DropdownMenu(label, truncates: true) {
                    ForEach(choices, id: \.self) { checkout in
                        Button(store.checkoutLabel(checkout)) { store.openShell(in: checkout) }
                    }
                }
                .disabled(dock.viewers.values.contains { $0.close == .pending })
                .help(label)
            } else {
                MetaLine([.init(label)]).truncationMode(.middle).help(label)
            }
            ScrollViewReader { reader in
                ScrollView(.horizontal) {
                    HStack(spacing: Spacing.xs) {
                        ForEach(Array(dock.tabs.enumerated()), id: \.element) { offset, tab in
                            Button { dock.select(tab, in: store) } label: {
                                Label("Shell \(offset + 1)", systemImage: "terminal")
                                    .padding(.horizontal, Spacing.sm)
                                    .frame(minHeight: HitTarget.control)
                                    .background(tab == id ? palette.selectionFill : .clear)
                            }
                            .buttonStyle(.plain)
                            .accessibilityLabel("Shell \(offset + 1)")
                            .id(tab)
                        }
                    }
                }
                .scrollIndicators(.hidden)
                .onChange(of: visible, initial: true) { _, show in if show { reader.scrollTo(id) } }
            }
        }
    }

    private func attach() async {
        attachment = nil
        failure = nil
        status.stop()
        status = ServerConnection()
        if attempt > 0 { deck.surfaces.release(terminal) }
        await deck.surfaces.retirement(of: terminal)?.value
        guard !Task.isCancelled else { return }
        do {
            try status.start { _ in }
            let launch = try await dock.attachment(id, using: store.transport)
            guard !Task.isCancelled else { return }
            attachment = launch
        } catch { failure = error.localizedDescription }
    }
}
