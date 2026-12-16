import AppKit
import Loopflow
import LoopflowDesign
import SwiftUI

struct OutlinerColumnLayout {
    enum Field: String {
        case work = "Work", open = "Open", waiting = "Waiting", working = "Working", stopped = "Stopped", state = "State"

        var filter: WorkStatusFilter? {
            switch self {
            case .waiting: .waiting
            case .working: .working
            case .stopped: .stopped
            default: nil
            }
        }

        func count(_ rollup: WorkTreeProjection.Rollup) -> Int {
            switch self {
            case .open: rollup.open
            case .waiting: rollup.waiting
            case .working: rollup.working
            case .stopped: rollup.stopped
            default: 0
            }
        }
    }

    static let statuses: [Field] = [.waiting, .working, .stopped]
    let narrow: Bool
    let columns: [DataTableColumn<Field>]

    init(width: CGFloat) {
        narrow = width < 700
        let stateWidth = min(width * (narrow ? 0.4 : 0.26), 340)
        let counts: [Field] = narrow ? [.open] : [.open] + Self.statuses
        columns = [.init(.work, "Work")] + counts.map {
            .init($0, $0.rawValue, numeric: true, width: $0 == .open ? 42 : 58)
        } + [.init(.state, "State", width: stateWidth)]
    }
}

extension WorkTreeProjection.PortfolioRow {
    func state(in tree: WorkTreeProjection, narrow: Bool) -> String {
        if case .setAside(let reports) = standing {
            return reports.map { "\($0.value.sentence) · \(workEvidence($0))" }.joined(separator: " · ")
        }
        guard let rollup else {
            if let execution { return execution.value.statusWord ?? "" }
            let reports = tree.states[id] ?? []
            guard !reports.contains(where: { $0.cachedAt == nil }) else { return "" }
            return reports.map(workEvidence).joined(separator: " · ")
        }
        var parts: [String] = []
        if narrow {
            for field in OutlinerColumnLayout.statuses {
                let count = field.count(rollup)
                if count > 0 { parts.append("\(count) \(field.rawValue.lowercased())") }
            }
        }
        for (id, at) in rollup.staleMachines.sorted(by: { $0.key < $1.key }) {
            parts.append("\(tree.machines[id]?.label ?? id) · \(MachineReport.asOf(at))")
        }
        return parts.joined(separator: " · ")
    }
}

struct WorkOutlinerTable: NSViewRepresentable {
    let store: WorkStore
    let rows: [WorkTreeProjection.PortfolioRow]
    let unbound: [UnboundRow]
    let layout: OutlinerColumnLayout
    let rowHeight: CGFloat
    let palette: OutlinerTablePalette

    private var count: Int { rows.count + unbound.count }

    private func place(at index: Int) -> ViewAddress.Place {
        index < rows.count ? .work(rows[index].id) : unbound[index - rows.count].place
    }

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeNSView(context: Context) -> NSScrollView {
        context.coordinator.makeScrollView()
    }

    func updateNSView(_ scrollView: NSScrollView, context: Context) {
        context.coordinator.update(self)
    }

    static func dismantleNSView(_ scrollView: NSScrollView, coordinator: Coordinator) {
        NotificationCenter.default.removeObserver(coordinator)
    }

    @MainActor
    final class Coordinator: NSObject, NSTableViewDataSource, NSTableViewDelegate {
        private static let rowId = NSUserInterfaceItemIdentifier("PortfolioRow")
        private static let cellId = NSUserInterfaceItemIdentifier("Portfolio")
        private var content: WorkOutlinerTable
        private var store: WorkStore { content.store }
        private weak var table: OutlinerTableView?
        private var restoringOffset: Double?
        private var recycled: [OutlinerCell] = []
        private var reloading = false

        init(_ content: WorkOutlinerTable) {
            self.content = content
            let offset = content.store.restoringVisit.scrollOffsetY
            restoringOffset = offset > 0 ? offset : nil
        }

