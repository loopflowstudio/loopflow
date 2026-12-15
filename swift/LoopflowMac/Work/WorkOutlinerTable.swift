import AppKit
import Loopflow
import LoopflowDesign
import SwiftUI

struct OutlinerColumnLayout: Equatable {
    struct Slot: Equatable {
        let field: WorkTable.Field
        let x: CGFloat
        let width: CGFloat
    }

    let totalWidth: CGFloat
    let slots: [Slot]

    init(fields: [WorkTable.Field], totalWidth: CGFloat, horizontalInset: CGFloat = Spacing.paneInset) {
        self.totalWidth = totalWidth
        let contentWidth = max(0, totalWidth - horizontalInset * 2)
        let gapTotal = CGFloat(max(0, fields.count - 1)) * Spacing.md
        var fixedTotal: CGFloat = 0
        var flexibleCount = 0
        for field in fields {
            if let fixed = field.fixedWidth {
                fixedTotal += fixed
            } else {
                flexibleCount += 1
            }
        }
        let flexibleWidth = flexibleCount > 0
            ? max(0, contentWidth - gapTotal - fixedTotal) / CGFloat(flexibleCount)
            : 0
        var x = horizontalInset
        var built: [Slot] = []
        built.reserveCapacity(fields.count)
        for field in fields {
            let width = field.fixedWidth ?? flexibleWidth
            built.append(Slot(field: field, x: x, width: width))
            x += width + Spacing.md
        }
        self.slots = built
    }

    func slot(for field: WorkTable.Field) -> Slot? {
        slots.first { $0.field == field }
    }
}

struct WorkOutlinerTable: NSViewRepresentable {
    let store: WorkStore
    let entries: [WorkTreeProjection.Entry]
    let unboundRows: [WorkTable.Row]
    let fields: [WorkTable.Field]
    let tablePalette: OutlinerTablePalette

    func makeCoordinator() -> Coordinator {
        Coordinator(store: store, tablePalette: tablePalette)
    }

    func makeNSView(context: Context) -> NSScrollView {
        context.coordinator.makeScrollView()
    }

    func updateNSView(_ scrollView: NSScrollView, context: Context) {
        context.coordinator.update(
            store: store,
            entries: entries,
            unboundRows: unboundRows,
            fields: fields,
            tablePalette: tablePalette
        )
    }

    static func dismantleNSView(_ scrollView: NSScrollView, coordinator: Coordinator) {
        coordinator.teardown()
    }

    @MainActor
    final class Coordinator: NSObject, NSTableViewDataSource, NSTableViewDelegate {
        private struct CachedRowHeight {
            let widthBucket: Int
            let signature: Int
            let height: CGFloat
        }

        private struct RowHeightState {
            var height: CGFloat
            var epoch: UInt64
        }

        private static let columnIdentifier = NSUserInterfaceItemIdentifier("outliner-row")
        private static let cellIdentifier = NSUserInterfaceItemIdentifier("outliner-cell")
        private static let rowGap: CGFloat = Spacing.sm

        private var store: WorkStore
        private var entries: [WorkTreeProjection.Entry] = []
        private var unboundRows: [WorkTable.Row] = []
        private var fields: [WorkTable.Field] = [.work]
        private var tablePalette: OutlinerTablePalette

        private weak var scrollView: OutlinerScrollView?
        private weak var tableView: OutlinerTableView?
        private var tableColumn: NSTableColumn?
        private var lastLayoutWidth: CGFloat = 0
        private var hasLoadedOnce = false
        private var hasLoadedWithWidth = false
        private var isUpdatingLayoutWidth = false
        private var isReloading = false

        private var heightCache: [ViewAddress.Place: CachedRowHeight] = [:]
        private var displayedHeights: [Int: RowHeightState] = [:]
        private(set) var heightEpoch: UInt64 = 0
        private var verifiedRowsAtCurrentEpoch = 0
        private var lastProjectionRevision: UInt64?
        private(set) var scrollHeightChecks = 0
        private(set) var visibleRunRefreshes = 0
        private var recycledCells: [OutlinerRowView] = []

        var heightCacheCount: Int { heightCache.count }

        private var resolvedRunNames: [WorkTreeProjection.RunPosition: String] = [:]
        private var runTasks: [WorkTreeProjection.RunPosition: Task<Void, Never>] = [:]

        private var restoringOffset: Double?
        private var isRestoringProgrammatically = false
        private var boundsObserver: NSObjectProtocol?
        private var liveScrollObserver: NSObjectProtocol?

        private var totalRowCount: Int { entries.count + unboundRows.count }

        init(store: WorkStore, tablePalette: OutlinerTablePalette) {
            self.store = store
            self.tablePalette = tablePalette
            super.init()
            let offset = store.canvas == .allWork ? store.restoringVisit.scrollOffsetY : 0
            restoringOffset = offset > 0 ? offset : nil
        }

        func makeScrollView() -> NSScrollView {
            let scroll = OutlinerScrollView()
            scroll.drawsBackground = false
            scroll.borderType = .noBorder
            scroll.hasVerticalScroller = true
            scroll.hasHorizontalScroller = false
            scroll.autohidesScrollers = true
            scroll.automaticallyAdjustsContentInsets = false
            scroll.contentInsets = NSEdgeInsets(
                top: Spacing.sm,
                left: 0,
                bottom: max(0, Spacing.md - Self.rowGap),
                right: 0
            )
            scroll.contentView.drawsBackground = false
            scroll.contentView.postsBoundsChangedNotifications = true

            let table = OutlinerTableView()
            table.style = .plain
            table.headerView = nil
            table.usesAutomaticRowHeights = false
            table.selectionHighlightStyle = .none
            table.allowsEmptySelection = true
            table.allowsMultipleSelection = false
            table.allowsColumnReordering = false
            table.allowsColumnResizing = false
            table.allowsColumnSelection = false
            table.backgroundColor = .clear
            table.intercellSpacing = .zero
            table.gridStyleMask = []
            table.focusRingType = .none
            table.refusesFirstResponder = true
            table.columnAutoresizingStyle = .noColumnAutoresizing

            let column = NSTableColumn(identifier: Self.columnIdentifier)
            column.minWidth = 0
            column.maxWidth = .greatestFiniteMagnitude
            column.resizingMask = []
            table.addTableColumn(column)

            table.dataSource = self
            table.delegate = self
            scroll.documentView = table

            scroll.onAfterLayout = { [weak self] width in
                self?.handleLayoutWidthChange(width)
            }

            let center = NotificationCenter.default
            boundsObserver = center.addObserver(
                forName: NSView.boundsDidChangeNotification,
                object: scroll.contentView,
                queue: .main
            ) { [weak self] _ in
                MainActor.assumeIsolated { self?.handleBoundsDidChange() }
            }
            liveScrollObserver = center.addObserver(
                forName: NSScrollView.willStartLiveScrollNotification,
                object: scroll,
                queue: .main
            ) { [weak self] _ in
                MainActor.assumeIsolated { self?.restoringOffset = nil }
            }

            scrollView = scroll
            tableView = table
            tableColumn = column
            return scroll
        }

