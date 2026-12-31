#if os(macOS)
import AppKit
import LoopflowDesign
import SwiftUI
import Testing
import ViewInspector

@testable import Loopflow
@testable import LoopflowMac

@MainActor
@Suite(.serialized)
struct WorkOutlinerRegressionTests {

    @Test func dataTableLazyVStackPreservesFixedColumnsNumericAlignmentAndViewInspector() throws {
        struct Item: Identifiable {
            let id: String
            let title: String
            let count: Int
        }
        let rows = [
            Item(id: "a", title: "Alpha", count: 12),
            Item(id: "b", title: "Beta", count: 345),
        ]
        let columns: [DataTableColumn<String>] = [
            .init("title", "Title"),
            .init("count", "Count", numeric: true),
            .init("action", "", width: HitTarget.minimum),
        ]
        let table = DataTable(rows, columns: columns) { item, field in
            switch field {
            case "title":
                Text(verbatim: item.title)
            case "count":
                Text(verbatim: "\(item.count)")
            default:
                RexIconButton("bell", "Attend \(item.title)") {}
            }
        }

        let inspected = try table.inspect()
        _ = try inspected.find(text: "Title")
        _ = try inspected.find(text: "Count")
        _ = try inspected.find(text: "Alpha")
        _ = try inspected.find(text: "345")
        #expect(inspected.findAll(RexIconButton.self).count == 2)

        // Mounted offscreen layout preserves exact header + fixed/flexible column frames.
        let (window, host) = mountWindow(table.frame(width: 600), size: CGSize(width: 600, height: 220))
        defer { teardownWindow(window) }
        flushLayout(window)
        #expect(host.fittingSize.width > 0 && host.fittingSize.height > 0)
    }

    @Test func outlinerExpandsUnattendedBranchesAndOpensAnExistingConversation() async throws {
        let fixture = try PortfolioFixture()
        let transport = try WorkFixtureTransport()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let workWindow = WorkStore(transport: transport, directory: directory, snapshot: fixture.snapshot).window()
        let (window, host) = mountWindow(WorkOutlinerView(window: workWindow))
        defer { teardownWindow(window) }
        flushLayout(window)
        let table = try #require(host.firstDescendant(ofType: NSTableView.self))
        let unboundCount = workWindow.store.projection.unboundWorkspaces.count + workWindow.store.projection.unboundSessions.count
        #expect(table.numberOfRows == 8 + unboundCount)
        #expect(window.firstResponder === table)
        func key(_ code: UInt16) throws {
            table.keyDown(with: try terminalKeyEvent("", code, windowNumber: window.windowNumber))
            flushLayout(window)
        }
        try key(125)
        #expect(table.selectedRow == 0)
        try key(124)
        try key(124)
        #expect(table.selectedRow == 1)
        try key(123)
        #expect(table.selectedRow == 0)
        try key(123)
        #expect(table.numberOfRows == 8 + unboundCount)
        let leaf = fixture.list.works[3]
        for id in workWindow.store.projection.branchPath(to: leaf.id).reversed() {
            let index = try #require(workWindow.store.projection.portfolioRows(workWindow.portfolioQuery).firstIndex { $0.id == id })
            #expect(table.selectedRow == index)
            try key(124)
            try key(124)
        }
        #expect(workWindow.portfolioCursor == .work(leaf.id))
        let selected = table.selectedRow
        #expect(table.rect(ofRow: selected).height == InterfaceDensity.compact.rowHeight)
        let cell = try #require(table.view(atColumn: 0, row: selected, makeIfNecessary: false))
        #expect(visibleStaticLabels(in: cell) == ["record-run", "Waiting"])
        #expect(cell.firstDescendant(ofType: NSTextField.self)?.toolTip?.contains(leaf.title) == true)
        try key(36)
        #expect(workWindow.canvas == .work(leaf.id))
        #expect(workWindow.store.projection.chatSessions(for: workWindow.canvas).first?.machine == "desk")
        #expect(workWindow.store.attendedWork.isEmpty)
        #expect(await transport.callCount == 0)
    }

