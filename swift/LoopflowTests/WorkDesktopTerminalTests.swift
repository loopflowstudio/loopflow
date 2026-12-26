#if os(macOS) && canImport(GhosttyKit)
import AppKit
import SwiftUI
import Testing

@testable import Loopflow
@testable import LoopflowMac

extension WorkDesktopTests {
    @Test(.requiresDisplay)
    func mountedTerminalKeepsItsSurfaceAndFocusThroughFleetLoss() async throws {
        _ = NSApplication.shared
        GhosttyManager.shared.initialize()
        try await withLiveFixture { store, fixture in
            let work = try #require(store.projection.waiting.first?.work)
            let checkout = try #require(store.projection.checkouts(for: .work(work)).first {
                store.machineName($0.machine) == "Laptop"
            })
            // Workspace panes require the Session reading to match this checkout even while offline.
            let selection = ViewAddress.Place.workspace(machineId: checkout.machine, id: checkout.workspace)
            let address = try #require(store.projection.chatSessions(for: selection).first)
            let state = try #require(store.machines[address.machine]?.state)
            let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
            defer { try? FileManager.default.removeItem(at: directory) }
            let deck = WorkSessionDeckStore(query: RegistryQuery(), transcripts: SessionTranscriptRegistry(directory: directory))
            store.navigate(to: .init(place: selection))
            _ = deck.panes(for: selection, sessions: [address])
            deck.setMode(.tui, for: address, model: nil)
            let terminal = TerminalIdentity.session(address.id, machineId: address.machine)
            let window = NSWindow(contentRect: .init(x: 0, y: 0, width: 1100, height: 720),
                                  styleMask: .titled, backing: .buffered, defer: false)
            window.contentView = NSHostingView(rootView: WorkPage(store: store, selection: selection, deck: deck))
            defer { window.contentView = nil; deck.retain([]) }
            try await eventually("mount the TUI") {
                window.layoutIfNeeded()
                return deck.surfaces.hasSurface(terminal)
            }
            let view = deck.surfaces.view(for: terminal)
            let surface = try #require(view.surface)
            try #require(window.makeFirstResponder(view))
            let calls = await fixture.attachmentCalls

            await fixture.disconnect(address.machine)
            try await awaitWorkChange { !store.isLive(address.machine) }
            window.layoutIfNeeded()
            let cached = try #require(deck.presentation(for: address, reading: nil, in: store.projection))
            #expect(!cached.canOpenTerminal)
            #expect(cached.showsTerminal)
            #expect(deck.existingPanes(for: selection)?.focused == address)
            #expect(deck.surfaces.hasSurface(terminal))
            #expect(window.firstResponder === view)

            await fixture.publishState(.live(value: state), to: address.machine)
            try await awaitWorkChange { store.isLive(address.machine) }
            window.layoutIfNeeded()
            #expect(deck.mode(for: address) == .tui)
            #expect(deck.surfaces.view(for: terminal).surface == surface)
            #expect(window.firstResponder === view)
            #expect(await fixture.attachmentCalls == calls)
        }
    }

    @Test func switchingPagesDetachesHiddenTerminalsButKeepsPaneLayout() throws {
        let deck = WorkSessionDeckStore()
        let first = WorkTreeProjection.SessionAddress(machine: "laptop", id: "first")
        let second = WorkTreeProjection.SessionAddress(machine: "studio", id: "second")
        let firstPage = ViewAddress.Place.work(WorkId("first"))
        let secondPage = ViewAddress.Place.work(WorkId("second"))
        let original = try #require(deck.panes(for: firstPage, sessions: [first, second]))
        original.openBeside(second, from: first)
        let terminal = TerminalIdentity.session(first.id, machineId: first.machine)
        let view = deck.surfaces.view(for: terminal)
        let shared = TerminalIdentity.session(second.id, machineId: second.machine)
        let sharedView = deck.surfaces.view(for: shared)
        deck.retain([first, second])

        _ = try #require(deck.panes(for: secondPage, sessions: [second]))
        deck.retain([second])
        #expect(deck.surfaces.view(for: shared) === sharedView)

        // Page-only layout keeps both workspaces but owns no viewer.
        deck.retain([])
        #expect(deck.surfaces.view(for: shared) !== sharedView)

        deck.setMode(.tui, for: first, model: nil)
        deck.setMode(.chat, for: first, model: nil)
        deck.retain([first, second])
        let returned = try #require(deck.panes(for: firstPage, sessions: [first, second]))
        #expect(returned === original)
        #expect(returned.focused == second)
        #expect(deck.surfaces.view(for: terminal) !== view)
    }

    @Test(.requiresDisplay)
    func retryFleetRestartsTerminatedSessionWatch() async throws {
        _ = NSApplication.shared
        try await withLiveFixture { store, fixture in
            let work = try #require(store.projection.waiting.first?.work)
            let selection = ViewAddress.Place.work(work)
            let address = try #require(store.projection.chatSessions(for: selection).first)
            let state = try #require(store.machines[address.machine]?.state)
            let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
            defer { try? FileManager.default.removeItem(at: directory) }
            let deck = WorkSessionDeckStore(query: RegistryQuery(), transcripts: SessionTranscriptRegistry(directory: directory))
            store.navigate(to: .init(place: selection))
            let window = NSWindow(contentRect: .init(x: 0, y: 0, width: 1100, height: 720),
                                  styleMask: .titled, backing: .buffered, defer: false)
            window.contentView = NSHostingView(rootView: WorkPage(store: store, selection: selection, deck: deck))
            defer { window.contentView = nil; deck.retain([]) }
            @MainActor func waitForFeed(_ what: String) async throws {
                let deadline = ContinuousClock.now + .seconds(5)
                while !(await fixture.hasSessionFeed(address.id, on: address.machine)) {
                    window.layoutIfNeeded()
                    try #require(ContinuousClock.now < deadline, "Timed out: \(what)")
                    try await Task.sleep(for: .milliseconds(20))
                }
            }
            try await waitForFeed("open initial session watch")

            await fixture.disconnect(address.machine)
            try await awaitWorkChange { !store.isLive(address.machine) }
            await fixture.publishState(.live(value: state), to: address.machine)
            try await awaitWorkChange { store.isLive(address.machine) }
            #expect(!(await fixture.hasSessionFeed(address.id, on: address.machine)))

            store.retryFleet()
            try await waitForFeed("restart session watch on fleet retry")
        }
    }
}
#endif
