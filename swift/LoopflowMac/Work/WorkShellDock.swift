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
    private let store: WorkStore
    private(set) var tabs: [String] {
        get { store.preferences.shellTabs[checkout] ?? [] }
        set { store.preferences.shellTabs[checkout] = newValue.isEmpty ? nil : newValue }
    }
    private(set) var selected: String
    private(set) var viewers: [String: Viewer] = [:]
    var mountedTabs: [String] { tabs.filter { viewers[$0] != nil } }
    var isDocked = true
    var previousFocus: PaneFocus = .companion

    init(checkout: WorkspaceAddress, store: WorkStore) {
        self.store = store
        self.checkout = checkout
        let first = store.preferences.shellTabs[checkout]?.first
        selected = first ?? UUID().uuidString
        if first == nil { tabs = [selected] }
        viewers[selected] = Viewer(create: first == nil)
    }

    func terminal(_ id: String) -> TerminalIdentity {
        .shell(id, workspaceId: checkout.workspace, machineId: checkout.machine)
    }

    func attachment(_ id: String) async throws -> WorkTerminalAttachment {
        try await store.transport.shellAttachment(id, in: checkout.workspace, on: checkout.machine, create: viewers[id]?.create == true)
    }

    func launched(_ id: String) { viewers[id]?.create = false }

    private func mount(_ id: String) {
        selected = id
        if viewers[id] == nil { viewers[id] = Viewer() }
    }

    func select(_ id: String, in window: WorkWindow) {
        mount(id)
        window.noteFocus(.shell, on: window.canvas)
    }

    func add(in window: WorkWindow, replacingEnded ended: String? = nil) {
        let id = UUID().uuidString
        if let ended {
            guard let index = tabs.firstIndex(of: ended), viewers[ended]?.close != .pending else { return }
            tabs[index] = id
            removeViewer(ended)
        } else {
            tabs.append(id)
        }
        viewers[id] = Viewer(create: true)
        select(id, in: window)
    }

    func close(_ id: String) async {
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
        removeViewer(id)
    }

    private func removeViewer(_ id: String) {
        let next = tabs.first
        for window in store.openWindows {
            guard let dock = window.shellDock, dock.checkout == checkout else { continue }
            dock.viewers[id] = nil
            guard dock.selected == id else { continue }
            if let next {
                dock.mount(next)
            } else {
                if window.visitFocus == .shell { window.noteFocus(dock.previousFocus, on: window.canvas) }
                window.shellDock = nil
            }
        }
    }
}

extension WorkWindow {
    func toggleShell() {
        if let dock = shellDock {
            let singlePane = narrowCanvas || state.zoomed
            if dock.isDocked && (!singlePane || visitFocus == .shell) {
                dock.isDocked = false
                if visitFocus == .shell { noteFocus(dock.previousFocus, on: canvas) }
            } else {
                revealShell(dock)
            }
            return
        }
        let choices = store.projection.checkouts(for: canvas)
        if let checkout = companion(for: canvas).resolve(choices) ?? (choices.count == 1 ? choices.first : nil) {
            openShell(in: checkout)
        } else if choices.isEmpty {
            notices.post(Notice("No Workspace yet."))
        } else {
            switcher.open(.shell, in: self)
        }
    }

    func openShell(in checkout: WorkspaceAddress) {
        guard store.projection.checkouts(for: canvas).contains(checkout) else {
            notices.post(Notice("Workspace unavailable."))
            return
        }
        if let shellDock, shellDock.checkout == checkout {
            revealShell(shellDock)
            return
        }
        let dock = WorkShellDockStore(checkout: checkout, store: store)
        dock.previousFocus = shellDock?.previousFocus ?? .companion
        shellDock = dock
        revealShell(dock)
    }

    private func revealShell(_ dock: WorkShellDockStore) {
        if visitFocus != .shell { dock.previousFocus = visitFocus ?? .companion }
        dock.isDocked = true
        noteFocus(.shell, on: canvas)
    }
}