        func teardown() {
            let center = NotificationCenter.default
            if let boundsObserver { center.removeObserver(boundsObserver) }
            if let liveScrollObserver { center.removeObserver(liveScrollObserver) }
            boundsObserver = nil
            liveScrollObserver = nil
            for task in runTasks.values { task.cancel() }
            runTasks.removeAll()
            recycledCells.removeAll()
        }

        func update(
            store: WorkStore,
            entries: [WorkTreeProjection.Entry],
            unboundRows: [WorkTable.Row],
            fields: [WorkTable.Field],
            tablePalette: OutlinerTablePalette
        ) {
            let storeChanged = self.store !== store
            let projectionRevision = store.projection.revision
            let projectionChanged = storeChanged || lastProjectionRevision != projectionRevision
            let paletteChanged = self.tablePalette != tablePalette
            let fieldsChanged = self.fields != fields

            var idsChanged = entries.count != self.entries.count || unboundRows.count != self.unboundRows.count
            if !idsChanged {
                for index in entries.indices where entries[index].id != self.entries[index].id {
                    idsChanged = true
                    break
                }
            }
            if !idsChanged {
                for index in unboundRows.indices where unboundRows[index].id != self.unboundRows[index].id {
                    idsChanged = true
                    break
                }
            }

            self.store = store
            self.entries = entries
            self.unboundRows = unboundRows
            self.fields = fields
            lastProjectionRevision = projectionRevision
            if paletteChanged {
                self.tablePalette = tablePalette
                heightCache.removeAll(keepingCapacity: true)
            }
            if fieldsChanged {
                heightCache.removeAll(keepingCapacity: true)
            }

            pruneStaleRunReads()

            guard let table = tableView else { return }
            let widthChanged = syncColumnWidthIfNeeded()
            if widthChanged {
                heightCache.removeAll(keepingCapacity: true)
            }

            if idsChanged || !hasLoadedOnce {
                hasLoadedOnce = true
                if lastLayoutWidth > 0 { hasLoadedWithWidth = true }
                advanceHeightEpoch(resetDisplayedHeights: true)
                reloadTable(table)
                table.tile()
                tryRestoreScrollIfNeeded()
                syncVisibleRunReads()
                return
            }

            let layout = currentColumnLayout()
            let fullReconfigure = paletteChanged || fieldsChanged || widthChanged
            if fullReconfigure {
                advanceHeightEpoch(resetDisplayedHeights: true)
            } else if projectionChanged {
                advanceHeightEpoch(resetDisplayedHeights: false)
            }

            var changedHeights = IndexSet()
            for rowIndex in table.visibleRowIndices(limit: totalRowCount) {
                refreshVisibleRow(
                    rowIndex,
                    in: table,
                    layout: layout,
                    forceReconfigure: fullReconfigure,
                    checkHeight: !fullReconfigure && projectionChanged,
                    changedHeights: &changedHeights
                )
            }

            if fullReconfigure {
                if totalRowCount > 0 {
                    updateRowHeightsSynchronously(IndexSet(integersIn: 0..<totalRowCount), in: table)
                    table.tile()
                }
            } else if !changedHeights.isEmpty {
                updateRowHeightsSynchronously(changedHeights, in: table)
                table.tile()
            }

            tryRestoreScrollIfNeeded()
            syncVisibleRunReads()
        }

        // MARK: - NSTableViewDataSource

        func numberOfRows(in tableView: NSTableView) -> Int {
            totalRowCount
        }

        // MARK: - NSTableViewDelegate

        func tableView(_ tableView: NSTableView, heightOfRow row: Int) -> CGFloat {
            let layout = currentColumnLayout()
            let height = measureRowHeight(at: row, layout: layout)
            recordDisplayedHeight(height, forRow: row)
            return height
        }

        func tableView(_ tableView: NSTableView, viewFor tableColumn: NSTableColumn?, row: Int) -> NSView? {
            let cell = (tableView.makeView(withIdentifier: Self.cellIdentifier, owner: nil) as? OutlinerRowView)
                ?? recycledCells.popLast()
                ?? makeCellView()
            let presentation = makePresentation(at: row)
            configure(cell, with: presentation, layout: currentColumnLayout())
            return cell
        }

        func tableView(_ tableView: NSTableView, didRemove rowView: NSTableRowView, forRow row: Int) {
            // `reloadData()` bypasses AppKit's cell reuse queue; stash removed cells during reload so filter edits recycle them.
            guard isReloading,
                  recycledCells.count < 64,
                  rowView.numberOfColumns > 0,
                  let cell = rowView.view(atColumn: 0) as? OutlinerRowView else { return }
            cell.prepareForReuse()
            cell.removeFromSuperview()
            recycledCells.append(cell)
        }

        private func reloadTable(_ table: NSTableView) {
            isReloading = true
            table.reloadData()
            isReloading = false
        }

        func tableView(_ tableView: NSTableView, shouldSelectRow row: Int) -> Bool {
            false
        }

        // MARK: - Layout & Width Synchronization