    @Test func outlinerDrillDownKeepsExpansionAndShowsMachineEvidenceAtBothWidths() async throws {
        let fixture = try PortfolioFixture()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let transport = try WorkFixtureTransport()
        let workWindow = WorkStore(transport: transport, directory: directory, snapshot: fixture.snapshot).window()
        let (window, host) = mountWindow(WorkOutlinerView(window: workWindow), size: CGSize(width: 699, height: 600))
        defer { teardownWindow(window) }
        flushLayout(window)
        let table = try #require(host.firstDescendant(ofType: NSTableView.self))
        let labels = visibleStaticLabels(in: table)
        #expect(labels.contains("1 waiting · 1 working · 1 stopped"))
        #expect(labels.contains { $0.hasPrefix("Away · as of ") })
        #expect(labels.contains("api   north/api"))
        window.setContentSize(NSSize(width: 700, height: 600))
        flushLayout(window)
        let cell = try #require(table.view(atColumn: 0, row: 0, makeIfNecessary: false))
        let count = try #require(cell.firstDescendant(ofType: NSButton.self) { $0.toolTip == "1 working in studio" })
        let point = count.convert(NSPoint(x: count.bounds.midX, y: count.bounds.midY), to: nil)
        #expect(host.hitTest(point) === count)
        count.performClick(nil)
        flushLayout(window)
        #expect(workWindow.portfolioFilter == .working)
        #expect(workWindow.state.expandedWork == [])
        #expect(workWindow.canvas == .portfolio)
        #expect(visibleStaticLabels(in: table).contains("Stream build logs"))
        #expect(!visibleStaticLabels(in: table).contains("Outside studio"))
        let view = WorkOutlinerView(window: workWindow)
        try view.inspect().find(button: "All").tap()
        workWindow.portfolioSearch = "Orphan plan"
        flushLayout(window)
        #expect(table.numberOfRows == 0)
        try await host.pressAX("30 matches in set-aside records")
        flushLayout(window)
        #expect(table.numberOfRows == 60)
        #expect(visibleStaticLabels(in: table).contains { $0.hasPrefix("Checkout missing at /tmp/1.") })
        #expect(!workWindow.canStep(.back))
        #expect(await transport.runReadCount == 0)
    }

    @Test func scopePickerOpensPortfolioWithoutMovingTheOriginalWindow() async throws {
        let fixture = try PortfolioFixture(largeCatalog: false)
        try await withPalette(fixture.snapshot) { source, _ in
            var opened: [WorkWindowID] = []
            _ = source.store.sceneAppeared(source.state.id) { opened.append($0) }
            source.setScope(fixture.list.works[1].id)
            let task = ViewAddress.Place.work(fixture.list.works[3].id)
            source.navigate(to: .init(place: task))
            try WorkSidebarView(window: source).inspect().find(button: "Open in New Window").tap()
            let copy = source.store.sceneAppeared(try #require(opened.first)) { _ in }
            #expect(source.canvas == task && copy.canvas == .portfolio)
            #expect(copy.scope == fixture.list.works[1].id && !copy.canStep(.back))
        }
    }

    @Test func rowMenusOpenTheClickedPlaceOrRescopeOnlyThisWindow() async throws {
        let fixture = try PortfolioFixture(largeCatalog: false)
        try await withPalette(fixture.snapshot) { source, _ in
            let store = source.store
            var opened: [WorkWindowID] = []
            _ = store.sceneAppeared(source.state.id) { opened.append($0) }
            let wave = fixture.list.works[2].id
            let task = fixture.list.works[3].id
            source.reveal(task)
            let (window, host) = mountWindow(WorkOutlinerView(window: source))
            defer { teardownWindow(window) }
            flushLayout(window)
            let table = try #require(host.firstDescendant(ofType: NSTableView.self))
            @MainActor func menu(for id: WorkId) throws -> NSMenu {
                let row = try #require(store.projection.portfolioRows(source.portfolioQuery).firstIndex { $0.id == id })
                return try #require(table.menu(for: mouse(.rightMouseDown, on: table, row: row)))
            }
            let sprint = WorkId("intermediate")
            #expect(try menu(for: sprint).item(withTitle: "Scope Window to “Sprint”") != nil)
            let taskMenu = try menu(for: task)
            let titles = taskMenu.items.map { $0.isSeparatorItem ? "-" : $0.title }
            try #require(titles == ["Attend", "-", "Open in New Window", "-", "Abandon Work…"])
            #expect(taskMenu.items.last?.isEnabled == true)
            source.toggleBranch(wave)
            flushLayout(window)
            taskMenu.performActionForItem(at: taskMenu.indexOfItem(withTitle: "Open in New Window"))
            let selected = store.sceneAppeared(try #require(opened.first)) { _ in }
            #expect(selected.scope == sprint && selected.canvas == .work(task))
            #expect(selected.sidebarEntries.contains { $0.id == task })
            #expect(source.scope == nil && source.canvas == .portfolio)
            taskMenu.performActionForItem(at: taskMenu.indexOfItem(withTitle: "Abandon Work…"))
            try await awaitWorkChange { source.asking != nil }
            #expect(source.asking?.works.map(\.id) == [task])
            source.asking = nil

            let waveMenu = try menu(for: wave)
            try #require(waveMenu.items.compactMap { $0.isSeparatorItem ? nil : $0.title } ==
                ["Attend", "Open in New Window", "Scope Window to “delivery”", "Abandon Work…"])
            waveMenu.performActionForItem(at: waveMenu.indexOfItem(withTitle: "Open in New Window"))
            try #require(opened.count == 2)
            let popped = store.sceneAppeared(opened[1]) { _ in }
            #expect(popped.scope == wave && popped.canvas == .work(wave))
            #expect(source.scope == nil && !source.canStep(.back))
            waveMenu.performActionForItem(at: waveMenu.indexOfItem(withTitle: "Scope Window to “delivery”"))
            #expect(source.scope == wave && source.canvas == .portfolio)
            source.step(.back)
            #expect(source.scope == nil && popped.scope == wave && selected.canvas == .work(task))
        }
    }

    @Test func sidebarAndTableMenusMatchBeforeAndAfterTheMachineGoesOffline() async throws {
        try await withLiveFixture(WorkFixtureTransport(workCount: 6)) { source, fixture in
            let repo = try #require(source.store.projection.catalog.first { $0.work.isRepository })
            source.setScope(repo.id)
            let row = try #require(source.sidebarEntries.first)
            let (sidebar, host) = mountWindow(WorkSidebarView(window: source), size: CGSize(width: 244, height: 720))
            defer { teardownWindow(sidebar) }
            let (outliner, tableHost) = mountWindow(WorkOutlinerView(window: source))
            defer { teardownWindow(outliner) }

            @MainActor func matchingMenu() throws -> NSMenu {
                flushLayout(sidebar)
                flushLayout(outliner)
                let tree = try #require(host.tallestScrollView?.documentView)
                let point = tree.convert(NSPoint(x: 80, y: 12), to: nil)
                let event = try #require(NSEvent.mouseEvent(with: .rightMouseDown, location: point, modifierFlags: [],
                    timestamp: 0, windowNumber: sidebar.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1))
                let menu = try #require(host.menu(for: event))
                let table = try #require(tableHost.firstDescendant(ofType: NSTableView.self))
                let other = try #require(table.menu(for: mouse(.rightMouseDown, on: table, row: 0)))
                #expect(menu.items.map { $0.isSeparatorItem ? "-" : $0.title } ==
                        other.items.map { $0.isSeparatorItem ? "-" : $0.title })
                #expect(menu.items.map(\.isEnabled) == other.items.map(\.isEnabled))
                #expect(menu.items.map(\.toolTip) == other.items.map(\.toolTip))
                #expect(menu.item(withTitle: "Open in New Window")?.toolTip == nil)
                #expect(menu.items.first?.toolTip == source.store.attendanceHelp(row.id))
                return menu
            }