        func makeScrollView() -> NSScrollView {
            let scroll = OutlinerScrollView()
            scroll.drawsBackground = false
            scroll.hasVerticalScroller = true
            scroll.autohidesScrollers = true
            scroll.automaticallyAdjustsContentInsets = false
            scroll.contentInsets = NSEdgeInsets(top: Spacing.sm, left: 0, bottom: Spacing.md, right: 0)
            scroll.contentView.drawsBackground = false
            scroll.contentView.postsBoundsChangedNotifications = true

            let table = OutlinerTableView()
            table.style = .plain
            table.headerView = nil
            table.usesAutomaticRowHeights = false
            table.rowHeight = content.rowHeight
            table.backgroundColor = .clear
            table.intercellSpacing = .zero
            table.focusRingType = .none
            table.allowsMultipleSelection = false
            table.columnAutoresizingStyle = .uniformColumnAutoresizingStyle
            table.setAccessibilityLabel("Portfolio")
            let column = NSTableColumn(identifier: Self.cellId)
            column.minWidth = 0
            column.maxWidth = .greatestFiniteMagnitude
            column.resizingMask = .autoresizingMask
            table.addTableColumn(column)
            table.dataSource = self
            table.delegate = self
            self.table = table
            scroll.documentView = table

            table.onKey = { [weak self] in self?.handle($0) ?? false }
            table.onOpen = { [weak self] in self?.open($0) }
            table.contextMenu = { [weak self] in self?.menu(at: $0) }
            scroll.onLayout = { [weak self] in self?.restoreScroll() }
            NotificationCenter.default.addObserver(self, selector: #selector(scrolled),
                                                  name: NSView.boundsDidChangeNotification, object: scroll.contentView)
            NotificationCenter.default.addObserver(self, selector: #selector(startedScrolling),
                                                  name: NSScrollView.willStartLiveScrollNotification, object: scroll)
            return scroll
        }

        func update(_ next: WorkOutlinerTable) {
            guard let table else { return }
            let changed = content.rows.count != next.rows.count || content.unbound.count != next.unbound.count
                || !content.rows.elementsEqual(next.rows, by: { $0.id == $1.id })
                || !content.unbound.elementsEqual(next.unbound, by: { $0.place == $1.place })
            content = next
            if table.rowHeight != next.rowHeight { table.rowHeight = next.rowHeight }
            if changed || table.numberOfRows != next.count {
                reloading = true
                table.reloadData()
                reloading = false
            } else {
                // Include AppKit's prepared rows just outside the viewport.
                table.enumerateAvailableRowViews { row, index in
                    guard let cell = row.view(atColumn: 0) as? OutlinerCell else { return }
                    configure(cell, at: index)
                    (row as? OutlinerSelection)?.fill = next.palette.selectionFill
                }
            }
            if changed || table.selectedRow == -1 {
                let cursor = store.portfolioCursor
                let index = cursor.flatMap { place in (0..<next.count).first { next.place(at: $0) == place } }
                if let index { select(index, scroll: false) }
                else { table.deselectAll(nil) }
            }
            restoreScroll()
        }

        @objc private func startedScrolling() { restoringOffset = nil }

        @objc private func scrolled() {
            guard restoringOffset == nil, let scroll = table?.enclosingScrollView else { return }
            store.noteScroll(max(0, scroll.contentView.bounds.minY + scroll.contentInsets.top), on: .portfolio)
        }

        private func restoreScroll() {
            guard let offset = restoringOffset, let table, let scroll = table.enclosingScrollView,
                  scroll.contentView.bounds.height > 0,
                  table.frame.height + scroll.contentInsets.top + scroll.contentInsets.bottom
                    - scroll.contentView.bounds.height >= offset else { return }
            restoringOffset = nil
            scroll.contentView.scroll(to: CGPoint(x: 0, y: offset - scroll.contentInsets.top))
            scroll.reflectScrolledClipView(scroll.contentView)
        }

        func numberOfRows(in tableView: NSTableView) -> Int { content.count }

        func tableView(_ tableView: NSTableView, rowViewForRow row: Int) -> NSTableRowView? {
            let view = tableView.makeView(withIdentifier: Self.rowId, owner: nil) as? OutlinerSelection
                ?? OutlinerSelection()
            view.identifier = Self.rowId
            view.fill = content.palette.selectionFill
            return view
        }