        private func syncColumnWidthIfNeeded() -> Bool {
            guard let scroll = scrollView, let column = tableColumn else { return false }
            let width = scroll.contentView.bounds.width
            guard width > 0 else { return false }
            let changed = abs(column.width - width) > 0.5 || abs(lastLayoutWidth - width) > 0.5
            if changed {
                column.width = width
                lastLayoutWidth = width
            }
            return changed
        }

        private func handleLayoutWidthChange(_ width: CGFloat) {
            guard !isUpdatingLayoutWidth, width > 0, let table = tableView, let column = tableColumn else { return }
            let widthChanged = abs(width - lastLayoutWidth) > 0.5
            let needsInitialLoad = !hasLoadedWithWidth && totalRowCount > 0
            guard needsInitialLoad || widthChanged else { return }

            isUpdatingLayoutWidth = true
            defer { isUpdatingLayoutWidth = false }

            lastLayoutWidth = width
            column.width = width
            heightCache.removeAll(keepingCapacity: true)
            advanceHeightEpoch(resetDisplayedHeights: true)

            if totalRowCount > 0 {
                if !hasLoadedWithWidth {
                    hasLoadedOnce = true
                    hasLoadedWithWidth = true
                    reloadTable(table)
                } else {
                    updateRowHeightsSynchronously(IndexSet(integersIn: 0..<totalRowCount), in: table)
                }
                table.tile()
                table.layoutSubtreeIfNeeded()
                let layout = currentColumnLayout()
                table.enumerateAvailableRowViews { rowView, _ in
                    if let cell = rowView.view(atColumn: 0) as? OutlinerRowView {
                        cell.updateLayout(layout)
                    }
                }
            }
            tryRestoreScrollIfNeeded()
            syncVisibleRunReads()
        }

        private func updateRowHeightsSynchronously(_ indexes: IndexSet, in table: NSTableView) {
            NSAnimationContext.runAnimationGroup { context in
                context.duration = 0
                context.allowsImplicitAnimation = false
                table.noteHeightOfRows(withIndexesChanged: indexes)
            }
        }

        private func currentColumnLayout() -> OutlinerColumnLayout {
            let boundsWidth = scrollView?.contentView.bounds.width ?? 0
            let width = boundsWidth > 0 ? boundsWidth : lastLayoutWidth
            return OutlinerColumnLayout(fields: fields, totalWidth: width)
        }

        // MARK: - Scroll Persistence

        private func currentScrollOffset() -> Double {
            guard let scroll = scrollView else { return 0 }
            return max(0, Double(scroll.contentView.bounds.minY + scroll.contentInsets.top))
        }

        private func tryRestoreScrollIfNeeded() {
            guard let target = restoringOffset, let scroll = scrollView, let table = tableView else { return }
            let current = currentScrollOffset()
            if abs(current - target) <= 0.5 {
                restoringOffset = nil
                return
            }
            let maximum = max(
                0,
                Double(table.frame.height + scroll.contentInsets.top + scroll.contentInsets.bottom - scroll.contentView.bounds.height)
            )
            guard maximum >= target else { return }
            isRestoringProgrammatically = true
            scroll.contentView.scroll(to: NSPoint(x: 0, y: CGFloat(target) - scroll.contentInsets.top))
            scroll.reflectScrolledClipView(scroll.contentView)
            isRestoringProgrammatically = false
            restoringOffset = nil
        }

        private func handleBoundsDidChange() {
            guard !isRestoringProgrammatically else { return }
            if restoringOffset != nil {
                tryRestoreScrollIfNeeded()
                guard restoringOffset == nil else { return }
            }
            store.noteScroll(currentScrollOffset(), on: .allWork)
            if verifiedRowsAtCurrentEpoch < totalRowCount {
                syncVisibleRowHeightsIfNeeded()
            }
            syncVisibleRunReads()
        }

        private func advanceHeightEpoch(resetDisplayedHeights: Bool) {
            heightEpoch &+= 1
            verifiedRowsAtCurrentEpoch = 0
            if resetDisplayedHeights {
                displayedHeights.removeAll(keepingCapacity: true)
            }
        }

        private func recordDisplayedHeight(_ height: CGFloat, forRow row: Int) {
            if displayedHeights[row]?.epoch != heightEpoch {
                verifiedRowsAtCurrentEpoch += 1
            }
            displayedHeights[row] = RowHeightState(height: height, epoch: heightEpoch)
        }

        private func syncVisibleRowHeightsIfNeeded() {
            guard let table = tableView, totalRowCount > 0 else { return }
            var unverified: [Int] = []
            for rowIndex in table.visibleRowIndices(limit: totalRowCount)
                where displayedHeights[rowIndex]?.epoch != heightEpoch {
                unverified.append(rowIndex)
            }
            guard !unverified.isEmpty else { return }
            let layout = currentColumnLayout()
            var changedHeights = IndexSet()
            for rowIndex in unverified {
                scrollHeightChecks += 1
                let measuredHeight = measureRowHeight(at: rowIndex, layout: layout)
                if let previous = displayedHeights[rowIndex]?.height, abs(previous - measuredHeight) > 0.5 {
                    changedHeights.insert(rowIndex)
                }
                recordDisplayedHeight(measuredHeight, forRow: rowIndex)
            }
            if !changedHeights.isEmpty {
                updateRowHeightsSynchronously(changedHeights, in: table)
                table.tile()
            }
        }

        // MARK: - Mounted-Only Run Loading

        private func pruneStaleRunReads() {
            let live = store.projection.liveRunPositions
            for position in resolvedRunNames.keys where !live.contains(position) {
                resolvedRunNames.removeValue(forKey: position)
            }
            for position in Array(runTasks.keys) where !live.contains(position) {
                runTasks.removeValue(forKey: position)?.cancel()
            }
        }