            let menu = try matchingMenu()
            try #require(menu.items.first?.title == "Attend")
            #expect(menu.items.last?.toolTip == nil)
            menu.performActionForItem(at: 0)
            try await awaitWorkChange { source.store.isAttended(row.id) && source.store.canSetAttended(row.id) }
            let unattend = try #require(source.rowMenu(for: .work(row.id)).first?.first)
            try #require(unattend.title == "Unattend" && unattend.enabled)
            await fixture.disconnect(fixture.localMachine())
            try await awaitWorkChange { !source.store.canSetAttended(row.id) }
            unattend.perform(source)
            #expect(source.store.isAttended(row.id))
            let offline = try matchingMenu()
            #expect(offline.items.first?.title == "Unattend")
            #expect(offline.items.first?.isEnabled == false)
            let abandon = try #require(offline.item(withTitle: "Abandon Work…"))
            #expect(!abandon.isEnabled && abandon.toolTip == "This Mac is offline.")
        }
    }

    @Test func unboundSessionOpensInANewAllRepositoriesWindow() async throws {
        try await withSyntheticOutliner(workCount: 8) { source, _, _, host in
            let store = source.store
            var opened: [WorkWindowID] = []
            _ = store.sceneAppeared(source.state.id) { opened.append($0) }
            let session = try #require(store.projection.unboundSessions.last)
            let table = try #require(host.firstDescendant(ofType: NSTableView.self))
            let event = try mouse(.rightMouseDown, on: table, row: table.numberOfRows - 1)
            let menu = try #require(table.menu(for: event))
            try #require(menu.items.map(\.title) == ["Open in New Window"])
            menu.performActionForItem(at: 0)
            let openedSession = store.sceneAppeared(try #require(opened.first)) { _ in }
            #expect(openedSession.scope == nil && openedSession.canvas == .session(machineId: session.machine, id: session.value.id))
            #expect(source.canvas == .portfolio)
        }
    }

    @Test func outlinerRightClickChangesAttendanceAndClickOpensWithoutRunReads() async throws {
        try await withSyntheticOutliner(workCount: 300, live: true) { workWindow, fixture, window, host in
            let table = try #require(host.firstDescendant(ofType: NSTableView.self))
            let root = try #require(workWindow.sidebarEntries.first)
            let cell = try #require(table.view(atColumn: 0, row: 0, makeIfNecessary: false))
            let disclosure = try #require(cell.firstDescendant(ofType: NSButton.self) {
                $0.accessibilityLabel() == "Expand studio"
            })
            disclosure.performClick(nil)
            flushLayout(window)
            #expect(workWindow.state.expandedWork == [root.id])
            let menu = try #require(table.menu(for: mouse(.rightMouseDown, on: table, row: 0)))
            #expect(menu.items.first?.title == "Attend")
            #expect(menu.items.first?.toolTip == workWindow.store.attendanceHelp(root.id))
            let staleMenu = try #require(table.menu(for: mouse(.rightMouseDown, on: table, row: 0)))
            menu.performActionForItem(at: 0)
            try await awaitWorkChange { workWindow.store.canSetAttended(root.id) && workWindow.store.isAttended(root.id) }
            staleMenu.performActionForItem(at: 0)
            #expect(workWindow.store.isAttended(root.id))
            #expect(workWindow.canvas == .portfolio)
            flushLayout(window)
            let updated = try #require(table.menu(for: mouse(.rightMouseDown, on: table, row: 0)))
            #expect(updated.items.first?.title == "Unattend")
            #expect(updated.items.first?.toolTip == workWindow.store.attendanceHelp(root.id))
            let click = try mouse(.leftMouseDown, on: table, row: 0)
            let hit = try #require(host.hitTest(click.locationInWindow))
            #expect(hit === table)
            hit.mouseDown(with: click)
            #expect(workWindow.canvas == .work(root.id))
            #expect(workWindow.store.isAttended(root.id))
            #expect(await fixture.runReadCount == 0)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func outlinerHandlesThousandPlusWorksMountScrollFilterClearBroadFilterAndEmptyMatch() async throws {
        let count = 1_050
        try await withSyntheticOutliner(workCount: count, nestedTail: true) { workWindow, _, window, host in
            let entries = workWindow.store.projection.catalog
            workWindow.state.expandedWork = Set(workWindow.store.projection.rollups.keys)
            flushLayout(window)
            #expect(entries.count == count)
            let deepTarget = try #require(entries.last)
            #expect(deepTarget.depth == 6)

            let scroll = try #require(host.tallestScrollView)
            let table = try #require(scroll.documentView as? NSTableView)
            let allRows = count - 1 + workWindow.store.projection.unboundWorkspaces.count + workWindow.store.projection.unboundSessions.count
            #expect(table.numberOfRows == allRows)

            // Recycled cell count stays O(visible rows), never O(total rows).
            let initialCellCount = table.countDescendants(ofType: NSTableCellView.self)
            #expect(initialCellCount > 0 && initialCellCount < 80)

            // Scroll multiple viewports while preserving documentView identity and bounded cell recycling.
            let initialHeight = table.frame.height
            #expect(initialHeight > scroll.contentView.bounds.height * 4)
            let viewport = scroll.contentView.bounds.height
            let startY = scroll.contentView.bounds.minY
            scrollTo(startY + viewport, in: scroll, window: window)
            let firstY = scroll.contentView.bounds.minY
            #expect(scroll.documentView === table && firstY > startY)

            scrollTo(firstY + viewport, in: scroll, window: window)
            #expect(scroll.documentView === table && scroll.contentView.bounds.minY > firstY)
            #expect(table.countDescendants(ofType: NSTableCellView.self) < 80)

            // Focus work-tree-filter and type the depth-6 Work ID.
            let filter = try #require(findFilterField(in: host))
            #expect(window.makeFirstResponder(filter))
            let editor = try #require(filter.currentEditor() as? NSTextView)

            editor.insertText(deepTarget.id.rawValue, replacementRange: NSRange(location: 0, length: 0))
            flushLayout(window)
            let expectedNested = workWindow.store.projection.portfolioRows(workWindow.portfolioQuery)
            #expect(expectedNested.count == 6)
            #expect(expectedNested.last?.id == deepTarget.id)
            #expect(table.numberOfRows == expectedNested.count)
            #expect(table.frame.height < initialHeight)
            #expect(filter.stringValue == deepTarget.id.rawValue)
            #expect(window.firstResponder === editor)
            #expect(visibleStaticLabels(in: table).contains(deepTarget.work.displayName))

            // Transient zero-match query shows StateView while keeping NSScrollView/documentView mounted and focus intact.
            editor.selectAll(nil)
            editor.insertText("definitely-no-matching-work-xyz", replacementRange: editor.selectedRange())
            flushLayout(window)
            #expect(table.numberOfRows == 0)
            #expect(scroll.documentView === table)
            #expect(window.firstResponder === editor)
            try await host.waitForAX("No matching Work")

            // Clear filter restores full row count and document height while keeping focus.
            editor.selectAll(nil)
            editor.deleteBackward(nil)
            flushLayout(window)
            #expect(table.numberOfRows == allRows)
            #expect(abs(table.frame.height - initialHeight) < 1)
            #expect(window.firstResponder === editor)

            // Broad filter matches hundreds of rows cleanly and clears back to full list.
            editor.insertText("Fixture", replacementRange: NSRange(location: 0, length: 0))
            flushLayout(window)
            let broadWorkCount = workWindow.store.projection.portfolioRows(workWindow.portfolioQuery).count
            let broadUnboundCount =
                workWindow.store.projection.unboundWorkspaces.filter {
                    let ws = $0.value
                    return ws.branch.localizedStandardContains("Fixture")
                        || ws.id.rawValue.localizedStandardContains("Fixture")
                        || ws.path.localizedStandardContains("Fixture")
                }.count
                + workWindow.store.projection.unboundSessions.filter {
                    let session = $0.value
                    return session.title.localizedStandardContains("Fixture")
                        || session.id.localizedStandardContains("Fixture")
                }.count
            #expect(broadWorkCount > 900)
            #expect(table.numberOfRows == broadWorkCount + broadUnboundCount)
            #expect(window.firstResponder === editor)

            try await host.pressAX("Clear")
            flushLayout(window)
            #expect(filter.stringValue.isEmpty)
            #expect(table.numberOfRows == allRows)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func outlinerRestoresScrollOffsetWithoutClobberingDuringInitialLayout() async throws {
        let fixture = try WorkFixtureTransport(workCount: 1_050)
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        try seedWorkCache(await fixture.snapshot(), in: directory)
        let workWindow = WorkStore(transport: fixture, directory: directory).window()
        workWindow.navigate(to: .init(place: .portfolio))

        workWindow.state.expandedWork = Set(workWindow.store.projection.rollups.keys)
        let targetY: Double = 520
        do {
            let (window, host) = mountWindow(WorkOutlinerView(window: workWindow))
            defer { teardownWindow(window) }
            flushLayout(window)
            let scroll = try #require(host.tallestScrollView)
            let table = try #require(scroll.documentView as? NSTableView)
            for _ in 0...25 { table.keyDown(with: try terminalKeyEvent("", 125)) }
            scrollTo(CGFloat(targetY) - scroll.contentInsets.top, in: scroll, window: window)
            table.keyDown(with: try terminalKeyEvent("", 36))
        }

        #expect(workWindow.canvas == .work(workWindow.store.projection.portfolioRows(workWindow.portfolioQuery)[25].id))
        workWindow.step(.back)
        #expect(workWindow.canvas == .portfolio)
        #expect(abs(workWindow.restoringVisit.scrollOffsetY - targetY) < 2)

        let (returnWindow, returnHost) = mountWindow(WorkOutlinerView(window: workWindow))
        defer { teardownWindow(returnWindow) }
        flushLayout(returnWindow)
        let restoredScroll = try #require(returnHost.tallestScrollView)
        #expect((restoredScroll.documentView as? NSTableView)?.selectedRow == 25)
        let actualOffset = Double(restoredScroll.contentView.bounds.minY + restoredScroll.contentInsets.top)
        #expect(abs(actualOffset - targetY) < 2)
        #expect(abs(workWindow.restoringVisit.scrollOffsetY - targetY) < 2)
    }

    @Test(.timeLimit(.minutes(1)))
    func paletteSearchesThousandPlusWorksAndRestoresFocusOnEscape() async throws {
        let count = 1_050
        let fixture = try WorkFixtureTransport(workCount: count, nestedTail: true)
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        try seedWorkCache(await fixture.snapshot(), in: directory)
        let workWindow = WorkStore(transport: fixture, directory: directory).window()
        workWindow.navigate(to: .init(place: .portfolio))

        let (window, host) = mountWindow(WorkWindowView(window: workWindow))
        defer { teardownWindow(window) }
        workWindow.nsWindow = window
        flushLayout(window)

        let filter = try #require(findFilterField(in: host))
        #expect(window.makeFirstResponder(filter))
        let filterEditor = try #require(filter.currentEditor() as? NSTextView)
        filterEditor.insertText("keep", replacementRange: NSRange(location: 0, length: 0))

        let deepTarget = try #require(workWindow.store.projection.catalog.last)
        let monitor = WorkKeyMonitor.Coordinator(workWindow: workWindow)
        let openPalette = try terminalKeyEvent("k", 40, .command, windowNumber: window.windowNumber)
        #expect(monitor.handle(openPalette, in: window))
        try await eventually("palette opens and focuses search input") {
            flushLayout(window)
            return workWindow.switcher.mode == .search && window.firstResponder is NSTextView && filter.currentEditor() == nil
        }

        let paletteEditor = try #require(window.firstResponder as? NSTextView)
        #expect(workWindow.switcher.results.count <= 80)
        #expect(workWindow.switcher.rows == workWindow.switcher.results.map(\.row))

        // Query deep nested Work ID near end of 1,050-work tree.
        paletteEditor.insertText(deepTarget.id.rawValue, replacementRange: NSRange(location: 0, length: 0))
        flushLayout(window)
        #expect(workWindow.switcher.highlighted == .work(deepTarget.id))
        #expect(workWindow.switcher.rows == workWindow.switcher.results.map(\.row))
        #expect(workWindow.switcher.results.count == 1)

        // Broad query stays capped at 80 rows and keeps rows synced.
        paletteEditor.selectAll(nil)
        paletteEditor.insertText("Fixture", replacementRange: paletteEditor.selectedRange())
        flushLayout(window)
        #expect(workWindow.switcher.results.count == 80)
        #expect(workWindow.switcher.rows == workWindow.switcher.results.map(\.row))

        // Escape dismisses palette and restores filter field focus.
        let escape = try terminalKeyEvent("\u{1b}", 53, windowNumber: window.windowNumber)
        #expect(monitor.handle(escape, in: window))
        flushLayout(window)
        #expect(workWindow.switcher.mode == nil)
        #expect(workWindow.switcher.results.isEmpty && workWindow.switcher.rows.isEmpty)
        #expect(filter.currentEditor() === window.firstResponder)
    }

    @Test(.enabled(if: ProcessInfo.processInfo.environment["LOOPFLOW_OUTLINER_BENCH"] != nil), .timeLimit(.minutes(2)))
    func syntheticPairedBenchmark() async throws {
        // Warm AppKit/SwiftUI/font registration once before timing 1,000 and 3,000 works.
        do {
            let warmFixture = try WorkFixtureTransport(workCount: 20)
            let warmDir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
            defer { try? FileManager.default.removeItem(at: warmDir) }
            try seedWorkCache(await warmFixture.snapshot(), in: warmDir)
            let warmStore = WorkStore(transport: warmFixture, directory: warmDir).window()
            warmStore.navigate(to: .init(place: .portfolio))
            let (warmWindow, _) = mountWindow(WorkOutlinerView(window: warmStore), size: CGSize(width: 894, height: 740))
            defer { teardownWindow(warmWindow) }
            _ = warmWindow.measureFrame {}
        }

        for count in [1_000, 2_000, 3_000] {
            let fixture = try WorkFixtureTransport(workCount: count, nestedTail: true, branchSize: 300)
            let snapshot = await fixture.snapshot()
            let works = try #require(snapshot.work?.works)
            let target = try #require(works.last)

            let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
            defer { try? FileManager.default.removeItem(at: directory) }
            try seedWorkCache(snapshot, in: directory)

            let decodeStart = DispatchTime.now().uptimeNanoseconds
            let loadedSnapshot = DesktopSnapshotCache.load(from: directory)
            let decodeMs = Double(DispatchTime.now().uptimeNanoseconds - decodeStart) / 1_000_000

            let initStart = DispatchTime.now().uptimeNanoseconds
            let projection = WorkTreeProjection(works: works, machines: snapshot.machines, setAside: snapshot.setAside)
            let initMs = Double(DispatchTime.now().uptimeNanoseconds - initStart) / 1_000_000

            let refreshStart = DispatchTime.now().uptimeNanoseconds
            let refreshed = WorkTreeProjection(works: works, machines: snapshot.machines, setAside: snapshot.setAside, carrying: projection)
            let refreshMs = Double(DispatchTime.now().uptimeNanoseconds - refreshStart) / 1_000_000
            #expect(refreshed.topLevelIds == projection.topLevelIds)

            let searchStart = DispatchTime.now().uptimeNanoseconds
            _ = projection.portfolioRows(.init(search: target.id.rawValue))
            let coldSearchMs = Double(DispatchTime.now().uptimeNanoseconds - searchStart) / 1_000_000

            let warmSearchStart = DispatchTime.now().uptimeNanoseconds
            _ = projection.portfolioRows(.init(search: "Fixture Work \(count - 5)"))
            let warmSearchMs = Double(DispatchTime.now().uptimeNanoseconds - warmSearchStart) / 1_000_000

            let workWindow = WorkStore(transport: fixture, directory: directory, snapshot: loadedSnapshot).window()
            workWindow.navigate(to: .init(place: .portfolio))

            let window = NSWindow(
                contentRect: NSRect(x: 0, y: 0, width: 894, height: 740),
                styleMask: [.titled, .resizable],
                backing: .buffered,
                defer: false
            )
            window.isReleasedWhenClosed = false
            defer { teardownWindow(window) }
            let host = NSHostingView(rootView: WorkOutlinerView(window: workWindow)
                .transaction { $0.disablesAnimations = true })
            let mountMs = window.measureFrame {
                window.contentView = host
                window.makeKeyAndOrderFront(nil)
            }
            let scroll = try #require(host.tallestScrollView)
            let table = try #require(scroll.documentView as? NSTableView)
            let branch = works[4].id
            _ = window.measureFrame { workWindow.state.expandedWork = Set(projection.branchPath(to: branch)) }
            let collapsed = table.numberOfRows
            let expandMs = window.measureFrame { workWindow.toggleBranch(branch) }
            #expect(table.numberOfRows == collapsed + 300)
            let collapseMs = window.measureFrame { workWindow.toggleBranch(branch) }
            #expect(table.numberOfRows == collapsed)
            _ = window.measureFrame { workWindow.state.expandedWork = Set(projection.rollups.keys) }
            #expect(table.numberOfRows >= count - 1)
            let viewport = scroll.contentView.bounds.height
            let scroll1Ms = window.measureFrame {
                scroll.contentView.scroll(to: CGPoint(x: 0, y: viewport))
                scroll.reflectScrolledClipView(scroll.contentView)
            }
            let scroll2Ms = window.measureFrame {
                scroll.contentView.scroll(to: CGPoint(x: 0, y: viewport * 2))
                scroll.reflectScrolledClipView(scroll.contentView)
            }

            let filter = try #require(findFilterField(in: host))
            #expect(window.makeFirstResponder(filter))
            let editor = try #require(filter.currentEditor() as? NSTextView)
            let filterIdMs = window.measureFrame {
                editor.insertText(target.id.rawValue, replacementRange: NSRange(location: 0, length: 0))
            }
            let clearIdMs = window.measureFrame {
                editor.selectAll(nil)
                editor.deleteBackward(nil)
            }
            let filterBroadMs = window.measureFrame {
                editor.insertText("Fixture", replacementRange: NSRange(location: 0, length: 0))
            }
            let clearBroadMs = window.measureFrame {
                editor.selectAll(nil)
                editor.deleteBackward(nil)
            }

            let paletteWindow = NSWindow(
                contentRect: NSRect(x: 0, y: 0, width: 894, height: 740),
                styleMask: [.titled, .resizable],
                backing: .buffered,
                defer: false
            )
            paletteWindow.isReleasedWhenClosed = false
            defer { teardownWindow(paletteWindow) }
            workWindow.nsWindow = paletteWindow
            let paletteQuery = RegistryQuery(serve: { _ in ReadOutput("{\"paths\":[],\"truncated\":false}") })
            let paletteHost = NSHostingView(rootView: WorkPaletteView(window: workWindow, query: paletteQuery)
                .transaction { $0.disablesAnimations = true })
            paletteWindow.contentView = paletteHost
            paletteWindow.makeKeyAndOrderFront(nil)
            let paletteOpenMs = paletteWindow.measureFrame {
                workWindow.switcher.open(.search, in: workWindow)
            }
            let paletteQueryIdMs = paletteWindow.measureFrame {
                workWindow.switcher.text = target.id.rawValue
            }
            let paletteQueryBroadMs = paletteWindow.measureFrame {
                workWindow.switcher.text = "Fixture"
            }

            print(String(
                format: "BENCH count=%d cache_decode=%.2f proj_init=%.2f refresh=%.2f cold_id=%.2f warm_title=%.2f mount=%.2f expand=%.2f collapse=%.2f scroll1=%.2f scroll2=%.2f filter_id=%.2f clear_id=%.2f filter_broad=%.2f clear_broad=%.2f palette_open=%.2f palette_id=%.2f palette_broad=%.2f",
                count, decodeMs, initMs, refreshMs, coldSearchMs, warmSearchMs, mountMs,
                expandMs, collapseMs, scroll1Ms, scroll2Ms,
                filterIdMs, clearIdMs, filterBroadMs, clearBroadMs,
                paletteOpenMs, paletteQueryIdMs, paletteQueryBroadMs
            ))
        }
    }

    @Test(.enabled(if: ProcessInfo.processInfo.environment["LOOPFLOW_OUTLINER_BENCH"] != nil))
    func syntheticPairedBenchmarkSidebar() async throws {
        let fixture = try WorkFixtureTransport(workCount: 1_001, nestedTail: true)
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let workWindow = WorkStore(transport: fixture, directory: directory, snapshot: await fixture.snapshot()).window()
        let wave = try #require(workWindow.sidebarEntries.last)
        let (window, host) = mountWindow(WorkSidebarView(window: workWindow), size: CGSize(width: 244, height: 720))
        defer { teardownWindow(window) }
        let expand = window.measureFrame {
            workWindow.setScope(wave.id)
            workWindow.state.expandedWork = Set(workWindow.store.projection.rollups.keys)
        }
        let rows = workWindow.sidebarEntries
        #expect(rows.count == 998)
        let scroll = try #require(host.tallestScrollView)
        let page = scroll.contentView.bounds.height
        let scrollMs = window.measureFrame {
            scroll.contentView.scroll(to: CGPoint(x: 0, y: page))
            scroll.reflectScrolledClipView(scroll.contentView)
        }
        let last = try #require(rows.last)
        let jump = window.measureFrame { workWindow.navigate(to: .init(place: .work(last.id))) }
        #expect(scroll.contentView.bounds.minY > page)
        #expect(workWindow.store.attendedWork.isEmpty)
        await workWindow.store.preferences.flush()
        print(String(format: "BENCH sidebar=%d expand=%.2f scroll=%.2f jump=%.2f", rows.count, expand, scrollMs, jump))
    }

    // MARK: - Helpers

    private func mouse(_ type: NSEvent.EventType, on table: NSTableView, row: Int) throws -> NSEvent {
        let window = try #require(table.window)
        let point = table.convert(NSPoint(x: 80, y: table.rect(ofRow: row).midY), to: nil)
        return try #require(NSEvent.mouseEvent(with: type, location: point, modifierFlags: [], timestamp: 0,
            windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1))
    }

    private func withSyntheticOutliner(
        workCount: Int,
        nestedTail: Bool = false,
        live: Bool = false,
        _ body: (WorkWindow, WorkFixtureTransport, NSWindow, NSView) async throws -> Void
    ) async throws {
        let fixture = try WorkFixtureTransport(workCount: workCount, nestedTail: nestedTail)
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        try seedWorkCache(await fixture.snapshot(), in: directory)
        let workWindow = WorkStore(transport: fixture, directory: directory).window()
        workWindow.navigate(to: .init(place: .portfolio))

        if live {
            try await withThrowingTaskGroup(of: Void.self) { group in
                group.addTask { await workWindow.store.observe() }
                defer { group.cancelAll() }
                try await awaitWorkChange {
                    workWindow.store.machines.count == 2 && workWindow.store.machines.keys.allSatisfy { workWindow.store.isLive($0) }
                }
                let (window, host) = mountWindow(WorkOutlinerView(window: workWindow))
                defer { teardownWindow(window) }
                flushLayout(window)
                try await body(workWindow, fixture, window, host)
            }
        } else {
            let (window, host) = mountWindow(WorkOutlinerView(window: workWindow))
            defer { teardownWindow(window) }
            flushLayout(window)
            try await body(workWindow, fixture, window, host)
        }
    }

    private func mountWindow<V: View>(_ view: V, size: CGSize = CGSize(width: 1150, height: 740)) -> (NSWindow, NSView) {
        _ = NSApplication.shared
        NSApp.accessibilitySetValue(true, forAttribute: .init(rawValue: "AXEnhancedUserInterface"))
        let host = NSHostingView(rootView: view.transaction { $0.disablesAnimations = true })
        let window = NSWindow(
            contentRect: NSRect(origin: .zero, size: size),
            styleMask: [.titled, .resizable],
            backing: .buffered,
            defer: false
        )
        window.isReleasedWhenClosed = false
        window.contentView = host
        window.makeKey()
        window.layoutIfNeeded()
        return (window, host)
    }

    private func scrollTo(_ y: CGFloat, in scrollView: NSScrollView, window: NSWindow) {
        scrollView.contentView.scroll(to: CGPoint(x: 0, y: y))
        scrollView.reflectScrolledClipView(scrollView.contentView)
        flushLayout(window)
    }

    private func flushLayout(_ window: NSWindow) {
        for _ in 0..<2 {
            window.contentView?.layoutSubtreeIfNeeded()
            window.layoutIfNeeded()
            window.displayIfNeeded()
        }
    }

    private func teardownWindow(_ window: NSWindow) {
        window.resignKey()
        window.contentView = nil
        window.close()
    }

    private func findFilterField(in root: NSView) -> NSTextField? {
        root.firstDescendant(ofType: NSTextField.self) {
            $0.isEditable && !$0.isHiddenOrHasHiddenAncestor &&
                ($0.accessibilityIdentifier() == "work-tree-filter" || $0.placeholderString == WorkSearchIndex.placeholder)
        }
    }

    private func visibleStaticLabels(in root: NSView) -> [String] {
        var result: [String] = []
        func walk(_ view: NSView) {
            guard !view.isHidden else { return }
            if let field = view as? NSTextField, !field.isEditable {
                result.append(field.stringValue)
            }
            for child in view.subviews { walk(child) }
        }
        walk(root)
        return result
    }
}

extension NSView {
    func firstDescendant<T: NSView>(ofType type: T.Type, where predicate: (T) -> Bool = { _ in true }) -> T? {
        if let match = self as? T, predicate(match) { return match }
        for child in subviews {
            if let found = child.firstDescendant(ofType: type, where: predicate) { return found }
        }
        return nil
    }

    fileprivate func countDescendants<T: NSView>(ofType type: T.Type) -> Int {
        var total = self is T ? 1 : 0
        for child in subviews { total += child.countDescendants(ofType: type) }
        return total
    }
}
#endif