        func tableView(_ tableView: NSTableView, viewFor column: NSTableColumn?, row: Int) -> NSView? {
            let cell = (tableView.makeView(withIdentifier: Self.cellId, owner: nil) as? OutlinerCell)
                ?? recycled.popLast() ?? OutlinerCell()
            cell.identifier = Self.cellId
            configure(cell, at: row)
            return cell
        }

        func tableView(_ tableView: NSTableView, didRemove rowView: NSTableRowView, forRow row: Int) {
            // reloadData bypasses AppKit's reuse queue during filter edits.
            guard reloading, recycled.count < 64, rowView.numberOfColumns > 0,
                  let cell = rowView.view(atColumn: 0) as? OutlinerCell else { return }
            cell.removeFromSuperview()
            recycled.append(cell)
        }

        private func configure(_ cell: OutlinerCell, at index: Int) {
            let row = content.rows.indices.contains(index) ? content.rows[index] : nil
            let other = row == nil ? content.unbound[index - content.rows.count] : nil
            cell.configure(row, other: other, layout: content.layout, palette: content.palette, store: store)
            cell.activate = { [weak self] filter in
                guard let self, let row else { return }
                table?.window?.makeFirstResponder(table)
                select(index)
                if let filter { store.drillDown(row.id, filter) }
                else { store.toggleBranch(row.id) }
            }
            cell.open = { [weak self] in self?.open(index) }
        }

        private func select(_ index: Int, scroll: Bool = true) {
            guard let table, (0..<content.count).contains(index) else { return }
            store.portfolioCursor = content.place(at: index)
            table.selectRowIndexes(IndexSet(integer: index), byExtendingSelection: false)
            if scroll {
                restoringOffset = nil
                table.scrollRowToVisible(index)
            }
        }

        private func open(_ index: Int) {
            guard (0..<content.count).contains(index) else { return }
            select(index, scroll: false)
            store.navigate(to: .init(place: content.place(at: index)))
        }

        private func handle(_ key: UInt16) -> Bool {
            guard let table, content.count > 0 else { return false }
            let index = max(0, table.selectedRow)
            switch key {
            case 125: select(min(content.count - 1, table.selectedRow + 1))
            case 126: select(max(0, index - 1))
            case 36, 76: open(index)
            case 123, 124:
                guard content.rows.indices.contains(index) else { return false }
                let row = content.rows[index]
                let right = key == 124
                if row.hasChildren && !row.filtered && right == row.collapsed {
                    select(index)
                    store.toggleBranch(row.id)
                } else if right {
                    if content.rows.indices.contains(index + 1), content.rows[index + 1].depth > row.depth {
                        select(index + 1)
                    }
                } else if let parent = content.rows[..<index].lastIndex(where: { $0.depth < row.depth }) {
                    select(parent)
                }
            default: return false
            }
            return true
        }

        private func menu(at index: Int) -> NSMenu? {
            guard content.rows.indices.contains(index) else { return nil }
            let id = content.rows[index].id
            let attended = store.isAttended(id)
            let menu = NSMenu()
            menu.autoenablesItems = false
            let item = menu.addItem(withTitle: attended ? "Unattend" : "Attend",
                                    action: #selector(changeAttendance(_:)), keyEquivalent: "")
            item.target = self
            item.toolTip = store.attendanceHelp(id)
            item.representedObject = (id, !attended)
            item.isEnabled = !store.triaging && store.canSetAttended(id)
            return menu
        }

        @objc private func changeAttendance(_ sender: NSMenuItem) {
            // The fleet can refresh while the menu is open. Honor the action shown.
            guard let (id, attend) = sender.representedObject as? (WorkId, Bool),
                  !store.triaging, store.canSetAttended(id) else { return }
            if attend { store.attend(id) } else { store.unattend(id) }
        }
    }
}

private final class OutlinerScrollView: NSScrollView {
    var onLayout: (() -> Void)?
    override func layout() {
        super.layout()
        onLayout?()
    }
}

private final class OutlinerSelection: NSTableRowView {
    var fill: NSColor = .clear { didSet { needsDisplay = true } }
    override func drawSelection(in dirtyRect: NSRect) {
        fill.setFill()
        bounds.fill()
    }
    override var interiorBackgroundStyle: NSView.BackgroundStyle { .normal }
}

private final class OutlinerTableView: NSTableView {
    var onKey: ((UInt16) -> Bool)?
    var onOpen: ((Int) -> Void)?
    var contextMenu: ((Int) -> NSMenu?)?