        private func syncVisibleRunReads() {
            guard let table = tableView, totalRowCount > 0 else {
                for task in runTasks.values { task.cancel() }
                runTasks.removeAll()
                return
            }
            var visiblePositions: Set<WorkTreeProjection.RunPosition> = []
            var unrenderedPositions: Set<WorkTreeProjection.RunPosition> = []
            for rowIndex in table.visibleRowIndices(limit: entries.count) {
                let entry = entries[rowIndex]
                guard let reports = store.projection.states[entry.id], !reports.isEmpty else { continue }
                let renderedFlows = (table.view(atColumn: 0, row: rowIndex, makeIfNecessary: false) as? OutlinerRowView)?
                    .presentation?.flows
                for report in reports where report.cachedAt == nil {
                    guard let status = report.value.primaryRun else { continue }
                    let position = WorkTreeProjection.RunPosition(machine: report.machine, status: status)
                    guard store.projection.liveRunPositions.contains(position) else { continue }
                    visiblePositions.insert(position)
                    if let resolved = resolvedRunNames[position],
                       let renderedFlows,
                       renderedFlows.contains(where: { $0.position == position && $0.name != resolved }) {
                        unrenderedPositions.insert(position)
                    }
                }
            }

            for position in Array(runTasks.keys) where !visiblePositions.contains(position) {
                runTasks.removeValue(forKey: position)?.cancel()
            }

            var positionsToRefresh = unrenderedPositions
            for position in visiblePositions {
                if resolvedRunNames[position] != nil { continue }
                guard let reading = store.runReading(at: position) else { continue }
                if let run = reading.value {
                    resolvedRunNames[position] = workFlowName(run)
                    positionsToRefresh.insert(position)
                    continue
                }
                guard runTasks[position] == nil else { continue }
                let store = self.store
                runTasks[position] = Task { [weak self] in
                    await store.readRun(at: position)
                    guard !Task.isCancelled else { return }
                    self?.handleRunReadCompleted(position)
                }
            }
            if !positionsToRefresh.isEmpty {
                refreshVisibleRows(matching: positionsToRefresh)
            }
        }

        private func handleRunReadCompleted(_ position: WorkTreeProjection.RunPosition) {
            runTasks.removeValue(forKey: position)
            guard store.projection.liveRunPositions.contains(position),
                  let run = store.runReading(at: position)?.value else { return }
            let name = workFlowName(run)
            let changed = resolvedRunNames[position] != name
            resolvedRunNames[position] = name
            if changed || hasVisibleRowNeedingFlowName(name, for: position) {
                refreshVisibleRows(matching: [position])
            }
        }

        private func hasVisibleRowNeedingFlowName(
            _ name: String,
            for position: WorkTreeProjection.RunPosition
        ) -> Bool {
            guard let table = tableView else { return false }
            for rowIndex in table.visibleRowIndices(limit: entries.count) {
                guard let cell = table.view(atColumn: 0, row: rowIndex, makeIfNecessary: false) as? OutlinerRowView,
                      let flows = cell.presentation?.flows else { continue }
                if flows.contains(where: { $0.position == position && $0.name != name }) {
                    return true
                }
            }
            return false
        }

        private func refreshVisibleRows(matching positions: Set<WorkTreeProjection.RunPosition>) {
            guard let table = tableView else { return }
            visibleRunRefreshes += 1
            let layout = currentColumnLayout()
            var changedHeights = IndexSet()
            for rowIndex in table.visibleRowIndices(limit: entries.count) {
                let entry = entries[rowIndex]
                let matches = (store.projection.states[entry.id] ?? []).contains { report in
                    guard report.cachedAt == nil, let status = report.value.primaryRun else { return false }
                    return positions.contains(WorkTreeProjection.RunPosition(machine: report.machine, status: status))
                }
                guard matches else { continue }
                refreshVisibleRow(
                    rowIndex,
                    in: table,
                    layout: layout,
                    forceReconfigure: false,
                    checkHeight: true,
                    changedHeights: &changedHeights
                )
            }
            if !changedHeights.isEmpty {
                updateRowHeightsSynchronously(changedHeights, in: table)
                table.tile()
            }
        }

        private func refreshVisibleRow(
            _ rowIndex: Int,
            in table: NSTableView,
            layout: OutlinerColumnLayout,
            forceReconfigure: Bool,
            checkHeight: Bool,
            changedHeights: inout IndexSet
        ) {
            let presentation = makePresentation(at: rowIndex)
            if checkHeight {
                let measuredHeight = measureRowHeight(for: presentation, layout: layout)
                if let previous = displayedHeights[rowIndex]?.height, abs(previous - measuredHeight) > 0.5 {
                    changedHeights.insert(rowIndex)
                }
                recordDisplayedHeight(measuredHeight, forRow: rowIndex)
            }
            if let cell = table.view(atColumn: 0, row: rowIndex, makeIfNecessary: false) as? OutlinerRowView,
               forceReconfigure || cell.presentation != presentation {
                configure(cell, with: presentation, layout: layout)
            }
        }

        // MARK: - Presentation & Cell Configuration

        private func makePresentation(at rowIndex: Int) -> WorkRowPresentation {
            if rowIndex < entries.count {
                let entry = entries[rowIndex]
                return WorkRowPresentation(
                    entry: entry,
                    store: store,
                    flowName: { resolvedRunNames[$0] }
                )
            }
            let unbound = unboundRows[rowIndex - entries.count]
            return WorkRowPresentation(row: unbound, store: store, flowName: { _ in nil })
        }

        private func makeCellView() -> OutlinerRowView {
            let cell = OutlinerRowView()
            cell.identifier = Self.cellIdentifier
            return cell
        }

        private func configure(
            _ cell: OutlinerRowView,
            with presentation: WorkRowPresentation,
            layout: OutlinerColumnLayout
        ) {
            let place = presentation.id
            let workId = presentation.workId
            cell.configure(
                presentation: presentation,
                layout: layout,
                tablePalette: tablePalette,
                onNavigate: { [weak self] in
                    self?.store.navigate(to: .init(place: place))
                },
                onToggleAttendance: workId.map { id in
                    { [weak self] in self?.toggleAttendance(id) }
                },
                contextMenuProvider: workId.map { id in
                    { [weak self] in self?.makeContextMenu(for: id) }
                }
            )
        }

        private func toggleAttendance(_ workId: WorkId) {
            if store.isAttended(workId) {
                store.unattend(workId)
            } else {
                store.attend(workId)
            }
        }

