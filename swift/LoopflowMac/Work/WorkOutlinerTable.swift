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
        private struct HeightCacheKey: Hashable {
            let id: ViewAddress.Place
            let widthBucket: Int
            let signature: Int
        }

        private static let columnIdentifier = NSUserInterfaceItemIdentifier("outliner-row")
        private static let cellIdentifier = NSUserInterfaceItemIdentifier("outliner-cell")
        private static let rowGap: CGFloat = Spacing.sm
        private static let textInsetHorizontal: CGFloat = 2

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

        private var textLineHeight: CGFloat = 17
        private var metaLineHeight: CGFloat = 14
        private var maxTextCharWidth: CGFloat = 11
        private var maxMetaCharWidth: CGFloat = 9

        private var heightCache: [HeightCacheKey: CGFloat] = [:]
        private var displayedHeights: [Int: CGFloat] = [:]
        private var recycledCells: [OutlinerRowView] = []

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
            recomputeFontMetrics()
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
            if paletteChanged {
                self.tablePalette = tablePalette
                recomputeFontMetrics()
                heightCache.removeAll(keepingCapacity: true)
            }
            if fieldsChanged {
                heightCache.removeAll(keepingCapacity: true)
            }

            pruneStaleRunReads()

            guard let table = tableView else { return }
            syncColumnWidthIfNeeded()

            if idsChanged || !hasLoadedOnce {
                hasLoadedOnce = true
                if lastLayoutWidth > 0 { hasLoadedWithWidth = true }
                displayedHeights.removeAll(keepingCapacity: true)
                reloadTable(table)
                table.tile()
                tryRestoreScrollIfNeeded()
                syncVisibleRunReads()
                return
            }

            let layout = currentColumnLayout()
            let visible = table.rows(in: table.visibleRect)
            var changedHeights = IndexSet()

            if visible.length > 0 {
                let upper = min(totalRowCount, visible.location + visible.length)
                for rowIndex in visible.location..<upper {
                    let presentation = makePresentation(at: rowIndex, resolveRuns: true)
                    let measuredHeight = measureRowHeight(at: rowIndex, layout: layout)
                    if let previous = displayedHeights[rowIndex], abs(previous - measuredHeight) > 0.5 {
                        changedHeights.insert(rowIndex)
                    }
                    displayedHeights[rowIndex] = measuredHeight
                    if let cell = table.view(atColumn: 0, row: rowIndex, makeIfNecessary: false) as? OutlinerRowView {
                        if paletteChanged || fieldsChanged || cell.presentation != presentation {
                            configure(cell, with: presentation, layout: layout)
                        }
                    }
                }
            }

            if fieldsChanged || paletteChanged {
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
            displayedHeights[row] = height
            return height
        }

        func tableView(_ tableView: NSTableView, viewFor tableColumn: NSTableColumn?, row: Int) -> NSView? {
            let cell = (tableView.makeView(withIdentifier: Self.cellIdentifier, owner: nil) as? OutlinerRowView)
                ?? recycledCells.popLast()
                ?? makeCellView()
            let presentation = makePresentation(at: row, resolveRuns: true)
            configure(cell, with: presentation, layout: currentColumnLayout())
            return cell
        }

        func tableView(_ tableView: NSTableView, didRemove rowView: NSTableRowView, forRow row: Int) {
            guard isReloading,
                  recycledCells.count < 64,
                  rowView.numberOfColumns > 0,
                  let cell = rowView.view(atColumn: 0) as? OutlinerRowView else { return }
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

        private func syncColumnWidthIfNeeded() {
            guard let scroll = scrollView, let column = tableColumn else { return }
            let width = scroll.contentView.bounds.width
            guard width > 0 else { return }
            if abs(column.width - width) > 0.5 {
                column.width = width
                lastLayoutWidth = width
            }
        }

        private func handleLayoutWidthChange(_ width: CGFloat) {
            guard !isUpdatingLayoutWidth, width > 0, let table = tableView, let column = tableColumn else { return }
            let widthChanged = abs(width - lastLayoutWidth) > 0.5
            let needsInitialLoad = (!hasLoadedOnce || !hasLoadedWithWidth) && totalRowCount > 0
            guard needsInitialLoad || widthChanged else { return }

            isUpdatingLayoutWidth = true
            defer { isUpdatingLayoutWidth = false }

            lastLayoutWidth = width
            column.width = width
            heightCache.removeAll(keepingCapacity: true)
            displayedHeights.removeAll(keepingCapacity: true)

            if totalRowCount > 0 {
                if !hasLoadedOnce || !hasLoadedWithWidth {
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
            let width = max(lastLayoutWidth, scrollView?.contentView.bounds.width ?? 0)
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
                return
            }
            store.noteScroll(currentScrollOffset(), on: .allWork)
            syncVisibleRunReads()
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
            let visible = table.rows(in: table.visibleRect)
            var visiblePositions: Set<WorkTreeProjection.RunPosition> = []
            if visible.length > 0 {
                let upper = min(entries.count, visible.location + visible.length)
                if visible.location < upper {
                    for rowIndex in visible.location..<upper {
                        let entry = entries[rowIndex]
                        for report in store.projection.states[entry.id] ?? [] where report.cachedAt == nil {
                            guard let status = report.value.primaryRun else { continue }
                            let position = WorkTreeProjection.RunPosition(machine: report.machine, status: status)
                            guard store.projection.liveRunPositions.contains(position) else { continue }
                            visiblePositions.insert(position)
                        }
                    }
                }
            }

            for position in Array(runTasks.keys) where !visiblePositions.contains(position) {
                runTasks.removeValue(forKey: position)?.cancel()
            }

            for position in visiblePositions {
                guard let reading = store.runReading(at: position) else { continue }
                if let run = reading.value {
                    resolvedRunNames[position] = workFlowName(run)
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
        }

        private func handleRunReadCompleted(_ position: WorkTreeProjection.RunPosition) {
            runTasks.removeValue(forKey: position)
            guard store.projection.liveRunPositions.contains(position),
                  let run = store.runReading(at: position)?.value else { return }
            let name = workFlowName(run)
            guard resolvedRunNames[position] != name else { return }
            resolvedRunNames[position] = name

            guard let table = tableView else { return }
            let visible = table.rows(in: table.visibleRect)
            guard visible.length > 0 else { return }
            let layout = currentColumnLayout()
            let upper = min(entries.count, visible.location + visible.length)
            guard visible.location < upper else { return }
            var changedHeights = IndexSet()
            for rowIndex in visible.location..<upper {
                let entry = entries[rowIndex]
                let matches = (store.projection.states[entry.id] ?? []).contains {
                    $0.cachedAt == nil && $0.machine == position.machine && $0.value.primaryRun == position.status
                }
                guard matches else { continue }
                let presentation = makePresentation(at: rowIndex, resolveRuns: true)
                let newHeight = measureRowHeight(at: rowIndex, layout: layout)
                if let oldHeight = displayedHeights[rowIndex], abs(oldHeight - newHeight) > 0.5 {
                    changedHeights.insert(rowIndex)
                }
                displayedHeights[rowIndex] = newHeight
                if let cell = table.view(atColumn: 0, row: rowIndex, makeIfNecessary: false) as? OutlinerRowView {
                    configure(cell, with: presentation, layout: layout)
                }
            }
            if !changedHeights.isEmpty {
                updateRowHeightsSynchronously(changedHeights, in: table)
                table.tile()
            }
        }

        // MARK: - Presentation & Cell Configuration

        private func makePresentation(at rowIndex: Int, resolveRuns: Bool) -> WorkRowPresentation {
            if rowIndex < entries.count {
                let entry = entries[rowIndex]
                return WorkRowPresentation(
                    entry: entry,
                    store: store,
                    flowName: { [weak self] position in
                        guard let self else { return nil }
                        if let cached = self.resolvedRunNames[position] { return cached }
                        guard resolveRuns, let run = self.store.runReading(at: position)?.value else { return nil }
                        let name = workFlowName(run)
                        self.resolvedRunNames[position] = name
                        return name
                    }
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
                textLineHeight: textLineHeight,
                metaLineHeight: metaLineHeight,
                maxTextCharWidth: maxTextCharWidth,
                maxMetaCharWidth: maxMetaCharWidth,
                onNavigate: { [weak self] in
                    self?.store.navigate(to: .init(place: place))
                },
                onToggleAttendance: workId.map { id in
                    { [weak self] in
                        guard let self else { return }
                        if self.store.isAttended(id) {
                            self.store.unattend(id)
                        } else {
                            self.store.attend(id)
                        }
                    }
                },
                contextMenuProvider: workId.map { id in
                    { [weak self] in
                        self?.makeContextMenu(for: id)
                    }
                }
            )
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
            if store.isAttended(workId) {
                store.unattend(workId)
            } else {
                store.attend(workId)
            }
        }

        // MARK: - Height Measurement

        private func recomputeFontMetrics() {
            let manager = NSLayoutManager()
            textLineHeight = ceil(manager.defaultLineHeight(for: tablePalette.textFont))
            metaLineHeight = ceil(manager.defaultLineHeight(for: tablePalette.metaFont))
            maxTextCharWidth = max(1, ("M" as NSString).size(withAttributes: [.font: tablePalette.textFont]).width)
            maxMetaCharWidth = max(1, ("M" as NSString).size(withAttributes: [.font: tablePalette.metaFont]).width)
        }

        private func measureRowHeight(at rowIndex: Int, layout: OutlinerColumnLayout) -> CGFloat {
            let attendanceMin: CGFloat = fields.contains(.attendance) && rowIndex < entries.count
                ? HitTarget.minimum : 0
            guard layout.totalWidth > 0 else {
                return max(textLineHeight, attendanceMin) + Self.rowGap
            }

            // O(1) fast path for Work rows without Machine reports whose title/subtitle fit on one line.
            if rowIndex < entries.count {
                let entry = entries[rowIndex]
                let reports = store.projection.states[entry.id]
                if reports == nil || reports?.isEmpty == true,
                   let workSlot = layout.slot(for: .work) {
                    let indent = CGFloat(min(entry.depth, 5)) * Spacing.sm
                    let available = max(0, workSlot.width - indent)
                    let title = entry.work.title
                    let titleFits = available > 0
                        && !title.contains("\n")
                        && CGFloat(title.utf8.count) * maxTextCharWidth <= available
                    if titleFits {
                        if let shortName = entry.work.shortName,
                           shortName.caseInsensitiveCompare(title) != .orderedSame {
                            let subtitleFits = !shortName.contains("\n")
                                && CGFloat(shortName.utf8.count) * maxMetaCharWidth <= available
                            if subtitleFits {
                                return max(textLineHeight + Spacing.xxs + metaLineHeight, attendanceMin) + Self.rowGap
                            }
                        } else {
                            return max(textLineHeight, attendanceMin) + Self.rowGap
                        }
                    }
                }
            }

            let presentation = makePresentation(at: rowIndex, resolveRuns: false)
            let key = HeightCacheKey(
                id: presentation.id,
                widthBucket: Int(round(layout.totalWidth)),
                signature: heightSignature(for: presentation)
            )
            if let cached = heightCache[key] { return cached }

            var contentHeight = attendanceMin
            for slot in layout.slots {
                switch slot.field {
                case .work:
                    let indent = CGFloat(presentation.clampedDepth) * Spacing.sm
                    let available = max(1, slot.width - indent)
                    var height = measuredTextHeight(presentation.title, font: tablePalette.textFont, width: available, maxLines: nil)
                    if let subtitle = presentation.subtitle {
                        height += Spacing.xxs + measuredTextHeight(subtitle, font: tablePalette.metaFont, width: available, maxLines: nil)
                    }
                    contentHeight = max(contentHeight, height)
                case .state:
                    guard !presentation.states.isEmpty else { break }
                    var height: CGFloat = 0
                    var count = 0
                    let available = max(1, slot.width)
                    for item in presentation.states {
                        if count > 0 { height += Spacing.xs }
                        height += measuredTextHeight(item.text, font: tablePalette.textFont, width: available, maxLines: item.maxLines)
                        count += 1
                        if let evidence = item.evidence {
                            height += Spacing.xs
                            height += measuredTextHeight(evidence, font: tablePalette.metaFont, width: available, maxLines: nil)
                            count += 1
                        }
                    }
                    contentHeight = max(contentHeight, height)
                case .flow:
                    let names = presentation.flows.compactMap(\.name)
                    guard !names.isEmpty else { break }
                    var height: CGFloat = 0
                    let available = max(1, slot.width)
                    for (index, name) in names.enumerated() {
                        if index > 0 { height += Spacing.xs }
                        height += measuredTextHeight(name, font: tablePalette.textFont, width: available, maxLines: nil)
                    }
                    contentHeight = max(contentHeight, height)
                case .checkpoints:
                    guard !presentation.checkpoints.isEmpty else { break }
                    var height: CGFloat = 0
                    let available = max(1, slot.width)
                    for (index, checkpoint) in presentation.checkpoints.enumerated() {
                        if index > 0 { height += Spacing.xs }
                        height += measuredTextHeight(checkpoint.question, font: tablePalette.textFont, width: available, maxLines: nil)
                    }
                    contentHeight = max(contentHeight, height)
                case .attendance:
                    if presentation.attendance != nil {
                        contentHeight = max(contentHeight, HitTarget.minimum)
                    }
                }
            }

            let total = max(textLineHeight, contentHeight) + Self.rowGap
            heightCache[key] = total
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

        private func measuredTextHeight(_ text: String, font: NSFont, width: CGFloat, maxLines: Int?) -> CGFloat {
            let lineHeight = font === tablePalette.metaFont ? metaLineHeight : textLineHeight
            guard !text.isEmpty, width > 0 else { return lineHeight }
            let rect = (text as NSString).boundingRect(
                with: NSSize(width: width, height: .greatestFiniteMagnitude),
                options: [.usesLineFragmentOrigin, .usesFontLeading],
                attributes: [.font: font]
            )
            let natural = max(lineHeight, ceil(rect.height))
            if let maxLines {
                return min(natural, lineHeight * CGFloat(maxLines))
            }
            return natural
        }
    }
}

private final class OutlinerScrollView: NSScrollView {
    var onAfterLayout: ((CGFloat) -> Void)?

    override func layout() {
        super.layout()
        onAfterLayout?(contentView.bounds.width)
    }
}

private final class OutlinerTableView: NSTableView {
    override func validateProposedFirstResponder(_ responder: NSResponder, for event: NSEvent?) -> Bool {
        responder is OutlinerWorkButton || responder is OutlinerAttendanceButton
    }

    override func accessibilityChildren() -> [Any]? {
        let visible = rows(in: visibleRect)
        guard visible.length > 0 else { return [] }
        let upper = min(numberOfRows, visible.location + visible.length)
        guard visible.location < upper else { return [] }
        var children: [Any] = []
        children.reserveCapacity(upper - visible.location)
        for row in visible.location..<upper {
            if let cell = view(atColumn: 0, row: row, makeIfNecessary: false) {
                children.append(cell)
            }
        }
        return children
    }
}

private final class OutlinerRowView: NSTableCellView {
    private static let textInsetHorizontal: CGFloat = 2

    private(set) var presentation: WorkRowPresentation?
    private var layoutSpec = OutlinerColumnLayout(fields: [], totalWidth: 0)
    private var tablePalette: OutlinerTablePalette?
    private var textLineHeight: CGFloat = 17
    private var metaLineHeight: CGFloat = 14
    private var maxTextCharWidth: CGFloat = 11
    private var maxMetaCharWidth: CGFloat = 9
    private var needsChildLayout = true
    private var lastLaidOutWidth: CGFloat = -1

    private let workButton = OutlinerWorkButton()
    private var stateLabels: [NSTextField] = []
    private var stateLineLimits: [Int?] = []
    private var stateIsMeta: [Bool] = []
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
        textLineHeight: CGFloat,
        metaLineHeight: CGFloat,
        maxTextCharWidth: CGFloat,
        maxMetaCharWidth: CGFloat,
        onNavigate: @escaping () -> Void,
        onToggleAttendance: (() -> Void)?,
        contextMenuProvider: (() -> NSMenu?)?
    ) {
        self.presentation = presentation
        self.layoutSpec = layout
        self.tablePalette = tablePalette
        self.textLineHeight = textLineHeight
        self.metaLineHeight = metaLineHeight
        self.maxTextCharWidth = maxTextCharWidth
        self.maxMetaCharWidth = maxMetaCharWidth

        workButton.configure(
            title: presentation.title,
            subtitle: presentation.subtitle,
            tablePalette: tablePalette,
            onPress: onNavigate,
            contextMenuProvider: contextMenuProvider
        )

        var stateEntries: [(text: String, isMeta: Bool, maxLines: Int?, tooltip: String?)] = []
        stateEntries.reserveCapacity(presentation.states.count * 2)
        for item in presentation.states {
            stateEntries.append((item.text, false, item.maxLines, item.tooltip))
            if let evidence = item.evidence {
                stateEntries.append((evidence, true, nil, nil))
            }
        }
        syncLabels(&stateLabels, count: stateEntries.count)
        stateLineLimits = stateEntries.map(\.maxLines)
        stateIsMeta = stateEntries.map(\.isMeta)
        for (index, entry) in stateEntries.enumerated() {
            let label = stateLabels[index]
            if label.stringValue != entry.text { label.stringValue = entry.text }
            let font = entry.isMeta ? tablePalette.metaFont : tablePalette.textFont
            if label.font !== font { label.font = font }
            label.textColor = tablePalette.textSecondary
            label.maximumNumberOfLines = entry.maxLines ?? 0
            label.lineBreakMode = entry.maxLines != nil ? .byTruncatingTail : .byWordWrapping
            label.cell?.truncatesLastVisibleLine = entry.maxLines != nil
            label.toolTip = entry.tooltip
            label.isHidden = false
        }

        let visibleFlows = presentation.flows.compactMap { flow -> (String, String)? in
            guard let name = flow.name else { return nil }
            return (name, flow.tooltip)
        }
        syncLabels(&flowLabels, count: visibleFlows.count)
        for (index, flow) in visibleFlows.enumerated() {
            let label = flowLabels[index]
            if label.stringValue != flow.0 { label.stringValue = flow.0 }
            if label.font !== tablePalette.textFont { label.font = tablePalette.textFont }
            label.textColor = tablePalette.textSecondary
            label.maximumNumberOfLines = 0
            label.lineBreakMode = .byWordWrapping
            label.cell?.truncatesLastVisibleLine = false
            label.toolTip = flow.1
            label.isHidden = false
        }

        syncLabels(&checkpointLabels, count: presentation.checkpoints.count)
        for (index, checkpoint) in presentation.checkpoints.enumerated() {
            let label = checkpointLabels[index]
            if label.stringValue != checkpoint.question { label.stringValue = checkpoint.question }
            if label.font !== tablePalette.textFont { label.font = tablePalette.textFont }
            label.textColor = tablePalette.textSecondary
            label.maximumNumberOfLines = 0
            label.lineBreakMode = .byWordWrapping
            label.cell?.truncatesLastVisibleLine = false
            label.toolTip = checkpoint.tooltip
            label.isHidden = false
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

        needsChildLayout = true
        layoutChildren()
    }

    func updateLayout(_ layout: OutlinerColumnLayout) {
        layoutSpec = layout
        needsChildLayout = true
        layoutChildren()
    }

    override func layout() {
        super.layout()
        if needsChildLayout || abs(bounds.width - lastLaidOutWidth) > 0.5 {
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
            let field = NSTextField(wrappingLabelWithString: "")
            field.isEditable = false
            field.isSelectable = false
            field.drawsBackground = false
            field.isBezeled = false
            field.usesSingleLineMode = false
            field.allowsDefaultTighteningForTruncation = false
            addSubview(field)
            pool.append(field)
        }
        for index in count..<pool.count {
            pool[index].isHidden = true
        }
    }

    private func layoutChildren() {
        guard let presentation, let tablePalette else { return }
        needsChildLayout = false
        lastLaidOutWidth = bounds.width

        var hasStateSlot = false
        var hasFlowSlot = false
        var hasCheckpointsSlot = false
        var hasAttendanceSlot = false

        for slot in layoutSpec.slots {
            switch slot.field {
            case .work:
                let indent = CGFloat(presentation.clampedDepth) * Spacing.sm
                let available = max(0, slot.width - indent)
                let height = workButton.layoutContent(
                    width: available,
                    textLineHeight: textLineHeight,
                    metaLineHeight: metaLineHeight,
                    maxTextCharWidth: maxTextCharWidth,
                    maxMetaCharWidth: maxMetaCharWidth
                )
                workButton.frame = NSRect(x: slot.x + indent, y: 0, width: available, height: height)
            case .state:
                hasStateSlot = true
                var y: CGFloat = 0
                let available = max(0, slot.width)
                for index in stateLineLimits.indices {
                    let label = stateLabels[index]
                    let isMeta = stateIsMeta[index]
                    let font = isMeta ? tablePalette.metaFont : tablePalette.textFont
                    let lineHeight = isMeta ? metaLineHeight : textLineHeight
                    let charWidth = isMeta ? maxMetaCharWidth : maxTextCharWidth
                    let height = Self.measureHeight(
                        label.stringValue,
                        font: font,
                        lineHeight: lineHeight,
                        maxCharWidth: charWidth,
                        width: available,
                        maxLines: stateLineLimits[index]
                    )
                    label.frame = NSRect(
                        x: slot.x - Self.textInsetHorizontal,
                        y: y,
                        width: available + Self.textInsetHorizontal * 2,
                        height: height
                    )
                    y += height + Spacing.xs
                }
            case .flow:
                hasFlowSlot = true
                var y: CGFloat = 0
                let available = max(0, slot.width)
                for label in flowLabels where !label.isHidden {
                    let height = Self.measureHeight(
                        label.stringValue,
                        font: tablePalette.textFont,
                        lineHeight: textLineHeight,
                        maxCharWidth: maxTextCharWidth,
                        width: available,
                        maxLines: nil
                    )
                    label.frame = NSRect(
                        x: slot.x - Self.textInsetHorizontal,
                        y: y,
                        width: available + Self.textInsetHorizontal * 2,
                        height: height
                    )
                    y += height + Spacing.xs
                }
            case .checkpoints:
                hasCheckpointsSlot = true
                var y: CGFloat = 0
                let available = max(0, slot.width)
                for label in checkpointLabels where !label.isHidden {
                    let height = Self.measureHeight(
                        label.stringValue,
                        font: tablePalette.textFont,
                        lineHeight: textLineHeight,
                        maxCharWidth: maxTextCharWidth,
                        width: available,
                        maxLines: nil
                    )
                    label.frame = NSRect(
                        x: slot.x - Self.textInsetHorizontal,
                        y: y,
                        width: available + Self.textInsetHorizontal * 2,
                        height: height
                    )
                    y += height + Spacing.xs
                }
            case .attendance:
                hasAttendanceSlot = true
                if !attendanceButton.isHidden {
                    attendanceButton.frame = NSRect(
                        x: slot.x,
                        y: 0,
                        width: HitTarget.minimum,
                        height: HitTarget.minimum
                    )
                }
            }
        }

        if !hasStateSlot {
            for label in stateLabels { label.isHidden = true }
        }
        if !hasFlowSlot {
            for label in flowLabels { label.isHidden = true }
        }
        if !hasCheckpointsSlot {
            for label in checkpointLabels { label.isHidden = true }
        }
        if !hasAttendanceSlot {
            attendanceButton.isHidden = true
        }
    }

    private static func measureHeight(
        _ text: String,
        font: NSFont,
        lineHeight: CGFloat,
        maxCharWidth: CGFloat,
        width: CGFloat,
        maxLines: Int?
    ) -> CGFloat {
        guard !text.isEmpty, width > 0 else { return lineHeight }
        if !text.contains("\n") && CGFloat(text.utf8.count) * maxCharWidth <= width {
            return lineHeight
        }
        let rect = (text as NSString).boundingRect(
            with: NSSize(width: width, height: .greatestFiniteMagnitude),
            options: [.usesLineFragmentOrigin, .usesFontLeading],
            attributes: [.font: font]
        )
        let natural = max(lineHeight, ceil(rect.height))
        if let maxLines {
            return min(natural, lineHeight * CGFloat(maxLines))
        }
        return natural
    }
}

private final class OutlinerWorkButton: NSControl {
    private static let textInsetHorizontal: CGFloat = 2

    private let titleLabel: NSTextField = {
        let field = NSTextField(wrappingLabelWithString: "")
        field.isEditable = false
        field.isSelectable = false
        field.drawsBackground = false
        field.isBezeled = false
        field.usesSingleLineMode = false
        field.lineBreakMode = .byWordWrapping
        return field
    }()

    private let subtitleLabel: NSTextField = {
        let field = NSTextField(wrappingLabelWithString: "")
        field.isEditable = false
        field.isSelectable = false
        field.drawsBackground = false
        field.isBezeled = false
        field.usesSingleLineMode = false
        field.lineBreakMode = .byWordWrapping
        return field
    }()

    private let focusRingLayer: CALayer = {
        let layer = CALayer()
        layer.borderWidth = 2
        layer.cornerRadius = CornerRadius.row
        layer.isHidden = true
        return layer
    }()

    private var tablePalette: OutlinerTablePalette?
    private var onPress: (() -> Void)?
    private var contextMenuProvider: (() -> NSMenu?)?

    override var isFlipped: Bool { true }
    override var acceptsFirstResponder: Bool { true }

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        wantsLayer = true
        layer?.masksToBounds = false
        focusRingType = .none
        addSubview(titleLabel)
        addSubview(subtitleLabel)
        layer?.addSublayer(focusRingLayer)
        setAccessibilityElement(true)
        setAccessibilityRole(.button)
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

    func layoutContent(
        width: CGFloat,
        textLineHeight: CGFloat,
        metaLineHeight: CGFloat,
        maxTextCharWidth: CGFloat,
        maxMetaCharWidth: CGFloat
    ) -> CGFloat {
        guard let tablePalette else { return textLineHeight }
        let safeWidth = max(0, width)
        let titleHeight = Self.measureHeight(
            titleLabel.stringValue,
            font: tablePalette.textFont,
            lineHeight: textLineHeight,
            maxCharWidth: maxTextCharWidth,
            width: safeWidth
        )
        titleLabel.frame = NSRect(
            x: -Self.textInsetHorizontal,
            y: 0,
            width: safeWidth + Self.textInsetHorizontal * 2,
            height: titleHeight
        )
        var total = titleHeight
        if !subtitleLabel.isHidden {
            let subtitleHeight = Self.measureHeight(
                subtitleLabel.stringValue,
                font: tablePalette.metaFont,
                lineHeight: metaLineHeight,
                maxCharWidth: maxMetaCharWidth,
                width: safeWidth
            )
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

    override func mouseDown(with event: NSEvent) {
        // Trigger on mouseUp inside bounds so right-click and drags stay clean.
    }

    override func mouseUp(with event: NSEvent) {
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

    private static func measureHeight(
        _ text: String,
        font: NSFont,
        lineHeight: CGFloat,
        maxCharWidth: CGFloat,
        width: CGFloat
    ) -> CGFloat {
        guard !text.isEmpty, width > 0 else { return lineHeight }
        if !text.contains("\n") && CGFloat(text.utf8.count) * maxCharWidth <= width {
            return lineHeight
        }
        let rect = (text as NSString).boundingRect(
            with: NSSize(width: width, height: .greatestFiniteMagnitude),
            options: [.usesLineFragmentOrigin, .usesFontLeading],
            attributes: [.font: font]
        )
        return max(lineHeight, ceil(rect.height))
    }
}

private final class OutlinerAttendanceButton: NSButton {
    private let focusRingLayer: CALayer = {
        let layer = CALayer()
        layer.borderWidth = 2
        layer.cornerRadius = CornerRadius.control
        layer.isHidden = true
        return layer
    }()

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