    private var focusedOnEntry = false

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if let window, !focusedOnEntry {
            focusedOnEntry = true
            window.makeFirstResponder(self)
        }
    }

    // NSTableView normally consumes the first click for selection. Send
    // disclosure and count clicks straight to their controls instead.
    override func hitTest(_ point: NSPoint) -> NSView? {
        let local = convert(point, from: superview)
        guard bounds.contains(local) else { return nil }
        let index = row(at: local)
        if index >= 0, let cell = view(atColumn: 0, row: index, makeIfNecessary: false) {
            let p = cell.convert(local, from: self)
            for case let button as NSButton in cell.subviews where !button.isHidden && button.frame.contains(p) {
                return button
            }
        }
        return self
    }

    override func validateProposedFirstResponder(_ responder: NSResponder, for event: NSEvent?) -> Bool {
        responder is NSButton || super.validateProposedFirstResponder(responder, for: event)
    }

    override func accessibilityChildren() -> [Any]? {
        let range = rows(in: visibleRect)
        guard range.length > 0 else { return [] }
        return (range.location..<NSMaxRange(range)).compactMap { view(atColumn: 0, row: $0, makeIfNecessary: false) }
    }

    override func keyDown(with event: NSEvent) {
        if event.modifierFlags.intersection([.command, .control, .option]).isEmpty,
           onKey?(event.keyCode) == true { return }
        super.keyDown(with: event)
    }

    override func mouseDown(with event: NSEvent) {
        if event.modifierFlags.contains(.control) {
            if let menu = menu(for: event) { NSMenu.popUpContextMenu(menu, with: event, for: self) }
            return
        }
        let index = row(at: convert(event.locationInWindow, from: nil))
        if index >= 0 { onOpen?(index) }
    }

    override func menu(for event: NSEvent) -> NSMenu? {
        contextMenu?(row(at: convert(event.locationInWindow, from: nil)))
    }
}

private final class OutlinerCell: NSTableCellView {
    typealias Field = OutlinerColumnLayout.Field
    private let name = OutlinerCell.label()
    private var state: NSTextField?

    private static func label() -> NSTextField {
        let label = NSTextField(labelWithString: "")
        label.lineBreakMode = .byTruncatingTail
        label.usesSingleLineMode = true
        return label
    }

    private lazy var disclosure: NSButton = {
        let button = NSButton()
        button.imagePosition = .imageOnly
        button.isBordered = false
        button.target = self
        button.action = #selector(disclose)
        button.refusesFirstResponder = true
        return button
    }()
    private lazy var bell = NSImageView()
    private var disclosable = false
    private var attended = false
    private var textHeight: CGFloat = 0
    private var metaHeight: CGFloat = 0
    private var dot: NSView?
    private var counts: [Field: NSButton] = [:]
    private var depth = 0
    private var columns: [DataTableColumn<Field>] = []
    var activate: ((WorkStatusFilter?) -> Void)?
    var open: (() -> Void)?

    override init(frame: NSRect) {
        super.init(frame: frame)
        addSubview(name)
        setAccessibilityRole(.group)
    }

    required init?(coder: NSCoder) { nil }

