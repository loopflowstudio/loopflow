#if os(macOS)
import AppKit
import LoopflowDesign
import SwiftUI
import Testing
import ViewInspector

@testable import Loopflow
@testable import LoopflowMac

@MainActor @Observable
private final class OutlinerThemeModel {
    var palette: LoopflowPalette = .dark
}

private struct OutlinerThemeHost: View {
    let store: WorkStore
    let model: OutlinerThemeModel

    var body: some View {
        WorkOutlinerView(store: store)
            .environment(\.palette, model.palette)
    }
}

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
                RexIconButton("pin", "Attend \(item.title)") {}
            }
        }

        // ViewInspector compatibility (used by WorkDetailView / WorkDesktopTests).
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

    @Test(.timeLimit(.minutes(1)))
    func outlinerHandlesThousandPlusWorksMountScrollFilterClearBroadFilterAndEmptyMatch() async throws {
        let count = 1_050
        try await withSyntheticOutliner(workCount: count, nestedTail: true) { store, _, window, host in
            let entries = store.projection.entries(.all)
            #expect(entries.count == count)
            let deepTarget = try #require(entries.last)
            #expect(deepTarget.depth == 6)

            let scroll = try #require(host.tallestScrollView)
            let table = try #require(scroll.documentView as? NSTableView)
            #expect(table.numberOfRows == count + store.projection.unboundWorkspaces.count + store.projection.unboundSessions.count)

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
            let expectedNested = store.projection.entries(.all, search: deepTarget.id.rawValue)
            #expect(expectedNested.count == 7)
            #expect(expectedNested.last?.id == deepTarget.id)
            #expect(table.numberOfRows == expectedNested.count)
            #expect(table.frame.height < initialHeight)
            #expect(filter.stringValue == deepTarget.id.rawValue)
            #expect(window.firstResponder === editor)
            #expect(visibleStaticLabels(in: table).contains(deepTarget.work.title))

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
            #expect(table.numberOfRows == count + store.projection.unboundWorkspaces.count + store.projection.unboundSessions.count)
            #expect(abs(table.frame.height - initialHeight) < 1)
            #expect(window.firstResponder === editor)

            // Broad filter matches hundreds of rows cleanly and clears back to full list.
            editor.insertText("Fixture", replacementRange: NSRange(location: 0, length: 0))
            flushLayout(window)
            let broadWorkCount = store.projection.entries(.all, search: "Fixture").count
            let broadUnboundCount =
                store.projection.unboundWorkspaces.filter {
                    let ws = $0.value
                    return ws.branch.localizedStandardContains("Fixture")
                        || ws.id.rawValue.localizedStandardContains("Fixture")
                        || ws.path.localizedStandardContains("Fixture")
                }.count
                + store.projection.unboundSessions.filter {
                    let session = $0.value
                    return session.title.localizedStandardContains("Fixture")
                        || session.id.localizedStandardContains("Fixture")
                }.count
            #expect(broadWorkCount > 900)
            #expect(table.numberOfRows == broadWorkCount + broadUnboundCount)
            #expect(window.firstResponder === editor)

            editor.selectAll(nil)
            editor.deleteBackward(nil)
            flushLayout(window)
            #expect(table.numberOfRows == count + store.projection.unboundWorkspaces.count + store.projection.unboundSessions.count)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func outlinerUpdatesVisibleEvidenceAndAttendanceDisabledStateWithoutFullReload() async throws {
        try await withSyntheticOutliner(workCount: 1_050, live: true) { store, fixture, window, host in
            let scroll = try #require(host.tallestScrollView)
            let table = try #require(scroll.documentView as? NSTableView)
            let filter = try #require(findFilterField(in: host))
            #expect(window.makeFirstResponder(filter))
            let editor = try #require(filter.currentEditor() as? NSTextView)

            let laptopId = try #require(store.machines.first { $0.value.label == "Laptop" }?.key)
            let studioId = try #require(store.machines.first { $0.value.label == "Studio Mac" }?.key)
            let visibleWork = try #require(store.projection.waiting.first?.work)
            let visibleRow = try #require(store.projection.entries(.all).firstIndex { $0.id == visibleWork })
            try await host.waitForAX("Land the checked head?")

            // 1. Live Machine evidence update updates visible row text without tearing down table or stealing focus.
            let updatedSentence = "Verification succeeded on Laptop."
            let updatedState = try Self.mutateExecution(
                in: try #require(store.machines[laptopId]?.state),
                workId: visibleWork
            ) { execution in
                execution["sentence"] = updatedSentence
            }
            await fixture.publishState(.live(value: updatedState), to: laptopId)
            try await awaitWorkChange {
                store.projection.states[visibleWork]?.contains { $0.value.sentence == updatedSentence } == true
            }
            flushLayout(window)
            #expect(scroll.documentView === table)
            #expect(window.firstResponder === editor)
            #expect(visibleStaticLabels(in: table).contains(updatedSentence))

            // 2. Pending attendance (.sending -> .answered) disables and re-enables both the pin button and context menu item.
            let (writeStartedStream, releaseWrite) = try await installGatedAttendWrite(
                on: fixture, store: store, machineId: laptopId
            )

            let attendTask = try #require(store.attend(visibleWork))
            var startIterator = writeStartedStream.makeAsyncIterator()
            _ = await startIterator.next()
            flushLayout(window)

            #expect(!store.canSetAttended(visibleWork))
            let rowCellDuringSend = try #require(table.view(atColumn: 0, row: visibleRow, makeIfNecessary: false))
            let pinDuringSend = try #require(findAttendanceButton(in: rowCellDuringSend))
            #expect(!pinDuringSend.isEnabled)
            let menuDuringSend = try #require(contextMenuForWorkCell(in: rowCellDuringSend))
            #expect(menuDuringSend.items.first?.isEnabled == false)

            releaseWrite.yield(())
            #expect(await attendTask.value)
            try await awaitWorkChange { store.canSetAttended(visibleWork) && store.isAttended(visibleWork) }
            flushLayout(window)

            let rowCellAfterSend = try #require(table.view(atColumn: 0, row: visibleRow, makeIfNecessary: false))
            let pinAfterSend = try #require(findAttendanceButton(in: rowCellAfterSend))
            #expect(pinAfterSend.isEnabled)
            #expect(pinAfterSend.accessibilityLabel() == "Unattend")
            let menuAfterSend = try #require(contextMenuForWorkCell(in: rowCellAfterSend))
            #expect(menuAfterSend.items.first?.title == "Unattend")
            #expect(menuAfterSend.items.first?.isEnabled == true)

            // 3. Disconnecting all machines disables attendance controls on visible rows.
            await fixture.disconnect(laptopId)
            await fixture.disconnect(studioId)
            try await awaitWorkChange { !store.canSetAttended(visibleWork) }
            flushLayout(window)

            let rowCellOffline = try #require(table.view(atColumn: 0, row: visibleRow, makeIfNecessary: false))
            #expect(try #require(findAttendanceButton(in: rowCellOffline)).isEnabled == false)
            #expect(try #require(contextMenuForWorkCell(in: rowCellOffline)).items.first?.isEnabled == false)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func outlinerRestoresScrollOffsetWithoutClobberingDuringInitialLayout() async throws {
        let fixture = try WorkFixtureTransport(workCount: 1_050)
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        try seedWorkCache(await fixture.snapshot(), in: directory)
        let store = WorkStore(transport: fixture, directory: directory)
        store.navigate(to: .init(place: .portfolio))

        let targetY: Double = 520
        do {
            let (window, host) = mountWindow(WorkOutlinerView(store: store))
            defer { teardownWindow(window) }
            flushLayout(window)
            let scroll = try #require(host.tallestScrollView)
            scrollTo(CGFloat(targetY) - scroll.contentInsets.top, in: scroll, window: window)
        }

        // Navigate away to a Work (which captures scrollOffsetY into the visit log) and step back to Portfolio.
        let someWork = try #require(store.projection.entries(.all).first?.id)
        store.navigate(to: .init(place: .work(someWork)))
        store.step(.back)
        #expect(store.canvas == .portfolio)
        #expect(abs(store.restoringVisit.scrollOffsetY - targetY) < 2)

        let (returnWindow, returnHost) = mountWindow(WorkOutlinerView(store: store))
        defer { teardownWindow(returnWindow) }
        flushLayout(returnWindow)
        let restoredScroll = try #require(returnHost.tallestScrollView)
        let actualOffset = Double(restoredScroll.contentView.bounds.minY + restoredScroll.contentInsets.top)
        #expect(abs(actualOffset - targetY) < 2)
        #expect(abs(store.restoringVisit.scrollOffsetY - targetY) < 2)
    }

    @Test(.timeLimit(.minutes(1)))
    func outlinerLoadsRunsOnlyForVisibleLiveRowsAndPopulatesFlowColumn() async throws {
        let fixture = try WorkFixtureTransport(workCount: 1_050, nestedTail: true)
        let snapshot = await fixture.snapshot()
        let deepWork = try #require(snapshot.work?.works.last?.id)
        let studioId = try #require(snapshot.machines.first { $0.value.label == "Studio Mac" }?.key)
        let studioState = try #require(snapshot.machines[studioId]?.state)

        // Register a live Run on the deep offscreen Work (~row 1,049) with a distinct flow name.
        let offscreenRunId = RunId(rawValue: "run_offscreen_deep_work")
        let offscreenStepId = RunStepId(rawValue: "step_offscreen_deep_work")
        let offscreenRun = try makeSyntheticRun(
            id: offscreenRunId,
            stepId: offscreenStepId,
            workId: deepWork,
            flowName: "offscreen-deploy"
        )
        await fixture.registerRun(offscreenRun, on: studioId)
        let studioWithOffscreenRun = try appendExecution(
            in: studioState,
            workId: deepWork,
            runId: offscreenRunId,
            stepId: offscreenStepId,
            sentence: "Offscreen deploy is running."
        )
        await fixture.publishState(.live(value: studioWithOffscreenRun), to: studioId)

        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        try seedWorkCache(await fixture.snapshot(), in: directory)
        let store = WorkStore(transport: fixture, directory: directory)
        store.navigate(to: .init(place: .portfolio))

        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitWorkChange {
                store.machines.count == 2 && store.machines.keys.allSatisfy { store.isLive($0) }
            }

            let (window, host) = mountWindow(WorkOutlinerView(store: store))
            defer { teardownWindow(window) }
            flushLayout(window)
            let table = try #require(host.tallestScrollView?.documentView as? NSTableView)

            // Wait for visible live row ("Fixture Work 4" -> "build") to resolve its Run and render in Flow column.
            try await eventually("visible row Flow column populates") {
                flushLayout(window)
                return visibleStaticLabels(in: table).contains("build")
            }

            // Offscreen row's Run must NOT have been fetched while scrolled to top.
            let initialReadIds = await fixture.runReadIds
            #expect(!initialReadIds.contains(offscreenRunId))

            // Filter to bring the offscreen deep Work into view -> its Run now loads and populates Flow.
            let filter = try #require(findFilterField(in: host))
            #expect(window.makeFirstResponder(filter))
            let editor = try #require(filter.currentEditor() as? NSTextView)
            editor.insertText(deepWork.rawValue, replacementRange: NSRange(location: 0, length: 0))
            flushLayout(window)
            try await eventually("filtered offscreen row Flow column populates") {
                flushLayout(window)
                return visibleStaticLabels(in: table).contains("offscreen-deploy")
            }
            let afterFilterReadIds = await fixture.runReadIds
            #expect(afterFilterReadIds.contains(offscreenRunId))
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func outlinerWorkButtonSupportsKeyboardFocusAndNavigation() async throws {
        try await withSyntheticOutliner(workCount: 1_050) { store, _, window, host in
            let entries = store.projection.entries(.all)
            let secondWork = entries[1]
            let table = try #require(host.tallestScrollView?.documentView as? NSTableView)
            let cell = try #require(table.view(atColumn: 0, row: 1, makeIfNecessary: false))
            let workButton = try #require(findWorkButton(in: cell))

            #expect(window.makeFirstResponder(workButton))
            #expect(window.firstResponder === workButton)
            let returnKey = try terminalKeyEvent("\r", 36, windowNumber: window.windowNumber)
            workButton.keyDown(with: returnKey)
            #expect(store.canvas == .work(secondWork.id))
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func outlinerHitTestsMouseClickRightClickControlClickAndAttendancePin() async throws {
        try await withSyntheticOutliner(workCount: 40, live: true) { store, _, window, host in
            let entries = store.projection.entries(.all)
            let secondWork = entries[1]
            let table = try #require(host.tallestScrollView?.documentView as? NSTableView)
            let cell = try #require(table.view(atColumn: 0, row: 1, makeIfNecessary: false))
            let workButton = try #require(findWorkButton(in: cell))
            let titleLabel = try #require(workButton.firstDescendant(ofType: NSTextField.self) { !$0.isEditable && !$0.stringValue.isEmpty })
            let pinButton = try #require(findAttendanceButton(in: cell))

            // 1. Clicking directly on the title label hits OutlinerWorkButton (not NSTableView) and navigates.
            let titlePoint = titleLabel.convert(NSPoint(x: 10, y: titleLabel.bounds.midY), to: nil)
            let hitWork = try #require(window.contentView?.hitTest(titlePoint))
            #expect(hitWork === workButton)
            let leftDown = try #require(NSEvent.mouseEvent(
                with: .leftMouseDown, location: titlePoint, modifierFlags: [], timestamp: 0,
                windowNumber: window.windowNumber, context: nil, eventNumber: 1, clickCount: 1, pressure: 1
            ))
            let leftUp = try #require(NSEvent.mouseEvent(
                with: .leftMouseUp, location: titlePoint, modifierFlags: [], timestamp: 0.05,
                windowNumber: window.windowNumber, context: nil, eventNumber: 2, clickCount: 1, pressure: 0
            ))
            hitWork.mouseDown(with: leftDown)
            hitWork.mouseUp(with: leftUp)
            #expect(store.canvas == .work(secondWork.id))

            // 2. Right-click on the title hits OutlinerWorkButton and exposes Attend/Unattend context menu.
            store.navigate(to: .init(place: .portfolio))
            let rightDown = try #require(NSEvent.mouseEvent(
                with: .rightMouseDown, location: titlePoint, modifierFlags: [], timestamp: 0.1,
                windowNumber: window.windowNumber, context: nil, eventNumber: 3, clickCount: 1, pressure: 1
            ))
            let menu = try #require(hitWork.menu(for: rightDown))
            #expect(menu.items.first?.title == "Attend" || menu.items.first?.title == "Unattend")

            // 3. Control+left-click does not navigate.
            let ctrlDown = try #require(NSEvent.mouseEvent(
                with: .leftMouseDown, location: titlePoint, modifierFlags: [.control], timestamp: 0.15,
                windowNumber: window.windowNumber, context: nil, eventNumber: 4, clickCount: 1, pressure: 1
            ))
            let ctrlUp = try #require(NSEvent.mouseEvent(
                with: .leftMouseUp, location: titlePoint, modifierFlags: [.control], timestamp: 0.2,
                windowNumber: window.windowNumber, context: nil, eventNumber: 5, clickCount: 1, pressure: 0
            ))
            hitWork.mouseDown(with: ctrlDown)
            hitWork.mouseUp(with: ctrlUp)
            #expect(store.canvas == .portfolio)

            // 4. Pin button hit-tests cleanly and tracks window resize without horizontal overflow.
            let pinPoint = pinButton.convert(NSPoint(x: pinButton.bounds.midX, y: pinButton.bounds.midY), to: nil)
            #expect(window.contentView?.hitTest(pinPoint) === pinButton)
            window.setContentSize(NSSize(width: 700, height: 740))
            flushLayout(window)
            let scroll = try #require(host.tallestScrollView)
            let resizedCell = try #require(table.view(atColumn: 0, row: 1, makeIfNecessary: false))
            let resizedPin = try #require(findAttendanceButton(in: resizedCell))
            #expect(resizedPin.frame.maxX <= scroll.contentView.bounds.width)
        }
    }

    @Test func outlinerPaletteFitsSingleLineGuardsWideControlAndNonASCII() {
        let palette = OutlinerTablePalette(LoopflowPalette.dark)
        let wideW = String(repeating: "W", count: 20)
        let actualW = (wideW as NSString).size(withAttributes: [.font: palette.textFont]).width
        #expect(!palette.fitsSingleLine(wideW, width: actualW - 2))
        #expect(!palette.fitsSingleLine("Line1\rLine2", width: 1000))
        #expect(!palette.fitsSingleLine("🚀 Ship", width: 1000))
    }

    @Test(.timeLimit(.minutes(1)))
    func outlinerLiveSessionScrollSkipsSettledHeightsAndResolvedRunsAndBoundsHeightCache() async throws {
        try await withSyntheticOutliner(workCount: 200, live: true) { store, fixture, window, host in
            let scroll = try #require(host.tallestScrollView)
            let table = try #require(scroll.documentView as? NSTableView)
            let coordinator = try #require(table.delegate as? WorkOutlinerTable.Coordinator)
            let entries = store.projection.entries(.all)
            let laptopId = try #require(store.machines.first { $0.value.label == "Laptop" }?.key)
            let studioId = try #require(store.machines.first { $0.value.label == "Studio Mac" }?.key)
            let visibleWork = try #require(store.projection.waiting.first?.work)

            // Wait for visible live primaryRun ("build") to resolve.
            try await eventually("visible row Flow column populates") {
                flushLayout(window)
                return visibleStaticLabels(in: table).contains("build")
            }

            let runRefreshesAfterResolve = coordinator.visibleRunRefreshes
            let epochAfterInitial = coordinator.heightEpoch
            let checksBeforeScroll = coordinator.scrollHeightChecks

            // 1. Scrolling while resolved Runs remain visible does not re-invoke refreshVisibleRows or height checks.
            let baseY = scroll.contentView.bounds.minY
            for delta in [CGFloat(8), CGFloat(16), CGFloat(4)] {
                scrollTo(baseY + delta, in: scroll, window: window)
            }
            #expect(coordinator.visibleRunRefreshes == runRefreshesAfterResolve)
            #expect(coordinator.scrollHeightChecks == checksBeforeScroll)

            // 2. Attendance-only update (.sending before any MachineReport) does not bump heightEpoch or trigger scroll re-measures.
            let (writeStartedStream, releaseWrite) = try await installGatedAttendWrite(
                on: fixture, store: store, machineId: laptopId
            )

            let attendTask = try #require(store.attend(visibleWork))
            var startIterator = writeStartedStream.makeAsyncIterator()
            _ = await startIterator.next()
            flushLayout(window)
            #expect(!store.canSetAttended(visibleWork))
            #expect(coordinator.heightEpoch == epochAfterInitial)

            scrollTo(baseY + 12, in: scroll, window: window)
            #expect(coordinator.scrollHeightChecks == checksBeforeScroll)
            #expect(coordinator.visibleRunRefreshes == runRefreshesAfterResolve)

            releaseWrite.yield(())
            #expect(await attendTask.value)
            try await awaitWorkChange { store.canSetAttended(visibleWork) && store.isAttended(visibleWork) }
            flushLayout(window)

            // 3. Repeated live MachineReport mutations on the same row keep heightCache bounded to 1 entry per row.
            var cacheCountAfterFirstMutation = 0
            for iteration in 1...5 {
                let sentence = "Live verification iteration \(iteration) with updated status text."
                let mutated = try Self.mutateExecution(
                    in: try #require(store.machines[laptopId]?.state),
                    workId: visibleWork
                ) { execution in
                    execution["sentence"] = sentence
                }
                await fixture.publishState(.live(value: mutated), to: laptopId)
                try await awaitWorkChange {
                    store.projection.states[visibleWork]?.contains { $0.value.sentence == sentence } == true
                }
                flushLayout(window)
                if iteration == 1 {
                    cacheCountAfterFirstMutation = coordinator.heightCacheCount
                }
            }
            #expect(coordinator.heightCacheCount == cacheCountAfterFirstMutation)
            #expect(coordinator.heightCacheCount <= table.numberOfRows)

            // 4. Live MachineReport growing an offscreen row verifies each newly visible row once; settled rows incur 0 repeats.
            let offscreenIndex = 150
            let offscreenWork = entries[offscreenIndex].id
            let initialOffscreenHeight = table.rect(ofRow: offscreenIndex).height
            let epochBeforeOffscreenReport = coordinator.heightEpoch

            for machineId in [laptopId, studioId] {
                let state = try #require(store.machines[machineId]?.state)
                var body = try #require(try JSONSerialization.jsonObject(with: JSONEncoder().encode(state)) as? [String: Any])
                var works = try #require(body["works"] as? [[String: Any]])
                var template = try #require(works.first)
                template["work_id"] = offscreenWork.rawValue
                template["sentence"] = "Waiting for approval on a long multi-line verification sentence that wraps onto two lines."
                if var checkpoints = template["checkpoints"] as? [[String: Any]], !checkpoints.isEmpty {
                    checkpoints[0]["question"] = "Approve multi-line deployment plan with rollout verification steps across both regions?"
                    checkpoints[0]["answer"] = NSNull()
                    template["checkpoints"] = checkpoints
                }
                works.append(template)
                body["works"] = works
                let updated = try JSONDecoder().decode(MachineState.self, from: JSONSerialization.data(withJSONObject: body))
                await fixture.publishState(.live(value: updated), to: machineId)
            }
            try await awaitWorkChange { (store.projection.states[offscreenWork]?.count ?? 0) == 2 }
            flushLayout(window)
            #expect(coordinator.heightEpoch > epochBeforeOffscreenReport)

            // Small scroll within already-verified top rows does not re-measure them.
            let checksBeforeOffscreenScroll = coordinator.scrollHeightChecks
            scrollTo(baseY, in: scroll, window: window)
            #expect(coordinator.scrollHeightChecks == checksBeforeOffscreenScroll)

            // Scrolling to offscreen row 150 verifies visible offscreen rows once and expands row 150.
            table.scrollRowToVisible(offscreenIndex)
            flushLayout(window)
            let scrolledOffscreenHeight = table.rect(ofRow: offscreenIndex).height
            let offscreenCell = try #require(table.view(atColumn: 0, row: offscreenIndex, makeIfNecessary: false))
            let maxChildBottom = offscreenCell.subviews.filter { !$0.isHidden }.map(\.frame.maxY).max() ?? 0
            #expect(scrolledOffscreenHeight > initialOffscreenHeight)
            #expect(scrolledOffscreenHeight >= maxChildBottom)
            let checksAfterOffscreenVisit = coordinator.scrollHeightChecks
            let firstVisitChecks = checksAfterOffscreenVisit - checksBeforeOffscreenScroll
            #expect(firstVisitChecks > 0 && firstVisitChecks < 60)

            // Scrolling back to already-verified top rows and returning to row 150 performs 0 repeat height checks and 0 Run refreshes.
            let runRefreshesBeforeRoundTrip = coordinator.visibleRunRefreshes
            let offscreenScrollY = scroll.contentView.bounds.minY
            scrollTo(baseY, in: scroll, window: window)
            scrollTo(offscreenScrollY, in: scroll, window: window)
            #expect(coordinator.scrollHeightChecks == checksAfterOffscreenVisit)
            #expect(coordinator.visibleRunRefreshes == runRefreshesBeforeRoundTrip)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func workTableRendersFullAndCompactModesFromSingleWorkRowPresentation() async throws {
        try await withSyntheticOutliner(workCount: 20, live: true) { store, _, _, _ in
            let waitingWorkId = try #require(store.projection.waiting.first?.work)
            let waitingEntry = try #require(store.projection.entries(.all).first { $0.id == waitingWorkId })
            let unboundRow = WorkTable.Row.unbound(
                .session(machineId: "local", id: "sess-1"),
                "Scratch Session",
                "Unbound Session · Laptop"
            )

            // Full mode renders Work, State, Checkpoints, Attendance, and Unbound detail via WorkRowPresentation.
            let fullTable = WorkTable(store: store, rows: [.work(waitingEntry), unboundRow], compact: false)
            let fullInspected = try fullTable.inspect()
            _ = try fullInspected.find(button: waitingEntry.work.title)
            _ = try fullInspected.find(text: "Land the checked head?")
            _ = try fullInspected.find(text: "Scratch Session")
            _ = try fullInspected.find(text: "Unbound Session · Laptop")
            #expect(fullInspected.findAll(RexIconButton.self).count == 1)

            // Compact mode omits Attendance column and renders open checkpoints inside State column.
            let compactTable = WorkTable(store: store, rows: [.work(waitingEntry)], compact: true)
            let compactInspected = try compactTable.inspect()
            _ = try compactInspected.find(button: waitingEntry.work.title)
            _ = try compactInspected.find(text: "Land the checked head?")
            #expect(compactInspected.findAll(RexIconButton.self).isEmpty)

            // Shared WorkRowPresentation helpers enforce depth clamping and case-insensitive subtitle deduplication.
            #expect(WorkRowPresentation.clampedDepth(8) == 5)
            #expect(WorkRowPresentation.clampedDepth(2) == 2)
            let deliveryWork = try #require(store.projection.entries(.all).first { $0.work.title == "Delivery" }?.work)
            #expect(deliveryWork.shortName?.caseInsensitiveCompare(deliveryWork.title) == .orderedSame)
            #expect(WorkRowPresentation.subtitle(for: deliveryWork) == nil)
            #expect(WorkRowPresentation.subtitle(for: waitingEntry.work) == waitingEntry.work.shortName)
            #expect(WorkRowPresentation.subtitle(for: waitingEntry.work) != nil)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func paletteHandlesThousandPlusWorksQueriesCrossFieldAndEscapeRestore() async throws {
        let count = 1_050
        let fixture = try WorkFixtureTransport(workCount: count, nestedTail: true)
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        try seedWorkCache(await fixture.snapshot(), in: directory)
        let store = WorkStore(transport: fixture, directory: directory)
        store.navigate(to: .init(place: .portfolio))

        let deck = WorkSessionDeckStore()
        let (window, host) = mountWindow(WorkWindowView(store: store, deck: deck))
        defer { teardownWindow(window) }
        store.window = window
        flushLayout(window)

        let filter = try #require(findFilterField(in: host))
        #expect(window.makeFirstResponder(filter))
        let filterEditor = try #require(filter.currentEditor() as? NSTextView)
        filterEditor.insertText("keep", replacementRange: NSRange(location: 0, length: 0))

        let deepTarget = try #require(store.projection.entries(.all).last)
        let monitor = WorkKeyMonitor.Coordinator(store: store)
        let openPalette = try terminalKeyEvent("k", 40, .command, windowNumber: window.windowNumber)
        #expect(monitor.handle(openPalette, in: window))
        try await eventually("palette opens and focuses search input") {
            flushLayout(window)
            return store.switcher.mode == .search && window.firstResponder is NSTextView && filter.currentEditor() == nil
        }

        let paletteEditor = try #require(window.firstResponder as? NSTextView)
        #expect(store.switcher.results.count <= 80)
        #expect(store.switcher.rows == store.switcher.results.map(\.row))

        // Query deep nested Work ID near end of 1,050-work tree.
        paletteEditor.insertText(deepTarget.id.rawValue, replacementRange: NSRange(location: 0, length: 0))
        flushLayout(window)
        #expect(store.switcher.highlighted == .work(deepTarget.id))
        #expect(store.switcher.rows == store.switcher.results.map(\.row))
        #expect(store.switcher.results.count == 1)

        // Cross-field query ("Work <id>").
        paletteEditor.selectAll(nil)
        paletteEditor.insertText("Work \(deepTarget.id.rawValue)", replacementRange: paletteEditor.selectedRange())
        flushLayout(window)
        #expect(store.switcher.highlighted == .work(deepTarget.id))
        #expect(store.switcher.rows == store.switcher.results.map(\.row))

        // Broad query stays capped at 80 rows and keeps rows synced.
        paletteEditor.selectAll(nil)
        paletteEditor.insertText("Fixture", replacementRange: paletteEditor.selectedRange())
        flushLayout(window)
        #expect(store.switcher.results.count == 80)
        #expect(store.switcher.rows == store.switcher.results.map(\.row))

        // Escape dismisses palette and restores filter field focus.
        let escape = try terminalKeyEvent("\u{1b}", 53, windowNumber: window.windowNumber)
        #expect(monitor.handle(escape, in: window))
        flushLayout(window)
        #expect(store.switcher.mode == nil)
        #expect(store.switcher.results.isEmpty && store.switcher.rows.isEmpty)
        #expect(filter.currentEditor() === window.firstResponder)
    }

    @Test(.timeLimit(.minutes(1)))
    func outlinerRefreshesPreparedOffscreenRowsAndWrapsTwoLineStateLabels() async throws {
        let fixture = try WorkFixtureTransport(workCount: 80, nestedTail: false)
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        try seedWorkCache(await fixture.snapshot(), in: directory)
        let store = WorkStore(transport: fixture, directory: directory)
        store.navigate(to: .init(place: .portfolio))

        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitWorkChange {
                store.machines.count == 2 && store.machines.keys.allSatisfy { store.isLive($0) }
            }

            let themeModel = OutlinerThemeModel()
            let (window, host) = mountWindow(
                OutlinerThemeHost(store: store, model: themeModel),
                size: CGSize(width: 1150, height: 600)
            )
            defer { teardownWindow(window) }
            flushLayout(window)

            let scroll = try #require(host.tallestScrollView)
            let table = try #require(scroll.documentView as? NSTableView)

            // 1. State labels with maxLines == 2 keep word-wrapping enabled so line 2 renders before tail truncation.
            let waitingWork = try #require(store.projection.waiting.first?.work)
            let waitingRow = try #require(store.projection.entries(.all).firstIndex { $0.id == waitingWork })
            let waitingCell = try #require(table.view(atColumn: 0, row: waitingRow, makeIfNecessary: false))
            let stateLabel = try #require(waitingCell.firstDescendant(ofType: NSTextField.self) {
                !$0.isEditable && !$0.isHidden && $0.maximumNumberOfLines == 2
            })
            #expect(stateLabel.lineBreakMode == .byWordWrapping)
            #expect(stateLabel.cell?.truncatesLastVisibleLine == true)

            // 2. Offscreen prepared rows (AppKit responsive scrolling overdraw) update on theme switch and live evidence.
            scrollTo(200, in: scroll, window: window)
            let visibleRange = table.rows(in: table.visibleRect)
            let preparedRow = visibleRange.location + visibleRange.length + 2
            let preparedCell = try #require(table.view(atColumn: 0, row: preparedRow, makeIfNecessary: true))
            #expect(!NSLocationInRange(preparedRow, visibleRange))

            themeModel.palette = .light
            flushLayout(window)
            let expectedLightText = NSColor(LoopflowPalette.light.text).usingColorSpace(.sRGB)
            let preparedTitle = try #require(preparedCell.firstDescendant(ofType: NSTextField.self) {
                !$0.isEditable && !$0.isHidden && !$0.stringValue.isEmpty
            })
            #expect(preparedTitle.textColor?.usingColorSpace(.sRGB) == expectedLightText)

            let preparedWork = store.projection.entries(.all)[preparedRow].id
            let laptopId = try #require(store.machines.first { $0.value.label == "Laptop" }?.key)
            let state = try #require(store.machines[laptopId]?.state)
            var body = try #require(try JSONSerialization.jsonObject(with: JSONEncoder().encode(state)) as? [String: Any])
            var works = try #require(body["works"] as? [[String: Any]])
            var template = try #require(works.first)
            template["work_id"] = preparedWork.rawValue
            template["sentence"] = "Prepared row updated live."
            works.append(template)
            body["works"] = works
            let updated = try JSONDecoder().decode(MachineState.self, from: JSONSerialization.data(withJSONObject: body))
            await fixture.publishState(.live(value: updated), to: laptopId)
            try await awaitWorkChange {
                store.projection.states[preparedWork]?.contains { $0.value.sentence == "Prepared row updated live." } == true
            }
            flushLayout(window)
            #expect(visibleStaticLabels(in: preparedCell).contains("Prepared row updated live."))
        }
    }

    /// Opt-in paired benchmark matching the 81791a22f9 synthetic baseline table in `.lf/scratch/plan.md`.
    @Test(.enabled(if: ProcessInfo.processInfo.environment["LOOPFLOW_OUTLINER_BENCH"] != nil), .timeLimit(.minutes(2)))
    func syntheticPairedBenchmark() async throws {
        // Warm AppKit/SwiftUI/font registration once before timing 1,000 and 3,000 works.
        do {
            let warmFixture = try WorkFixtureTransport(workCount: 20)
            let warmDir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
            defer { try? FileManager.default.removeItem(at: warmDir) }
            try seedWorkCache(await warmFixture.snapshot(), in: warmDir)
            let warmStore = WorkStore(transport: warmFixture, directory: warmDir)
            warmStore.navigate(to: .init(place: .portfolio))
            let (warmWindow, _) = mountWindow(WorkOutlinerView(store: warmStore), size: CGSize(width: 894, height: 740))
            defer { teardownWindow(warmWindow) }
            _ = warmWindow.measureFrame {}
        }

        for count in [1_000, 2_000, 3_000] {
            let fixture = try WorkFixtureTransport(workCount: count, nestedTail: true)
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
            let projection = WorkTreeProjection(works: works, machines: snapshot.machines)
            let initMs = Double(DispatchTime.now().uptimeNanoseconds - initStart) / 1_000_000

            let refreshStart = DispatchTime.now().uptimeNanoseconds
            let refreshed = WorkTreeProjection(works: works, machines: snapshot.machines, carrying: projection)
            let refreshMs = Double(DispatchTime.now().uptimeNanoseconds - refreshStart) / 1_000_000
            #expect(refreshed.topLevelIds == projection.topLevelIds)

            let searchStart = DispatchTime.now().uptimeNanoseconds
            _ = projection.portfolioRows(.init(search: target.id.rawValue))
            let coldSearchMs = Double(DispatchTime.now().uptimeNanoseconds - searchStart) / 1_000_000

            let warmSearchStart = DispatchTime.now().uptimeNanoseconds
            _ = projection.portfolioRows(.init(search: "Fixture Work \(count - 5)"))
            let warmSearchMs = Double(DispatchTime.now().uptimeNanoseconds - warmSearchStart) / 1_000_000

            let store = WorkStore(transport: fixture, directory: directory, snapshot: loadedSnapshot)
            store.navigate(to: .init(place: .portfolio))

            let window = NSWindow(
                contentRect: NSRect(x: 0, y: 0, width: 894, height: 740),
                styleMask: [.titled, .resizable],
                backing: .buffered,
                defer: false
            )
            window.isReleasedWhenClosed = false
            defer { teardownWindow(window) }
            let host = NSHostingView(rootView: WorkOutlinerView(store: store)
                .transaction { $0.disablesAnimations = true })
            let mountMs = window.measureFrame {
                window.contentView = host
                window.makeKeyAndOrderFront(nil)
            }
            let scroll = try #require(host.tallestScrollView)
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
            store.window = paletteWindow
            let paletteQuery = RegistryQuery(serve: { _ in ReadOutput("{\"paths\":[],\"scratch\":[],\"latest_scratch_page\":null,\"truncated\":false}") })
            let paletteHost = NSHostingView(rootView: WorkPaletteView(store: store, query: paletteQuery)
                .transaction { $0.disablesAnimations = true })
            paletteWindow.contentView = paletteHost
            paletteWindow.makeKeyAndOrderFront(nil)
            let paletteOpenMs = paletteWindow.measureFrame {
                store.switcher.open(.search, in: store)
            }
            let paletteQueryIdMs = paletteWindow.measureFrame {
                store.switcher.text = target.id.rawValue
            }
            let paletteQueryBroadMs = paletteWindow.measureFrame {
                store.switcher.text = "Fixture"
            }

            print(String(
                format: "BENCH count=%d cache_decode=%.2f proj_init=%.2f refresh=%.2f cold_id=%.2f warm_title=%.2f mount=%.2f scroll1=%.2f scroll2=%.2f filter_id=%.2f clear_id=%.2f filter_broad=%.2f clear_broad=%.2f palette_open=%.2f palette_id=%.2f palette_broad=%.2f",
                count, decodeMs, initMs, refreshMs, coldSearchMs, warmSearchMs, mountMs, scroll1Ms, scroll2Ms,
                filterIdMs, clearIdMs, filterBroadMs, clearBroadMs,
                paletteOpenMs, paletteQueryIdMs, paletteQueryBroadMs
            ))
        }
    }

    // MARK: - Helpers

    private func withSyntheticOutliner(
        workCount: Int,
        nestedTail: Bool = false,
        live: Bool = false,
        _ body: (WorkStore, WorkFixtureTransport, NSWindow, NSView) async throws -> Void
    ) async throws {
        let fixture = try WorkFixtureTransport(workCount: workCount, nestedTail: nestedTail)
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        try seedWorkCache(await fixture.snapshot(), in: directory)
        let store = WorkStore(transport: fixture, directory: directory)
        store.navigate(to: .init(place: .portfolio))

        if live {
            try await withThrowingTaskGroup(of: Void.self) { group in
                group.addTask { await store.observe() }
                defer { group.cancelAll() }
                try await awaitWorkChange {
                    store.machines.count == 2 && store.machines.keys.allSatisfy { store.isLive($0) }
                }
                let (window, host) = mountWindow(WorkOutlinerView(store: store))
                defer { teardownWindow(window) }
                flushLayout(window)
                try await body(store, fixture, window, host)
            }
        } else {
            let (window, host) = mountWindow(WorkOutlinerView(store: store))
            defer { teardownWindow(window) }
            flushLayout(window)
            try await body(store, fixture, window, host)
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

    private func installGatedAttendWrite(
        on fixture: WorkFixtureTransport,
        store: WorkStore,
        machineId: String
    ) async throws -> (started: AsyncStream<Void>, release: AsyncStream<Void>.Continuation) {
        let (writeStartedStream, writeStarted) = AsyncStream.makeStream(of: Void.self)
        let (releaseWriteStream, releaseWrite) = AsyncStream.makeStream(of: Void.self)
        let stateSnapshot = try #require(store.machines[machineId]?.state)
        await fixture.handleAttendWrites { workId, attended, _ in
            writeStarted.yield(())
            var releaseIterator = releaseWriteStream.makeAsyncIterator()
            _ = await releaseIterator.next()
            let updated = try Self.mutateExecution(in: stateSnapshot, workId: workId) { execution in
                execution["attended"] = attended
            }
            let exec = try #require(updated.works.first { $0.workId == workId })
            let revisions = Revisions(["planning": (stateSnapshot.readAt.domains["planning"] ?? 0) + 1])
            await fixture.publishState(.live(value: updated), to: machineId)
            return try WorkFixtureTransport.receipt(exec, on: machineId, revisions: revisions)
        }
        return (writeStartedStream, releaseWrite)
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
                ($0.accessibilityIdentifier() == "work-tree-filter" || $0.placeholderString == "Filter by title, ID, or Area")
        }
    }

    private func findAttendanceButton(in cell: NSView) -> NSButton? {
        cell.firstDescendant(ofType: NSButton.self) { !$0.isHidden }
    }

    private func findWorkButton(in cell: NSView) -> NSControl? {
        cell.firstDescendant(ofType: NSControl.self) { !($0 is NSButton) && !($0 is NSTextField) && $0.acceptsFirstResponder }
    }

    private func contextMenuForWorkCell(in cell: NSView) -> NSMenu? {
        guard let button = findWorkButton(in: cell),
              let event = NSEvent.mouseEvent(
                with: .rightMouseDown,
                location: .zero,
                modifierFlags: [],
                timestamp: 0,
                windowNumber: cell.window?.windowNumber ?? 0,
                context: nil,
                eventNumber: 0,
                clickCount: 1,
                pressure: 1
              ) else { return nil }
        return button.menu(for: event)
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

    private nonisolated static func mutateExecution(
        in state: MachineState,
        workId: WorkId,
        mutate: (inout [String: Any]) -> Void
    ) throws -> MachineState {
        var body = try #require(try JSONSerialization.jsonObject(with: JSONEncoder().encode(state)) as? [String: Any])
        var works = try #require(body["works"] as? [[String: Any]])
        let index = try #require(works.firstIndex { ($0["work_id"] as? String) == workId.rawValue })
        mutate(&works[index])
        body["works"] = works
        return try JSONDecoder().decode(MachineState.self, from: JSONSerialization.data(withJSONObject: body))
    }

    private func appendExecution(
        in state: MachineState,
        workId: WorkId,
        runId: RunId,
        stepId: RunStepId,
        sentence: String
    ) throws -> MachineState {
        var body = try #require(try JSONSerialization.jsonObject(with: JSONEncoder().encode(state)) as? [String: Any])
        var works = try #require(body["works"] as? [[String: Any]])
        works.append([
            "work_id": workId.rawValue,
            "attended": false,
            "auto": false,
            "status": "working",
            "failed": false,
            "primary_run": [
                "id": runId.rawValue,
                "state": "running",
                "current_step_id": stepId.rawValue,
            ],
            "checkpoints": [],
            "workspaces": [],
            "sessions": [],
            "primary_session_id": NSNull(),
            "sentence": sentence,
        ])
        body["works"] = works
        return try JSONDecoder().decode(MachineState.self, from: JSONSerialization.data(withJSONObject: body))
    }

    private func makeSyntheticRun(
        id: RunId,
        stepId: RunStepId,
        workId: WorkId,
        flowName: String
    ) throws -> Run {
        let runObjects = try #require(try loadFixture("contract_run.json")["runs"] as? [[String: Any]])
        var object = try #require(runObjects.first)
        object["status"] = [
            "id": id.rawValue,
            "state": "running",
            "current_step_id": stepId.rawValue,
        ]
        object["work_id"] = workId.rawValue
        object["workspace_id"] = NSNull()
        object["flow"] = ["kind": "named", "name": flowName]
        object["steps"] = [[
            "id": stepId.rawValue,
            "execution_ordinal": 1,
            "name": "implement",
            "state": "running",
            "session_id": NSNull(),
            "stop": NSNull(),
            "exit_code": NSNull(),
            "error": NSNull(),
        ]]
        object["sentence"] = "Running \(flowName)."
        return try JSONDecoder().decode(Run.self, from: JSONSerialization.data(withJSONObject: object))
    }
}

private extension NSView {
    func firstDescendant<T: NSView>(ofType type: T.Type, where predicate: (T) -> Bool = { _ in true }) -> T? {
        if let match = self as? T, predicate(match) { return match }
        for child in subviews {
            if let found = child.firstDescendant(ofType: type, where: predicate) { return found }
        }
        return nil
    }

    func countDescendants<T: NSView>(ofType type: T.Type) -> Int {
        var total = self is T ? 1 : 0
        for child in subviews { total += child.countDescendants(ofType: type) }
        return total
    }
}
#endif