        private func makeContextMenu(for workId: WorkId) -> NSMenu {
            let attended = store.isAttended(workId)
            let menu = NSMenu()
            menu.autoenablesItems = false
            let item = NSMenuItem(
                title: attended ? "Unattend" : "Attend",
                action: #selector(handleAttendanceMenuItem(_:)),
                keyEquivalent: ""
            )
            item.target = self
            item.representedObject = workId
            item.isEnabled = store.canSetAttended(workId)
            menu.addItem(item)
            return menu
        }

        @objc private func handleAttendanceMenuItem(_ sender: NSMenuItem) {
            guard let workId = sender.representedObject as? WorkId else { return }
            toggleAttendance(workId)
        }

        // MARK: - Height Measurement

        private func measureRowHeight(at rowIndex: Int, layout: OutlinerColumnLayout) -> CGFloat {
            let attendanceMin: CGFloat = fields.contains(.attendance) && rowIndex < entries.count
                ? HitTarget.minimum : 0
            guard layout.totalWidth > 0 else {
                return max(tablePalette.textLineHeight, attendanceMin) + Self.rowGap
            }

            // O(1) fast path for Work rows without Machine reports whose title/subtitle fit on one line.
            if rowIndex < entries.count {
                let entry = entries[rowIndex]
                let reports = store.projection.states[entry.id]
                if reports == nil || reports?.isEmpty == true,
                   let workSlot = layout.slot(for: .work) {
                    let indent = CGFloat(WorkRowPresentation.clampedDepth(entry.depth)) * Spacing.sm
                    let available = max(0, workSlot.width - indent)
                    let title = entry.work.title
                    if tablePalette.fitsSingleLine(title, width: available) {
                        if let subtitle = WorkRowPresentation.subtitle(for: entry.work) {
                            if tablePalette.fitsSingleLine(subtitle, isMeta: true, width: available) {
                                let content = tablePalette.textLineHeight + Spacing.xxs + tablePalette.metaLineHeight
                                return max(content, attendanceMin) + Self.rowGap
                            }
                        } else {
                            return max(tablePalette.textLineHeight, attendanceMin) + Self.rowGap
                        }
                    }
                }
            }

            return measureRowHeight(for: makePresentation(at: rowIndex), layout: layout)
        }

        private func measureRowHeight(for presentation: WorkRowPresentation, layout: OutlinerColumnLayout) -> CGFloat {
            let attendanceMin: CGFloat = fields.contains(.attendance) && presentation.attendance != nil
                ? HitTarget.minimum : 0
            guard layout.totalWidth > 0 else {
                return max(tablePalette.textLineHeight, attendanceMin) + Self.rowGap
            }

            let widthBucket = Int(round(layout.totalWidth))
            let signature = heightSignature(for: presentation)
            if let cached = heightCache[presentation.id],
               cached.widthBucket == widthBucket,
               cached.signature == signature {
                return cached.height
            }

            var contentHeight = attendanceMin
            for slot in layout.slots {
                switch slot.field {
                case .work:
                    let indent = CGFloat(presentation.clampedDepth) * Spacing.sm
                    let available = max(1, slot.width - indent)
                    var height = tablePalette.measureTextHeight(presentation.title, width: available)
                    if let subtitle = presentation.subtitle {
                        height += Spacing.xxs + tablePalette.measureTextHeight(subtitle, isMeta: true, width: available)
                    }
                    contentHeight = max(contentHeight, height)
                case .state:
                    guard !presentation.states.isEmpty else { break }
                    var height: CGFloat = 0
                    var count = 0
                    let available = max(1, slot.width)
                    for item in presentation.states {
                        if count > 0 { height += Spacing.xs }
                        height += tablePalette.measureTextHeight(item.text, width: available, maxLines: item.maxLines)
                        count += 1
                        if let evidence = item.evidence {
                            height += Spacing.xs + tablePalette.measureTextHeight(evidence, isMeta: true, width: available)
                            count += 1
                        }
                    }
                    contentHeight = max(contentHeight, height)
                case .flow:
                    var height: CGFloat = 0
                    var count = 0
                    let available = max(1, slot.width)
                    for flow in presentation.flows {
                        guard let name = flow.name else { continue }
                        if count > 0 { height += Spacing.xs }
                        height += tablePalette.measureTextHeight(name, width: available)
                        count += 1
                    }
                    contentHeight = max(contentHeight, height)
                case .checkpoints:
                    guard !presentation.checkpoints.isEmpty else { break }
                    var height: CGFloat = 0
                    let available = max(1, slot.width)
                    for (index, checkpoint) in presentation.checkpoints.enumerated() {
                        if index > 0 { height += Spacing.xs }
                        height += tablePalette.measureTextHeight(checkpoint.question, width: available)
                    }
                    contentHeight = max(contentHeight, height)
                case .attendance:
                    if presentation.attendance != nil {
                        contentHeight = max(contentHeight, HitTarget.minimum)
                    }
                }
            }

            let total = max(tablePalette.textLineHeight, contentHeight) + Self.rowGap
            heightCache[presentation.id] = CachedRowHeight(
                widthBucket: widthBucket,
                signature: signature,
                height: total
            )
            return total
        }

        private func heightSignature(for presentation: WorkRowPresentation) -> Int {
            var hasher = Hasher()
            hasher.combine(fields)
            hasher.combine(presentation.title)
            hasher.combine(presentation.subtitle)
            hasher.combine(presentation.clampedDepth)
            for item in presentation.states {
                hasher.combine(item.text)
                hasher.combine(item.maxLines)
                hasher.combine(item.evidence)
            }
            for flow in presentation.flows {
                hasher.combine(flow.name)
            }
            for checkpoint in presentation.checkpoints {
                hasher.combine(checkpoint.question)
            }
            hasher.combine(presentation.attendance != nil)
            return hasher.finalize()
        }
    }
}

private extension NSTableView {
    func visibleRowIndices(limit: Int? = nil) -> Range<Int> {
        let visible = rows(in: visibleRect)
        guard visible.length > 0 else { return 0..<0 }
        let upper = min(limit ?? numberOfRows, visible.location + visible.length)
        return visible.location < upper ? visible.location..<upper : 0..<0
    }
}

