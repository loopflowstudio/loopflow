#if os(macOS)
import AppKit
import SwiftUI
import Testing
@testable import Loopflow
@testable import LoopflowDesign
@testable import LoopflowMac

@MainActor
struct WorkPaletteShellTests {
    @Test func searchOpensModesCommandsAndVisitsDirectly() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let workWindow = try #require(fixture.page)
            let palette = workWindow.switcher
            let original = workWindow.canvas
            let visit = workWindow.restoringVisit.id
            #expect(WorkAction.search.perform(workWindow))
            #expect(palette.mode == .search && workWindow.restoringVisit.id == visit)
            palette.text = "companion workflow"
            palette.commit(in: workWindow)
            #expect(workWindow.restoringVisit.id == visit && workWindow.restoringVisit.target == .workflow())
            WorkAction.search.perform(workWindow)
            palette.text = "toggle sidebar"
            let collapsed = workWindow.state.sidebarCollapsed
            palette.commit(in: workWindow)
            #expect(workWindow.state.sidebarCollapsed != collapsed)
            WorkAction.search.perform(workWindow)
            palette.text = "Recent Visits"
            palette.commit(in: workWindow)
            #expect(palette.mode == .picker)
            palette.cancel()
            WorkAction.search.perform(workWindow)
            let session = try #require(workWindow.store.projection.retainedSessions.first {
                workWindow.store.projection.sessionStatus(at: $0)?.value.title == "Record one Run"
            })
            palette.text = session.id
            palette.commit(in: workWindow)
            #expect(workWindow.canvas == .session(machineId: session.machine, id: session.id))
            WorkAction.search.perform(workWindow)
            // The current Session and its Work share a title. Recency puts the Session first.
            palette.text = "Record one Run"
            #expect(palette.highlighted == workWindow.canvas)
            palette.move(1)
            #expect(palette.highlighted == original)
            palette.commit(in: workWindow)
            #expect(workWindow.canvas == original)
        }
    }

    @Test func abandonCommandNamesThePageAndDismissesBeforeConfirmation() async throws {
        try await withLiveFixture(WorkFixtureTransport(workCount: 7)) { window, fixture in
            let work = try #require(window.store.projection.catalog.first { $0.work.shortName == "fixture-4" }?.work)
            window.setScope(window.store.projection.scopeParent(of: work.id))
            window.navigate(to: .init(place: .work(work.id)))
            let before = window.sidebarEntries.map(\.id)
            try #require(before.contains(work.id))
            let palette = window.switcher
            WorkAction.search.perform(window)
            #expect(palette.rows.first?.title != "Abandon Work…")
            palette.text = "aban"
            let row = try #require(palette.rows.first)
            #expect(row.title == "Abandon Work…" && row.note == work.displayName)
            palette.commit(in: window)
            #expect(palette.mode == nil)
            try await awaitWorkChange { window.asking != nil }
            #expect(window.asking?.ending == .abandon)
            #expect(window.asking?.works.map(\.id) == [work.id])
            #expect(await fixture.triageWrites.isEmpty)

            WorkAction.search.perform(window)
            palette.text = "abandon"
            #expect(!palette.rows.contains { $0.title == "Abandon Work…" })
            palette.cancel()
            await window.answer(try #require(window.asking), with: nil)
            try await awaitWorkChange { window.store.projection.work(work.id) == nil }
            #expect(window.sidebarEntries.map(\.id) == before.filter { $0 != work.id })
            #expect(await fixture.triageWrites.map(\.work) == [work.id])
        }
    }

    @Test func abandonCommandRequiresAnEligibleWorkPage() async throws {
        let sample = try PortfolioFixture(largeCatalog: false) { records in
            records[3]["ended"] = ["at": 1, "reason": "completed"] as [String: Any]
        }
        try await withPalette(sample.snapshot) { window, palette in
            let places: [ViewAddress.Place] = [
                .portfolio, .work(sample.list.works[1].id), .work(sample.list.works[3].id), .work(WorkId("stale")),
                .workspace(machineId: "desk", id: WorkspaceId(rawValue: "ws_unbound")),
                .session(machineId: "desk", id: "session_unbound"),
            ]
            for place in places {
                window.navigate(to: .init(place: place))
                #expect(window.canvas == place)
                WorkAction.search.perform(window)
                palette.text = "abandon"
                #expect(!palette.rows.contains { $0.title == "Abandon Work…" })
                palette.cancel()
            }
        }
    }

    @Test func repositoryOffersOverviewAndReviewWithTheirOriginalShortcuts() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let window = try #require(fixture.page)
            let repository = WorkId("repo_cold")
            let place = ViewAddress.Place.work(repository)
            window.navigate(to: .init(place: place, target: .files))
            #expect(window.companion(for: place).shownTarget(for: window.companionWork) == .brief)
            #expect(!WorkAction.openFile.perform(window))
            #expect(!WorkAction.modes[1...3].contains { $0.perform(window) })
            #expect(CompanionMode.items(for: repository).map(\.help) == ["Overview (⌥⌘1)", "Review (⌥⌘5)"])
            #expect(WorkAction.modes[4].perform(window))
            #expect(window.restoringVisit.target == .review)
            WorkAction.search.perform(window)
            window.switcher.text = "companion"
            let commands = window.switcher.results.filter {
                if case .command = $0.destination { return true }
                return false
            }
            #expect(commands.map(\.row.title) == ["Overview", "Review"])
            #expect(commands.first?.row.symbol == CompanionMode.brief.symbol)
            window.switcher.text = "companion overview"
            window.switcher.commit(in: window)
            #expect(window.restoringVisit.target == .brief)
        }
    }

    @Test func unboundWorkspaceOpensFileSearchResults() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let workWindow = try #require(fixture.page)
            let report = try #require(workWindow.store.projection.unboundWorkspaces.first)
            workWindow.navigate(to: .init(place: .workspace(machineId: report.machine, id: report.value.id)))
            #expect(WorkAction.modes.filter { $0.enabled(workWindow) }.map(\.title) == ["Brief", "Changes", "Files"])
            #expect(WorkAction.openFile.enabled(workWindow))
            WorkAction.search.perform(workWindow)
            workWindow.switcher.text = "Transport.swift"
            await workWindow.switcher.findFiles(using: RegistryQuery(serve: { read in
                #expect(read == .workspaceFilesFind(report.value.id, machine: report.machine,
                                                    query: "Transport.swift", limit: 20))
                return ReadOutput(#"{"paths":["Sources/Transport.swift"],"truncated":false}"#)
            }))
            workWindow.switcher.commit(in: workWindow)
            #expect(workWindow.restoringVisit.target == .file(machineId: report.machine, workspace: report.value.id,
                                                              path: "Sources/Transport.swift", line: nil, revision: nil))
        }
    }

    @Test func fileSearchUsesTheCurrentCheckoutAndIgnoresStaleHits() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let workWindow = try #require(fixture.page)
            let palette = workWindow.switcher
            let place = workWindow.canvas
            let checkout = try #require(workWindow.store.projection.checkouts(for: place).first)
            workWindow.companion(for: place).checkout = checkout
            WorkAction.search.perform(workWindow)
            let query = RegistryQuery(serve: { read in
                guard case .workspaceFilesFind(let workspace, let machine, let term, let limit) = read else {
                    throw RegistryQueryError("Unexpected palette read")
                }
                #expect(workspace == checkout.workspace && machine == checkout.machine && limit == 20)
                if term == "stale" { await MainActor.run { palette.text = "Transport.swift" } }
                return ReadOutput("""
                    {"paths":["Sources/Transport.swift"],"truncated":false}
                    """)
            })
            palette.text = "stale"
            await palette.findFiles(using: query)
            #expect(palette.results.isEmpty)
            await palette.findFiles(using: query)
            palette.commit(in: workWindow)
            #expect(workWindow.canvas == place && workWindow.visitFocus == .companion)
            #expect(workWindow.restoringVisit.target == .file(machineId: checkout.machine, workspace: checkout.workspace,
                                                        path: "Sources/Transport.swift", line: nil, revision: nil))
        }
    }

    @Test func escapeRestoresTheOriginalTextFieldAndSelection() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let workWindow = try #require(fixture.page)
            _ = NSApplication.shared
            let window = NSWindow(contentRect: .init(x: 0, y: 0, width: 600, height: 400),
                                  styleMask: [.titled], backing: .buffered, defer: false)
            defer { window.contentView = nil }
            workWindow.nsWindow = window
            let draft = NSTextField(string: "Keep this draft")
            let search = NSTextField()
            window.contentView?.addSubview(draft)
            window.contentView?.addSubview(search)
            #expect(window.makeFirstResponder(draft))
            draft.currentEditor()?.selectedRange = NSRange(location: 5, length: 4)
            let monitor = WorkKeyMonitor.Coordinator(workWindow: workWindow)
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
            #expect(workWindow.switcher.mode == nil)

            WorkAction.search.perform(workWindow)
            #expect(window.makeFirstResponder(search))
            let current = try #require(workWindow.switcher.results.firstIndex {
                if case .visit(let address) = $0.destination { return address.place == workWindow.canvas }
                return false
            })
            workWindow.switcher.commit(current, in: workWindow)
            #expect(draft.currentEditor() === window.firstResponder)
        }
    }

    @Test func searchRowsStayInSyncWithResultsAndMatchCommandKeywords() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let workWindow = try #require(fixture.page)
            let palette = workWindow.switcher

            WorkAction.search.perform(workWindow)
            #expect(palette.results.count <= 80)
            #expect(palette.rows == palette.results.map(\.row))

            palette.text = "companion workflow"
            #expect(palette.rows == palette.results.map(\.row))
            #expect(palette.rows.first?.title == "Workflow")

            // Cancel clears both results and rows.
            palette.cancel()
            #expect(palette.results.isEmpty)
            #expect(palette.rows.isEmpty)
        }
    }

    #if canImport(GhosttyKit)
    @Test func cancelRestoresOnlyAnAttachedEnabledTerminal() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let workWindow = try #require(fixture.page)
            _ = NSApplication.shared
            let window = NSWindow(contentRect: .init(x: 0, y: 0, width: 600, height: 400),
                                  styleMask: [.titled], backing: .buffered, defer: false)
            defer { window.contentView = nil }
            workWindow.nsWindow = window
            let terminal = GhosttyMetalView(terminal: .session("fixture", machineId: "local"))
            window.contentView?.addSubview(terminal)
            #expect(terminal.requestFocus())
            WorkAction.search.perform(workWindow)
            window.makeFirstResponder(nil)
            workWindow.switcher.cancel()
            #expect(window.firstResponder === terminal)
            WorkAction.search.perform(workWindow)
            terminal.updateFocus(isFocused: false, isEnabled: false)
            workWindow.switcher.cancel()
            #expect(window.firstResponder !== terminal)
            terminal.updateFocus(isFocused: true, isEnabled: true)
            WorkAction.search.perform(workWindow)
            terminal.removeFromSuperview()
            workWindow.switcher.cancel()
            #expect(window.firstResponder !== terminal)
        }
    }
    #endif
}
#endif
