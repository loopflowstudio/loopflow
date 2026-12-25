#if os(macOS)
import AppKit
import SwiftUI
import Testing
@testable import Loopflow
@testable import LoopflowMac

@MainActor
struct WorkShellDockTests {
    @Test func hideAndReopenReuseThePendingTabAndCloseWaitsForAcknowledgement() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let store = try #require(fixture.page)
            let transport = try #require(store.transport as? WorkFixtureTransport)
            let checkout = try #require(store.projection.checkouts(for: store.canvas).first)
            store.companion(for: store.canvas).checkout = checkout
            #expect(store.shellDock == nil && store.preferences.shellTabs.isEmpty)
            #expect(WorkAction.shell.perform(store))
            let dock = try #require(store.shellDock)
            let first = dock.selected
            #expect(store.visitFocus == .shell && dock.tabs == [first])
            WorkAction.shell.perform(store)
            #expect(!dock.isDocked && store.visitFocus != .shell)
            WorkAction.shell.perform(store)
            #expect(store.shellDock === dock && dock.selected == first)
            #expect(await transport.closedShells.isEmpty)
            _ = try await dock.attachment(first, using: transport)
            dock.launched(first)
            dock.add(in: store)
            let second = dock.selected
            #expect(second != first && dock.mountedTabs == [first, second])
            let saved = try JSONDecoder().decode(DesktopPreferences.self, from: JSONEncoder().encode(store.preferences))
            let restored = WorkShellDockStore(checkout: checkout, saved: try #require(saved.shellTabs[checkout]))
            #expect(restored.tabs == [first, second] && restored.mountedTabs == [first])
            _ = try await restored.attachment(first, using: transport)
            #expect(await transport.shellStarts == [first])
            await dock.close(second, in: store)
            #expect(dock.selected == first && dock.tabs == [first])
            await transport.failShellClose(ServerError(code: "unavailable", message: "Offline", data: .null))
            await dock.close(first, in: store)
            #expect(store.shellDock === dock && dock.viewers[first]?.close == .failed("Offline"))
            await transport.failShellClose(nil)
            await dock.close(first, in: store)
            #expect(await transport.closedShells == [second, first])
            #expect(store.shellDock == nil && store.preferences.shellTabs.isEmpty)
            #expect(store.visitFocus != .shell)
        }
    }

    @Test func toggleRevealsAParkedTabAndHidesAVisibleDock() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let store = try #require(fixture.page)
            store.showCompanion(.workflow)
            store.toggleShell()
            let dock = try #require(store.shellDock)
            for narrow in [true, false] {
                store.narrowCanvas = narrow
                store.preferences.zoomed = !narrow
                store.showCompanion(.workflow)
                store.toggleShell()
                #expect(store.shellDock === dock && dock.isDocked && store.visitFocus == .shell)
                store.toggleShell()
                #expect(!dock.isDocked && store.visitFocus == .companion)
                store.toggleShell()
            }
            store.preferences.zoomed = false
            store.showCompanion(.workflow)
            store.toggleShell()
            #expect(!dock.isDocked && store.visitFocus == .companion)
        }
    }

    @Test func shellChoosesAndSwitchesWorkspaceWithoutChangingCompanion() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let store = try #require(fixture.page)
            let transport = try #require(store.transport as? WorkFixtureTransport)
            let work = try #require(store.projection.workID(for: store.canvas))
            let original = try #require(store.projection.checkouts(for: store.canvas).first)
            let remote = try #require(store.projection.unboundWorkspaces.first { $0.machine != original.machine })
            try await transport.reportWorkspace(remote.value, on: remote.machine, for: work)
            try await awaitWorkChange { store.projection.checkouts(for: store.canvas).count == 2 }
            store.showCompanion(.workflow)
            store.toggleShell()
            #expect(store.switcher.mode == .shell && store.shellDock == nil)
            let index = try #require(store.switcher.results.firstIndex {
                if case .shell(let files) = $0.destination { return files.workspace == remote.value.id }
                return false
            })
            store.switcher.commit(index, in: store)
            let dock = try #require(store.shellDock)
            #expect(dock.checkout.machine == remote.machine)
            #expect(store.checkoutLabel(dock.checkout) == "Studio Mac · " + remote.value.branch)
            store.openShell(in: original)
            #expect(store.shellDock?.checkout == original)
            #expect(store.preferences.shellTabs[dock.checkout] == dock.tabs)
            #expect(store.companion(for: store.canvas).target == .workflow())
        }
    }

    @Test func newShellReplacesOnlyTheEndedTabAndPersistsItsReplacement() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let store = try #require(fixture.page)
            store.toggleShell()
            let dock = try #require(store.shellDock)
            let ended = dock.selected
            dock.launched(ended)
            dock.add(in: store)
            let other = dock.selected
            dock.select(ended, in: store)
            dock.add(in: store, replacingEnded: ended)
            #expect(dock.selected != ended)
            #expect(dock.tabs == [dock.selected, other])
            #expect(dock.mountedTabs == [dock.selected, other])
            #expect(store.preferences.shellTabs[dock.checkout] == dock.tabs)
            let transport = try #require(store.transport as? WorkFixtureTransport)
            _ = try await dock.attachment(dock.selected, using: transport)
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
            let store = try #require(fixture.page)
            let transport = try #require(store.transport as? WorkFixtureTransport)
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
            store.toggleShell()
            let dock = try #require(store.shellDock)
            let tab = dock.selected
            let id = dock.terminal(tab)
            let pool = fixture.deck.surfaces
            let view = pool.view(for: id)
            let window = NSWindow(contentRect: CGRect(x: 0, y: 0, width: 900, height: 720),
                                  styleMask: [.borderless], backing: .buffered, defer: false)
            let host = NSHostingView(rootView: WorkWindowView(store: store, deck: fixture.deck))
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
            try relay.publish(generation: 1, state: "connected")
            try await waitForTerminal(view) { view.connectionAcceptsInput }
            try #require(window.makeFirstResponder(view))
            for state in ["reconnecting", "unavailable"] {
                try relay.publish(generation: 2, state: state, nativeReady: false)
                try await waitForTerminal(view) { view.connectionReading?.state.rawValue == state }
                host.layoutSubtreeIfNeeded()
                #expect(view.surface == surface && view.superview === mount)
                #expect(!view.connectionAcceptsInput && window.firstResponder === view)
                #expect(terminalViewport(view).contains("retained-output"))
            }
            view.retryConnection.performClick(nil)
            #expect(try relay.action()["kind"] as? String == "retry")
            try relay.publish(generation: 2, state: "connected")
            try await waitForTerminal(view) { view.connectionAcceptsInput }
            // A broken status socket cannot carry Retry. The same relay may
            // reconnect with fresh status before anyone clicks Reattach.
            relay = try ServerConnectionTests.Relay(path: socket)
            try await waitForTerminal(view) { view.connectionReading?.state == .unavailable }
            #expect(!view.retryConnection.isHidden && view.retryConnection.title == "Reattach")
            try relay.publish(generation: 3, state: "connected")
            try await waitForTerminal(view) { view.connectionAcceptsInput }
            if ended {
                try relay.write(ServerConnectionTests.Relay.reading(generation: 3, state: "ended",
                    nativeReady: false, message: "Shell ended"))
            }
            try Data().write(to: finish)
            try await waitForTerminal(view) {
                host.layoutSubtreeIfNeeded()
                return view.childExited && (!ended || view.connectionReading?.state == .ended)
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
            let store = try #require(fixture.page)
            let transport = try #require(store.transport as? WorkFixtureTransport)
            let checkout = try #require(store.projection.checkouts(for: store.canvas).first)
            store.companion(for: store.canvas).checkout = checkout
            store.showCompanion(.brief)
            let window = NSWindow(contentRect: CGRect(x: 0, y: 0, width: 900, height: 720),
                                  styleMask: [.borderless], backing: .buffered, defer: false)
            let host = NSHostingView(rootView: WorkWindowView(store: store, deck: fixture.deck))
            window.contentView = host
            defer { window.contentView = nil }
            host.layoutSubtreeIfNeeded()
            #expect(await transport.shellStarts.isEmpty)
            WorkAction.shell.perform(store)
            let dock = try #require(store.shellDock)
            let id = dock.terminal(dock.selected)
            let view = fixture.deck.surfaces.view(for: id)
            try await eventually {
                host.layoutSubtreeIfNeeded()
                return view.surface != nil && view.frame.height > 400
            }
            #expect(store.visitFocus == .shell)
            let mount = try #require(view.superview)
            let size = view.frame.size
            store.showCompanion(.brief)
            try await eventually {
                host.layoutSubtreeIfNeeded()
                return !view.acceptsFirstResponder
            }
            #expect(view.superview === mount && view.frame.size == size)
            WorkAction.shell.perform(store)
            try await eventually {
                host.layoutSubtreeIfNeeded()
                return view.acceptsFirstResponder && view.frame.size == size
            }
            store.preferences.sidebarCollapsed = true
            try await eventually {
                host.layoutSubtreeIfNeeded()
                return view.frame.height < 300 && view.acceptsFirstResponder
            }
            #expect(view.superview === mount)
            #expect(await transport.shellStarts == [dock.selected])
            fixture.deck.surfaces.release(id)
        }
    }
    #endif
}
#endif