@MainActor
private func makeOutlinerLabel() -> NSTextField {
    let field = NSTextField(wrappingLabelWithString: "")
    field.isEditable = false
    field.isSelectable = false
    field.drawsBackground = false
    field.isBezeled = false
    field.usesSingleLineMode = false
    field.allowsDefaultTighteningForTruncation = false
    field.lineBreakMode = .byWordWrapping
    return field
}

private func makeFocusRingLayer(cornerRadius: CGFloat) -> CALayer {
    let layer = CALayer()
    layer.borderWidth = 2
    layer.cornerRadius = cornerRadius
    layer.isHidden = true
    return layer
}

private final class OutlinerScrollView: NSScrollView {
    var onAfterLayout: ((CGFloat) -> Void)?

    override func layout() {
        super.layout()
        onAfterLayout?(contentView.bounds.width)
    }
}

private final class OutlinerTableView: NSTableView {
    override func hitTest(_ point: NSPoint) -> NSView? {
        let local = convert(point, from: superview)
        guard bounds.contains(local) else { return nil }
        let hitRow = row(at: local)
        if hitRow >= 0, let cell = view(atColumn: 0, row: hitRow, makeIfNecessary: false) as? OutlinerRowView {
            let pointInCell = cell.convert(local, from: self)
            if let interactive = cell.hitTestInteractive(pointInCell) {
                return interactive
            }
        }
        return super.hitTest(point)
    }

    override func validateProposedFirstResponder(_ responder: NSResponder, for event: NSEvent?) -> Bool {
        responder is OutlinerWorkButton || responder is OutlinerAttendanceButton
    }

    override func accessibilityChildren() -> [Any]? {
        visibleRowIndices().compactMap { view(atColumn: 0, row: $0, makeIfNecessary: false) }
    }
}

private final class OutlinerRowView: NSTableCellView {
    private static let textInsetHorizontal: CGFloat = 2

    private(set) var presentation: WorkRowPresentation?
    private var layoutSpec = OutlinerColumnLayout(fields: [], totalWidth: 0)
    private var tablePalette: OutlinerTablePalette?
    private var lastLaidOutWidth: CGFloat = -1

    private let workButton = OutlinerWorkButton()
    private var stateLabels: [NSTextField] = []
    private var flowLabels: [NSTextField] = []
    private var checkpointLabels: [NSTextField] = []
    private let attendanceButton = OutlinerAttendanceButton()