struct WorkShellDockView: View {
    let window: WorkWindow
    private var deck: WorkSessionDeckStore { window.deck }
    let dock: WorkShellDockStore
    let id: String
    let focused: Bool
    let visible: Bool
    let destinationSwitcher: AnyView?
    @Environment(\.palette) private var palette
    @State private var attachment: WorkTerminalAttachment?
    @State private var failure: FailureText?
    @State private var attempt = 0

    private var terminal: TerminalIdentity { dock.terminal(id) }

    var body: some View {
        let close = dock.viewers[id]?.close
        let state = deck.surfaces.connectionReading(for: terminal)?.state
        Pane(isFocused: focused, isVisible: visible) {
            VStack(spacing: 0) {
                PaneHeader(label: "Shell", focused: focused, titleControl: AnyView(tabs)) {
                    RexIconButton("plus", "New shell") { dock.add(in: window) }
                    RexIconButton("chevron.down", "Hide Shell (⌘J)") { window.toggleShell() }
                    PaneOptionsMenu("Shell options") {
                        Button(window.state.zoomed ? "Restore panes" : "Zoom Shell") {
                            dock.select(id, in: window)
                            WorkAction.zoom.perform(window)
                        }
                        Button("Close shell") { Task { await dock.close(id) } }
                            .disabled(close == .pending || (failure == nil && (state == nil || state == .connecting)))
                    }
                }
                if case .failed(let error) = close {
                    InlineCallout("Could not confirm shell closure", machine: error, tone: .failure) {
                        Button("Retry") { Task { await dock.close(id) } }
                    }.padding([.horizontal, .top], Spacing.paneInset)
                }
                if let failure, !deck.surfaces.hasSurface(terminal) {
                    StateView("Shell unavailable", sentence: failure.sentence, machine: failure.machine) {
                        Button("Reattach") { attempt += 1 }
                        Button("New shell") { dock.add(in: window) }
                    }
                } else if let attachment {
                    GhosttyTerminalView(attachment: attachment, terminal: terminal, surfacePool: deck.surfaces,
                        isFocused: focused && visible,
                        onSurfaceCreated: { dock.launched(id) },
                        onSurfaceFailed: { message in Task { failure = message } },
                        recoveryAction: close == .pending ? nil : recoveryAction(ended: state == .ended),
                        onFocus: { dock.select(id, in: window) },
                        onOpenLink: {
                            window.openLink($0, files: .workspace(place: window.canvas, machine: dock.checkout.machine,
                                                                  workspace: dock.checkout.workspace))
                        })
                        .id(attempt)
                        .accessibilityElement(children: .contain)
                        .accessibilityLabel("Workspace shell")
                        .padding(Spacing.paneInset)
                } else {
                    StateView("Opening shell…")
                }
            }
        }
        .task(id: attempt) { await attach() }
        .onDisappear { deck.surfaces.release(terminal) }
    }

    private func recoveryAction(ended: Bool) -> (title: String, perform: () -> Void) {
        if ended { return ("New shell", { dock.add(in: window, replacingEnded: id) }) }
        return ("Reattach", {
            attachment = nil
            attempt += 1
        })
    }

    private var tabs: some View {
        HStack(spacing: Spacing.sm) {
            destinationSwitcher
            let choices = window.store.projection.checkouts(for: window.canvas)
            let label = window.store.checkoutLabel(dock.checkout)
            if choices.contains(where: { $0 != dock.checkout }) {
                DropdownMenu(label, truncates: true) {
                    ForEach(choices, id: \.self) { checkout in
                        Button(window.store.checkoutLabel(checkout)) { window.openShell(in: checkout) }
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
                            Button { dock.select(tab, in: window) } label: {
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
        if attempt > 0 { deck.surfaces.release(terminal) }
        await deck.surfaces.retirement(of: terminal)?.value
        guard !Task.isCancelled else { return }
        do {
            let launch = try await dock.attachment(id)
            guard !Task.isCancelled else { return }
            attachment = launch
        } catch { if !Task.isCancelled { failure = FailureText(error) } }
    }
}