    func configure(_ row: WorkTreeProjection.PortfolioRow?, other: UnboundRow?, layout: OutlinerColumnLayout,
                   palette: OutlinerTablePalette, store: WorkStore) {
        depth = row?.depth ?? 0
        columns = layout.columns
        let title = row?.work.displayName ?? other?.title ?? ""
        textHeight = palette.textHeight
        metaHeight = palette.metaHeight
        if let detail = row?.disambiguator {
            let label = NSMutableAttributedString(string: title, attributes: [.font: palette.textFont, .foregroundColor: palette.text])
            label.append(NSAttributedString(string: "   \(detail)", attributes: [
                .font: palette.metaFont, .foregroundColor: palette.textSecondary
            ]))
            name.attributedStringValue = label
        } else {
            name.stringValue = title
            name.font = palette.textFont
            name.textColor = palette.text
        }
        name.toolTip = row?.work.displayHelp ?? title
        let detail = row?.state(in: store.projection, narrow: layout.narrow) ?? other?.detail ?? ""
        if detail.isEmpty {
            state?.isHidden = true
        } else {
            let label = state ?? Self.label()
            if state == nil {
                addSubview(label)
                state = label
            }
            label.isHidden = false
            label.font = palette.metaFont
            label.textColor = palette.textSecondary
            label.stringValue = detail
            label.toolTip = detail
        }
        if let row, row.hasChildren && !row.filtered {
            if !disclosable { addSubview(disclosure) }
            disclosable = true
            disclosure.image = row.collapsed ? palette.collapsed : palette.expanded
            disclosure.contentTintColor = palette.textSecondary
            disclosure.setAccessibilityLabel((row.collapsed ? "Expand " : "Collapse ") + title)
        } else if disclosable {
            disclosure.removeFromSuperview()
            disclosable = false
        }
        if let row, store.isAttended(row.id) {
            if !attended { addSubview(bell) }
            attended = true
            bell.image = palette.bell
            bell.contentTintColor = palette.textTertiary
        } else if attended {
            bell.removeFromSuperview()
            attended = false
        }
        dot?.removeFromSuperview()
        dot = nil
        if let report = row?.execution, report.value.status != .idle {
            let mark = NSHostingView(rootView: StatusDot(report.value.statusMark).environment(\.palette, palette.source))
            mark.sizingOptions = []
            mark.toolTip = "\(report.value.sentence) · \(workEvidence(report))"
            addSubview(mark)
            dot = mark
        }
        for button in counts.values { button.isHidden = true }
        if let rollup = row?.rollup {
            for column in columns where column.numeric {
                let count = column.id.count(rollup)
                if count == 0 { continue }
                let button = countButton(column.id)
                button.isHidden = false
                button.font = palette.countFont
                button.contentTintColor = palette.textSecondary
                button.title = String(count)
                let help = "\(count) \(column.title.lowercased()) in \(title)"
                button.setAccessibilityLabel(help)
                button.toolTip = help
            }
        }
        needsLayout = true
    }

    private func countButton(_ field: Field) -> NSButton {
        if let button = counts[field] { return button }
        let button = NSButton(title: "", target: self, action: #selector(drill(_:)))
        button.isBordered = false
        button.alignment = .right
        button.refusesFirstResponder = true
        addSubview(button)
        counts[field] = button
        return button
    }

    @objc private func disclose() { activate?(nil) }

    @objc private func drill(_ sender: NSButton) {
        if let filter = counts.first(where: { $0.value === sender })?.key.filter {
            activate?(filter)
        } else {
            open?()
        }
    }

    override func accessibilityPerformPress() -> Bool {
        open?()
        return true
    }

    override func layout() {
        super.layout()
        var end = bounds.width - Spacing.paneInset
        func frame(_ x: CGFloat, _ width: CGFloat) -> CGRect {
            CGRect(x: x, y: 0, width: max(0, width), height: bounds.height)
        }
        func labelFrame(_ height: CGFloat, _ x: CGFloat, _ width: CGFloat) -> CGRect {
            return CGRect(x: x - 2, y: floor((bounds.height - height) / 2), width: max(0, width + 4), height: height)
        }
        for column in columns.reversed() {
            guard let width = column.width else { continue }
            end -= width
            if column.id == .state { state?.frame = labelFrame(metaHeight, end, width) }
            else { counts[column.id]?.frame = frame(end, width) }
            end -= Spacing.md
        }
        var x = Spacing.paneInset + CGFloat(min(5, depth)) * Spacing.md
        if disclosable { disclosure.frame = frame(x, Spacing.lg) }
        x += Spacing.lg + Spacing.xs
        dot?.frame = frame(x, Spacing.sm)
        x += Spacing.sm + Spacing.xs
        if attended {
            end -= Spacing.lg
            bell.frame = frame(end, Spacing.lg)
            end -= Spacing.xs
        }
        name.frame = labelFrame(textHeight, x, end - x)
    }
}
