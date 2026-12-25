#if os(macOS)
import AppKit
import SwiftUI
import Testing
@testable import Loopflow
@testable import LoopflowMac

@MainActor
struct WorkPaletteShellTests {
    @Test func searchOpensModesCommandsAndVisitsWithoutAnAllWorkDetour() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let store = try #require(fixture.page)
            let palette = store.switcher
            let original = store.canvas
            let visit = store.restoringVisit.id
            #expect(WorkAction.search.perform(store))
            #expect(palette.mode == .search && store.restoringVisit.id == visit)
            palette.text = "companion workflow"
            palette.commit(in: store)
            #expect(store.restoringVisit.id == visit && store.restoringVisit.target == .workflow())
            WorkAction.search.perform(store)
            palette.text = "toggle sidebar"
            let collapsed = store.preferences.sidebarCollapsed
            palette.commit(in: store)
            #expect(store.preferences.sidebarCollapsed != collapsed)
            WorkAction.search.perform(store)
            palette.text = "Recent Visits"
            palette.commit(in: store)
            #expect(palette.mode == .picker)
            palette.cancel()
            WorkAction.search.perform(store)
            let session = try #require(store.projection.retainedSessions.first {
                store.projection.sessionStatus(at: $0)?.value.title == "Record one Run"
            })
            palette.text = session.id
            palette.commit(in: store)
            #expect(store.canvas == .session(machineId: session.machine, id: session.id))
            WorkAction.search.perform(store)
            // The current Session and its Work share a title. Recency puts the Session first.
            palette.text = "Record one Run"
            #expect(palette.highlighted == store.canvas)
            palette.move(1)
            #expect(palette.highlighted == original)
            palette.commit(in: store)
            #expect(store.canvas == original)
        }
    }

    @Test func unboundWorkspaceOffersNoFileOpenResults() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let store = try #require(fixture.page)
            let report = try #require(store.projection.unboundWorkspaces.first)
            store.navigate(to: .init(place: .workspace(machineId: report.machine, id: report.value.id)))
            WorkAction.search.perform(store)
            store.switcher.text = "Transport.swift"
            await store.switcher.findFiles(using: RegistryQuery(serve: { _ in
                Issue.record("Unbound Workspace cannot open file hits")
                throw RegistryQueryError("Unexpected file search")
            }))
            #expect(store.switcher.results.isEmpty)
            #expect(store.switcher.message == "No matches")
        }
    }

    @Test func fileSearchUsesTheCurrentCheckoutAndIgnoresStaleHits() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let store = try #require(fixture.page)
            let palette = store.switcher
            let place = store.canvas
            let checkout = try #require(store.projection.checkouts(for: place).first)
            store.companion(for: place).checkout = checkout
            WorkAction.search.perform(store)
            let query = RegistryQuery(serve: { read in
                guard case .workspaceFilesFind(let workspace, let machine, let term, let limit) = read else {
                    throw RegistryQueryError("Unexpected palette read")
                }
                #expect(workspace == checkout.workspace && machine == checkout.machine && limit == 20)
                if term == "stale" { await MainActor.run { palette.text = "Transport.swift" } }
                return ReadOutput("""
                    {"paths":["Sources/Transport.swift"],"scratch":[],"latest_scratch_page":null,"truncated":false}
                    """)
            })
            palette.text = "stale"
            await palette.findFiles(using: query)
            #expect(palette.results.isEmpty)
            await palette.findFiles(using: query)
            palette.commit(in: store)
            #expect(store.canvas == place && store.visitFocus == .companion)
            #expect(store.restoringVisit.target == .file(machineId: checkout.machine, workspace: checkout.workspace,
                                                        path: "Sources/Transport.swift", line: nil, revision: nil))
        }
    }

    @Test func escapeRestoresTheOriginalTextFieldAndSelection() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let store = try #require(fixture.page)
            _ = NSApplication.shared
            let window = NSWindow(contentRect: .init(x: 0, y: 0, width: 600, height: 400),
                                  styleMask: [.titled], backing: .buffered, defer: false)
            defer { window.contentView = nil }
            store.window = window
            let draft = NSTextField(string: "Keep this draft")
            let search = NSTextField()
            window.contentView?.addSubview(draft)
            window.contentView?.addSubview(search)
            #expect(window.makeFirstResponder(draft))
            draft.currentEditor()?.selectedRange = NSRange(location: 5, length: 4)
            let monitor = WorkKeyMonitor.Coordinator(store: store)
            @MainActor func key(_ code: UInt16, text: String, flags: NSEvent.ModifierFlags = []) throws -> Bool {
                let event = try #require(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags,
                    timestamp: 0, windowNumber: window.windowNumber, context: nil, characters: text,
                    charactersIgnoringModifiers: text, isARepeat: false, keyCode: code))
                return monitor.handle(event, in: window)
            }
            #expect(try key(40, text: "k", flags: .command))
            #expect(window.makeFirstResponder(search))
            #expect(try !key(46, text: "m"))
            #expect(try key(53, text: "\u{1b}"))
            #expect(draft.currentEditor() === window.firstResponder)
            #expect(draft.currentEditor()?.selectedRange == NSRange(location: 5, length: 4))
            #expect(store.switcher.mode == nil)

            WorkAction.search.perform(store)
            #expect(window.makeFirstResponder(search))
            let current = try #require(store.switcher.results.firstIndex {
                if case .visit(let address) = $0.destination { return address.place == store.canvas }
                return false
            })
            store.switcher.commit(current, in: store)
            #expect(draft.currentEditor() === window.firstResponder)
        }
    }

    @Test func searchRowsStayInSyncWithResultsAndMatchCrossFieldQueries() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let store = try #require(fixture.page)
            let palette = store.switcher
            let targetWork = try #require(store.projection.entries(.all).last)

            WorkAction.search.perform(store)
            #expect(palette.results.count <= 80)
            #expect(palette.rows == palette.results.map(\.row))

            // Cross-field query across detail ("Work") + work ID.
            palette.text = "Work \(targetWork.id.rawValue)"
            #expect(palette.rows == palette.results.map(\.row))
            #expect(palette.results.contains {
                if case .visit(let address) = $0.destination { return address.place == .work(targetWork.id) }
                return false
            })

            // Cross-field command query.
            palette.text = "companion workflow"
            #expect(palette.rows == palette.results.map(\.row))
            #expect(palette.results.first?.keywords.localizedStandardContains("companion workflow") == true)

            // Every returned result satisfies localizedStandardContains on its keywords.
            palette.text = "Delivery"
            #expect(palette.rows == palette.results.map(\.row))
            #expect(!palette.results.isEmpty)
            #expect(palette.results.allSatisfy { $0.keywords.localizedStandardContains("Delivery") })

            // Cancel clears both results and rows.
            palette.cancel()
            #expect(palette.results.isEmpty)
            #expect(palette.rows.isEmpty)
        }
    }

    #if canImport(GhosttyKit)
    @Test func cancelRestoresOnlyAnAttachedEnabledTerminal() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let store = try #require(fixture.page)
            _ = NSApplication.shared
            let window = NSWindow(contentRect: .init(x: 0, y: 0, width: 600, height: 400),
                                  styleMask: [.titled], backing: .buffered, defer: false)
            defer { window.contentView = nil }
            store.window = window
            let terminal = GhosttyMetalView(terminal: .session("fixture", machineId: "local"))
            window.contentView?.addSubview(terminal)
            #expect(terminal.requestFocus())
            WorkAction.search.perform(store)
            window.makeFirstResponder(nil)
            store.switcher.cancel()
            #expect(window.firstResponder === terminal)
            WorkAction.search.perform(store)
            terminal.updateFocus(isFocused: false, isEnabled: false)
            store.switcher.cancel()
            #expect(window.firstResponder !== terminal)
            terminal.updateFocus(isFocused: true, isEnabled: true)
            WorkAction.search.perform(store)
            terminal.removeFromSuperview()
            store.switcher.cancel()
            #expect(window.firstResponder !== terminal)
        }
    }
    #endif
}
#endif
