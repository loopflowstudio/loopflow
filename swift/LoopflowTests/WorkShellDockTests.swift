#if os(macOS)
import AppKit
import SwiftUI
import Testing
import ViewInspector
@testable import LoopflowDesign
@testable import Loopflow
@testable import LoopflowMac

@MainActor
struct WorkShellDockTests {
    @Test func hideAndReopenReuseThePendingTabAndCloseWaitsForAcknowledgement() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let workWindow = try #require(fixture.page)
            let transport = try #require(workWindow.store.transport as? WorkFixtureTransport)
            let checkout = try #require(workWindow.store.projection.checkouts(for: workWindow.canvas).first)
            workWindow.companion(for: workWindow.canvas).checkout = checkout
            #expect(workWindow.shellDock == nil && workWindow.store.preferences.shellTabs.isEmpty)
            #expect(WorkAction.shell.perform(workWindow))
            let dock = try #require(workWindow.shellDock)
            let first = dock.selected
            #expect(workWindow.visitFocus == .shell && dock.tabs == [first])
            WorkAction.shell.perform(workWindow)
            #expect(!dock.isDocked && workWindow.visitFocus != .shell)
            WorkAction.shell.perform(workWindow)
            #expect(workWindow.shellDock === dock && dock.selected == first)
            #expect(await transport.closedShells.isEmpty)
            _ = try await dock.attachment(first)
            dock.launched(first)
            dock.add(in: workWindow)
            let second = dock.selected
            #expect(second != first && dock.mountedTabs == [first, second])
            await workWindow.store.preferences.flush()
            let relaunched = WorkStore(transport: transport, directory: fixture.directory)
            let restored = WorkShellDockStore(checkout: checkout, store: relaunched)
            #expect(restored.tabs == [first, second] && restored.mountedTabs == [first])
            _ = try await restored.attachment(first)
            #expect(await transport.shellStarts == [first])
            await dock.close(second)
            #expect(dock.selected == first && dock.tabs == [first])
            await transport.failShellClose(ServerError(code: "unavailable", message: "Offline", data: .null))
            await dock.close(first)
            #expect(workWindow.shellDock === dock && dock.viewers[first]?.close == .failed(.machine("Offline")))
            let view = WorkShellDockView(window: workWindow, dock: dock, id: first, focused: true,
                                         visible: true, destinationSwitcher: nil)
            let callout = try view.inspect().find(InlineCallout<Button<Text>>.self).actualView()
            #expect(callout.sentence == "Could not confirm shell closure")
            #expect(callout.machine == "Offline" && callout.detail == nil && callout.tone == .failure)
            await transport.failShellClose(ServerError(code: "outcome_unknown", message: "Offline", data: .null))
            await dock.close(first)
            let uncertain = try view.inspect().find(InlineCallout<Button<Text>>.self).actualView()
            #expect(uncertain.detail == ServerError.uncertainOutcome)
            #expect(uncertain.machine == "Offline")
            await transport.failShellClose(nil)
            await dock.close(first)
            #expect(await transport.closedShells == [second, first])
            #expect(workWindow.shellDock == nil && workWindow.store.preferences.shellTabs.isEmpty)
            #expect(workWindow.visitFocus != .shell)
        }
    }

    @Test func twoWindowsShareShellsAndKeepIndependentViewers() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let first = try #require(fixture.page)
            let second = first.store.window(for: WorkWindowID())
            second.navigate(to: .init(place: first.canvas))
            first.toggleShell()
            second.toggleShell()
            let a = try #require(first.shellDock)
            let b = try #require(second.shellDock)
            let shared = a.selected
            #expect(b.selected == shared && b.viewers[shared]?.create == false)
            a.add(in: first)
            b.add(in: second)
            #expect(a.tabs == [shared, a.selected, b.selected])
            #expect(b.tabs == a.tabs && !b.mountedTabs.contains(a.selected))
            await a.close(b.selected)
            #expect(b.selected == shared && a.tabs.count == 2)
            #expect(a.selected != b.selected)
        }
    }

    @Test func toggleRevealsAParkedTabAndHidesAVisibleDock() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let workWindow = try #require(fixture.page)
            workWindow.showCompanion(.workflow)
            workWindow.toggleShell()
            let dock = try #require(workWindow.shellDock)
            for narrow in [true, false] {
                workWindow.narrowCanvas = narrow
                workWindow.state.zoomed = !narrow
                workWindow.showCompanion(.workflow)
                workWindow.toggleShell()
                #expect(workWindow.shellDock === dock && dock.isDocked && workWindow.visitFocus == .shell)
                workWindow.toggleShell()
                #expect(!dock.isDocked && workWindow.visitFocus == .companion)
                workWindow.toggleShell()
            }
            workWindow.state.zoomed = false
            workWindow.showCompanion(.workflow)
            workWindow.toggleShell()
            #expect(!dock.isDocked && workWindow.visitFocus == .companion)
        }
    }

    @Test func shellChoosesAndSwitchesWorkspaceWithoutChangingCompanion() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let workWindow = try #require(fixture.page)
            let transport = try #require(workWindow.store.transport as? WorkFixtureTransport)
            let work = try #require(workWindow.store.projection.workID(for: workWindow.canvas))
            let original = try #require(workWindow.store.projection.checkouts(for: workWindow.canvas).first)
            let remote = try #require(workWindow.store.projection.unboundWorkspaces.first { $0.machine != original.machine })
            try await transport.reportWorkspace(remote.value, on: remote.machine, for: work)
            try await awaitWorkChange { workWindow.store.projection.checkouts(for: workWindow.canvas).count == 2 }
            workWindow.showCompanion(.workflow)
            workWindow.toggleShell()
            #expect(workWindow.switcher.mode == .shell && workWindow.shellDock == nil)
            let index = try #require(workWindow.switcher.results.firstIndex {
                if case .shell(let files) = $0.destination { return files.workspace == remote.value.id }
                return false
            })
            workWindow.switcher.commit(index, in: workWindow)
            let dock = try #require(workWindow.shellDock)
            #expect(dock.checkout.machine == remote.machine)
            #expect(workWindow.store.checkoutLabel(dock.checkout) == "Studio Mac · " + remote.value.branch)
            let remoteTab = dock.selected
            workWindow.openShell(in: original)
            #expect(workWindow.shellDock?.checkout == original)
            #expect(workWindow.store.preferences.shellTabs[dock.checkout] == [remoteTab])
            #expect(workWindow.companion(for: workWindow.canvas).target == .workflow())
        }
    }

    @Test func newShellReplacesOnlyTheEndedTabAndPersistsItsReplacement() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let workWindow = try #require(fixture.page)
            workWindow.toggleShell()
            let dock = try #require(workWindow.shellDock)
            let ended = dock.selected
            dock.launched(ended)
            dock.add(in: workWindow)
            let other = dock.selected
            dock.select(ended, in: workWindow)
            dock.add(in: workWindow, replacingEnded: ended)
            #expect(dock.selected != ended)
            #expect(dock.tabs == [dock.selected, other])
            #expect(dock.mountedTabs == [dock.selected, other])
            await workWindow.store.preferences.flush()
            let saved = DesktopPreferencesStore.load(from: fixture.directory)
            #expect(saved.shellTabs[dock.checkout] == [dock.selected, other])
            let transport = try #require(workWindow.store.transport as? WorkFixtureTransport)
            _ = try await dock.attachment(dock.selected)
            #expect(await transport.shellStarts == [dock.selected])
            #expect(await transport.closedShells.isEmpty)
        }
    }

    @Test func exactWorkspaceAndBootstrapTravelOnlyOnTheirOwnArguments() throws {
        let checkout = WorkspaceId(rawValue: "ws_00000000000000000000000000000001")
        let attach = try LiveWorkTransport.shellArguments("tab", in: checkout, on: "remote", create: false)
        #expect(attach == ["server", "shell", "--workspace", checkout.rawValue,
                           "--machine", "remote", "--id", "tab"])
        let create = try LiveWorkTransport.shellArguments("tab", in: checkout, on: "remote", create: true)
        let bootstrap = try desktopShellBootstrap()
        #expect(create == attach + ["--bootstrap", bootstrap])
    }

    #if canImport(GhosttyKit)
    @Test(.requiresDisplay, arguments: [true, false])
    func shellKeepsItsScreenUntilExplicitReplacement(ended: Bool) async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let workWindow = try #require(fixture.page)
            let transport = try #require(workWindow.store.transport as? WorkFixtureTransport)
            let directory = terminalTemporaryDirectory().appendingPathComponent(UUID().uuidString)
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            defer { try? FileManager.default.removeItem(at: directory) }
            let path = directory.appendingPathComponent("path")
            let finish = directory.appendingPathComponent("finish")
            await transport.setShellScript("""
                printf '%s' "$LF_SERVER_STATUS" > \(shellEscape(path.path))
                echo retained-output
                while [ -d \(shellEscape(directory.path)) ] && [ ! -e \(shellEscape(finish.path)) ]; do sleep 0.02; done
                """)
            workWindow.toggleShell()
            let dock = try #require(workWindow.shellDock)
            let tab = dock.selected
            let id = dock.terminal(tab)
            let pool = workWindow.deck.surfaces
            let view = pool.view(for: id)
            let window = NSWindow(contentRect: CGRect(x: 0, y: 0, width: 900, height: 720),
                                  styleMask: [.borderless], backing: .buffered, defer: false)
            let host = NSHostingView(rootView: WorkWindowView(window: workWindow))
            window.contentView = host
            defer { window.contentView = nil; pool.release(id); pool.release(dock.terminal(dock.selected)) }
            try await waitForTerminal(view) {
                host.layoutSubtreeIfNeeded()
                return terminalViewport(view).contains("retained-output")
            }
            let surface = try #require(view.surface)
            let mount = try #require(view.superview)
            let socket = try String(contentsOf: path, encoding: .utf8)
            var relay = try ServerConnectionTests.Relay(path: socket)
            try relay.publish(generation: 1, state: .connected)
            try await waitForTerminal(view) { view.connectionAcceptsInput }
            try #require(window.makeFirstResponder(view))
            for state in [ServerConnectionReading.State.reconnecting, .unavailable] {
                try relay.publish(generation: 2, state: state, nativeReady: false)
                try await waitForTerminal(view) { view.connectionReading.state == state }
                host.layoutSubtreeIfNeeded()
                #expect(view.surface == surface && view.superview === mount)
                #expect(!view.connectionAcceptsInput && window.firstResponder === view)
                #expect(terminalViewport(view).contains("retained-output"))
            }
            view.retryConnection.performClick(nil)
            #expect(try relay.action()["kind"] as? String == "retry")
            try relay.publish(generation: 2, state: .connected)
            try await waitForTerminal(view) { view.connectionAcceptsInput }
            // A broken status socket cannot carry Retry. The same relay may
            // reconnect with fresh status before anyone clicks Reattach.
            relay = try ServerConnectionTests.Relay(path: socket)
            try await waitForTerminal(view) { view.connectionReading.state == .unavailable }
            #expect(!view.retryConnection.isHidden && view.retryConnection.title == "Reattach")
            try relay.publish(generation: 3, state: .connected)
            try await waitForTerminal(view) { view.connectionAcceptsInput }
            if ended {
                try relay.publish(generation: 3, state: .ended, message: "Shell ended", close: .retired)
                try await waitForTerminal(view) { view.connectionReading.state == .ended }
                #expect(view.retryConnection.isHidden)
            }
            try Data().write(to: finish)
            try await waitForTerminal(view) {
                host.layoutSubtreeIfNeeded()
                return view.childExited && (!ended || view.connectionReading.state == .ended)
            }
            host.layoutSubtreeIfNeeded()
            #expect(view.surface == surface && view.superview === mount && pool.hasSurface(id))
            #expect(view.acceptsFirstResponder && !view.connectionAcceptsInput)
            #expect(view.connectionLabel.stringValue == (ended ? "Shell ended" : "Terminal disconnected."))
            #expect(terminalViewport(view).contains("retained-output"))
            #expect(!view.retryConnection.isHidden)
            #expect(view.retryConnection.title == (ended ? "New shell" : "Reattach"))
            await transport.setShellScript(echoingRelayScript)
            view.retryConnection.performClick(nil)
            try await eventually {
                host.layoutSubtreeIfNeeded()
                return view.surface == nil && pool.connectionReading(for: dock.terminal(dock.selected))?.acceptsInput == true
            }
            #expect((dock.selected == tab) == !ended)
            #expect(await transport.shellStarts == (ended ? [tab, dock.selected] : [tab]))
        }
    }

    @Test(.requiresDisplay, .timeLimit(.minutes(1)))
    func narrowWorkWindowParksTheMeasuredShellWithoutAnotherLaunch() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let workWindow = try #require(fixture.page)
            let transport = try #require(workWindow.store.transport as? WorkFixtureTransport)
            let checkout = try #require(workWindow.store.projection.checkouts(for: workWindow.canvas).first)
            workWindow.companion(for: workWindow.canvas).checkout = checkout
            workWindow.showCompanion(.brief)
            let window = NSWindow(contentRect: CGRect(x: 0, y: 0, width: 900, height: 720),
                                  styleMask: [.borderless], backing: .buffered, defer: false)
            let host = NSHostingView(rootView: WorkWindowView(window: workWindow))
            window.contentView = host
            defer { window.contentView = nil }
            host.layoutSubtreeIfNeeded()
            #expect(await transport.shellStarts.isEmpty)
            WorkAction.shell.perform(workWindow)
            let dock = try #require(workWindow.shellDock)
            let id = dock.terminal(dock.selected)
            let view = workWindow.deck.surfaces.view(for: id)
            try await eventually {
                host.layoutSubtreeIfNeeded()
                return view.surface != nil && view.frame.height > 400
            }
            #expect(workWindow.visitFocus == .shell)
            let mount = try #require(view.superview)
            let size = view.frame.size
            workWindow.showCompanion(.brief)
            try await eventually {
                host.layoutSubtreeIfNeeded()
                return !view.acceptsFirstResponder
            }
            #expect(view.superview === mount && view.frame.size == size)
            WorkAction.shell.perform(workWindow)
            try await eventually {
                host.layoutSubtreeIfNeeded()
                return view.acceptsFirstResponder && view.frame.size == size
            }
            workWindow.state.sidebarCollapsed = true
            try await eventually {
                host.layoutSubtreeIfNeeded()
                return view.frame.height < 300 && view.acceptsFirstResponder
            }
            #expect(view.superview === mount)
            #expect(await transport.shellStarts == [dock.selected])
            workWindow.deck.surfaces.release(id)
        }
    }
    #endif
}
#endif