    override var isFlipped: Bool { true }

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        wantsLayer = true
        layer?.masksToBounds = false
        addSubview(workButton)
        addSubview(attendanceButton)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError() }

    func configure(
        presentation: WorkRowPresentation,
        layout: OutlinerColumnLayout,
        tablePalette: OutlinerTablePalette,
        onNavigate: @escaping () -> Void,
        onToggleAttendance: (() -> Void)?,
        contextMenuProvider: (() -> NSMenu?)?
    ) {
        self.presentation = presentation
        self.layoutSpec = layout
        self.tablePalette = tablePalette

        workButton.configure(
            title: presentation.title,
            subtitle: presentation.subtitle,
            tablePalette: tablePalette,
            onPress: onNavigate,
            contextMenuProvider: contextMenuProvider
        )

        var stateIndex = 0
        let stateCount = presentation.states.reduce(0) { $0 + 1 + ($1.evidence == nil ? 0 : 1) }
        syncLabels(&stateLabels, count: stateCount)
        for item in presentation.states {
            configureLabel(
                stateLabels[stateIndex],
                text: item.text,
                maxLines: item.maxLines,
                tooltip: item.tooltip,
                tablePalette: tablePalette
            )
            stateIndex += 1
            if let evidence = item.evidence {
                configureLabel(
                    stateLabels[stateIndex],
                    text: evidence,
                    isMeta: true,
                    tooltip: nil,
                    tablePalette: tablePalette
                )
                stateIndex += 1
            }
        }

        let visibleFlows = presentation.flows.compactMap { flow -> (String, String)? in
            guard let name = flow.name else { return nil }
            return (name, flow.tooltip)
        }
        syncLabels(&flowLabels, count: visibleFlows.count)
        for (index, flow) in visibleFlows.enumerated() {
            configureLabel(flowLabels[index], text: flow.0, tooltip: flow.1, tablePalette: tablePalette)
        }

        syncLabels(&checkpointLabels, count: presentation.checkpoints.count)
        for (index, checkpoint) in presentation.checkpoints.enumerated() {
            configureLabel(checkpointLabels[index], text: checkpoint.question, tooltip: checkpoint.tooltip, tablePalette: tablePalette)
        }

        if let attendance = presentation.attendance, layout.slot(for: .attendance) != nil {
            attendanceButton.isHidden = false
            attendanceButton.configure(
                isAttended: attendance.isAttended,
                title: attendance.title,
                isEnabled: attendance.isEnabled,
                tablePalette: tablePalette,
                onPress: onToggleAttendance
            )
        } else {
            attendanceButton.isHidden = true
        }

        layoutChildren()
    }

    override func prepareForReuse() {
        super.prepareForReuse()
        attendanceButton.resetHover()
    }

    func hitTestInteractive(_ pointInCell: NSPoint) -> NSView? {
        if !workButton.isHidden && workButton.frame.contains(pointInCell) {
            return workButton
        }
        if !attendanceButton.isHidden && attendanceButton.frame.contains(pointInCell) {
            return attendanceButton
        }
        return nil
    }

    func updateLayout(_ layout: OutlinerColumnLayout) {
        layoutSpec = layout
        layoutChildren()
    }

    override func layout() {
        super.layout()
        if abs(bounds.width - lastLaidOutWidth) > 0.5 {
            layoutChildren()
        }
    }

    override func accessibilityChildren() -> [Any]? {
        var children: [Any] = [workButton]
        for label in stateLabels where !label.isHidden { children.append(label) }
        for label in flowLabels where !label.isHidden { children.append(label) }
        for label in checkpointLabels where !label.isHidden { children.append(label) }
        if !attendanceButton.isHidden { children.append(attendanceButton) }
        return children
    }

    private func syncLabels(_ pool: inout [NSTextField], count: Int) {
        while pool.count < count {
            let field = makeOutlinerLabel()
            addSubview(field)
            pool.append(field)
        }
        for index in count..<pool.count {
            pool[index].isHidden = true
        }
    }

    private func configureLabel(
        _ label: NSTextField,
        text: String,
        isMeta: Bool = false,
        maxLines: Int? = nil,
        tooltip: String?,
        tablePalette: OutlinerTablePalette
    ) {
        if label.stringValue != text { label.stringValue = text }
        let font = isMeta ? tablePalette.metaFont : tablePalette.textFont
        if label.font !== font { label.font = font }
        label.textColor = tablePalette.textSecondary
        let lines = maxLines ?? 0
        if label.maximumNumberOfLines != lines { label.maximumNumberOfLines = lines }
        let breakMode: NSLineBreakMode = maxLines != nil ? .byTruncatingTail : .byWordWrapping
        if label.lineBreakMode != breakMode { label.lineBreakMode = breakMode }
        label.cell?.truncatesLastVisibleLine = maxLines != nil
        if label.toolTip != tooltip { label.toolTip = tooltip }
        if label.isHidden { label.isHidden = false }
    }

    private func layoutLabelColumn(
        _ pool: [NSTextField],
        in slot: OutlinerColumnLayout.Slot,
        tablePalette: OutlinerTablePalette
    ) {
        var y: CGFloat = 0
        let available = max(0, slot.width)
        for label in pool where !label.isHidden {
            let isMeta = label.font === tablePalette.metaFont
            let maxLines = label.maximumNumberOfLines > 0 ? label.maximumNumberOfLines : nil
            let height = tablePalette.measureTextHeight(
                label.stringValue,
                isMeta: isMeta,
                width: available,
                maxLines: maxLines
            )
            label.frame = NSRect(
                x: slot.x - Self.textInsetHorizontal,
                y: y,
                width: available + Self.textInsetHorizontal * 2,
                height: height
            )
            y += height + Spacing.xs
        }
    }

    private func layoutChildren() {
        guard let presentation, let tablePalette else { return }
        lastLaidOutWidth = bounds.width

        for slot in layoutSpec.slots {
            switch slot.field {
            case .work:
                let indent = CGFloat(presentation.clampedDepth) * Spacing.sm
                let available = max(0, slot.width - indent)
                let height = workButton.layoutContent(width: available)
                workButton.frame = NSRect(x: slot.x + indent, y: 0, width: available, height: height)
            case .state:
                layoutLabelColumn(stateLabels, in: slot, tablePalette: tablePalette)
            case .flow:
                layoutLabelColumn(flowLabels, in: slot, tablePalette: tablePalette)
            case .checkpoints:
                layoutLabelColumn(checkpointLabels, in: slot, tablePalette: tablePalette)
            case .attendance:
                if !attendanceButton.isHidden {
                    attendanceButton.frame = NSRect(x: slot.x, y: 0, width: HitTarget.minimum, height: HitTarget.minimum)
                }
            }
        }

        if layoutSpec.slot(for: .state) == nil {
            for label in stateLabels { label.isHidden = true }
        }
        if layoutSpec.slot(for: .flow) == nil {
            for label in flowLabels { label.isHidden = true }
        }
        if layoutSpec.slot(for: .checkpoints) == nil {
            for label in checkpointLabels { label.isHidden = true }
        }
        if layoutSpec.slot(for: .attendance) == nil {
            attendanceButton.isHidden = true
        }
    }
}

private final class OutlinerWorkButton: NSControl {
    private static let textInsetHorizontal: CGFloat = 2

    private let titleLabel = makeOutlinerLabel()
    private let subtitleLabel = makeOutlinerLabel()
    private let focusRingLayer = makeFocusRingLayer(cornerRadius: CornerRadius.row)

    private var tablePalette: OutlinerTablePalette?
    private var onPress: (() -> Void)?
    private var contextMenuProvider: (() -> NSMenu?)?
    private var trackingMouseDown = false

    override var isFlipped: Bool { true }
    override var acceptsFirstResponder: Bool { true }

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        wantsLayer = true
        layer?.masksToBounds = false
        focusRingType = .none
        subtitleLabel.isHidden = true
        addSubview(titleLabel)
        addSubview(subtitleLabel)
        layer?.addSublayer(focusRingLayer)
        setAccessibilityElement(true)
        setAccessibilityRole(.button)
        setAccessibilityChildren([titleLabel])
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError() }

    func configure(
        title: String,
        subtitle: String?,
        tablePalette: OutlinerTablePalette,
        onPress: @escaping () -> Void,
        contextMenuProvider: (() -> NSMenu?)?
    ) {
        let paletteChanged = self.tablePalette != tablePalette
        self.tablePalette = tablePalette
        self.onPress = onPress
        self.contextMenuProvider = contextMenuProvider

        if titleLabel.stringValue != title {
            titleLabel.stringValue = title
            toolTip = title
            setAccessibilityLabel(title)
        }
        if paletteChanged {
            titleLabel.font = tablePalette.textFont
            titleLabel.textColor = tablePalette.text
            subtitleLabel.font = tablePalette.metaFont
            subtitleLabel.textColor = tablePalette.textSecondary
            focusRingLayer.borderColor = tablePalette.keyboardFocus.cgColor
        }

        if let subtitle {
            if subtitleLabel.stringValue != subtitle { subtitleLabel.stringValue = subtitle }
            if subtitleLabel.isHidden {
                subtitleLabel.isHidden = false
                setAccessibilityChildren([titleLabel, subtitleLabel])
            }
        } else if !subtitleLabel.isHidden || !subtitleLabel.stringValue.isEmpty {
            subtitleLabel.stringValue = ""
            subtitleLabel.isHidden = true
            setAccessibilityChildren([titleLabel])
        }
    }

    func layoutContent(width: CGFloat) -> CGFloat {
        guard let tablePalette else { return 0 }
        let safeWidth = max(0, width)
        let titleHeight = tablePalette.measureTextHeight(titleLabel.stringValue, width: safeWidth)
        titleLabel.frame = NSRect(
            x: -Self.textInsetHorizontal,
            y: 0,
            width: safeWidth + Self.textInsetHorizontal * 2,
            height: titleHeight
        )
        var total = titleHeight
        if !subtitleLabel.isHidden {
            let subtitleHeight = tablePalette.measureTextHeight(subtitleLabel.stringValue, isMeta: true, width: safeWidth)
            subtitleLabel.frame = NSRect(
                x: -Self.textInsetHorizontal,
                y: titleHeight + Spacing.xxs,
                width: safeWidth + Self.textInsetHorizontal * 2,
                height: subtitleHeight
            )
            total += Spacing.xxs + subtitleHeight
        }
        updateFocusRingFrame(size: NSSize(width: safeWidth, height: total))
        return total
    }

    override func layout() {
        super.layout()
        updateFocusRingFrame(size: bounds.size)
    }

    override func becomeFirstResponder() -> Bool {
        let accepted = super.becomeFirstResponder()
        if accepted { updateFocusRingVisibility(true) }
        return accepted
    }

    override func resignFirstResponder() -> Bool {
        let resigned = super.resignFirstResponder()
        if resigned { updateFocusRingVisibility(false) }
        return resigned
    }

    override func hitTest(_ point: NSPoint) -> NSView? {
        let local = convert(point, from: superview)
        return bounds.contains(local) ? self : nil
    }

    override func mouseDown(with event: NSEvent) {
        if event.modifierFlags.contains(.control) {
            trackingMouseDown = false
            super.mouseDown(with: event)
            return
        }
        // Trigger on mouseUp inside bounds so right-click, Control-click, and drags stay clean.
        trackingMouseDown = true
    }

    override func mouseUp(with event: NSEvent) {
        let wasTracking = trackingMouseDown
        trackingMouseDown = false
        guard wasTracking, !event.modifierFlags.contains(.control) else { return }
        let point = convert(event.locationInWindow, from: nil)
        if bounds.contains(point) {
            onPress?()
        }
    }

    override func keyDown(with event: NSEvent) {
        switch event.keyCode {
        case 36, 49, 76:
            onPress?()
        default:
            super.keyDown(with: event)
        }
    }

    override func menu(for event: NSEvent) -> NSMenu? {
        contextMenuProvider?()
    }

    override func accessibilityPerformPress() -> Bool {
        onPress?()
        return true
    }

    private func updateFocusRingVisibility(_ focused: Bool) {
        focusRingLayer.borderColor = tablePalette?.keyboardFocus.cgColor
        focusRingLayer.isHidden = !focused
    }

    private func updateFocusRingFrame(size: NSSize) {
        focusRingLayer.frame = NSRect(origin: .zero, size: size).insetBy(dx: -Spacing.xs, dy: -Spacing.xs)
    }
}

private final class OutlinerAttendanceButton: NSButton {
    private let focusRingLayer = makeFocusRingLayer(cornerRadius: CornerRadius.control)

    private var tablePalette: OutlinerTablePalette?
    private var onPress: (() -> Void)?
    private var isHovered = false
    private var lastIsAttended: Bool?

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        isBordered = false
        bezelStyle = .regularSquare
        title = ""
        imagePosition = .imageOnly
        imageScaling = .scaleNone
        focusRingType = .none
        wantsLayer = true
        layer?.cornerRadius = CornerRadius.control
        layer?.masksToBounds = false
        (cell as? NSButtonCell)?.imageDimsWhenDisabled = false
        layer?.addSublayer(focusRingLayer)
        target = self
        action = #selector(handlePress)
        addTrackingArea(NSTrackingArea(
            rect: .zero,
            options: [.mouseEnteredAndExited, .activeInKeyWindow, .inVisibleRect],
            owner: self,
            userInfo: nil
        ))
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError() }

    func configure(
        isAttended: Bool,
        title: String,
        isEnabled: Bool,
        tablePalette: OutlinerTablePalette,
        onPress: (() -> Void)?
    ) {
        let paletteChanged = self.tablePalette != tablePalette
        let attendedChanged = lastIsAttended != isAttended
        let enabledChanged = self.isEnabled != isEnabled
        self.tablePalette = tablePalette
        self.onPress = onPress
        self.lastIsAttended = isAttended
        if enabledChanged { self.isEnabled = isEnabled }
        if !isEnabled { isHovered = false }

        if paletteChanged || attendedChanged {
            image = isAttended ? tablePalette.unpinImage : tablePalette.pinImage
            toolTip = title
            setAccessibilityLabel(title)
        }
        if paletteChanged || enabledChanged {
            applyVisualState()
        }
    }

    func resetHover() {
        guard isHovered else { return }
        isHovered = false
        applyVisualState()
    }

    override func mouseEntered(with event: NSEvent) {
        isHovered = true
        applyVisualState()
    }

    override func mouseExited(with event: NSEvent) {
        isHovered = false
        applyVisualState()
    }

    override func becomeFirstResponder() -> Bool {
        let accepted = super.becomeFirstResponder()
        if accepted { focusRingLayer.isHidden = false }
        return accepted
    }

    override func resignFirstResponder() -> Bool {
        let resigned = super.resignFirstResponder()
        if resigned { focusRingLayer.isHidden = true }
        return resigned
    }

    override func layout() {
        super.layout()
        focusRingLayer.frame = bounds.insetBy(dx: -Spacing.xs, dy: -Spacing.xs)
    }

    @objc private func handlePress() {
        onPress?()
    }

    private func applyVisualState() {
        guard let tablePalette else { return }
        contentTintColor = !isEnabled
            ? tablePalette.textTertiary
            : (isHovered ? tablePalette.text : tablePalette.textSecondary)
        layer?.backgroundColor = (isEnabled && isHovered ? tablePalette.hoverFill : .clear).cgColor
        focusRingLayer.borderColor = tablePalette.keyboardFocus.cgColor
    }
}
