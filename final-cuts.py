from pathlib import Path
mac=Path('swift/LoopflowMac/Work')
tests=Path('swift/LoopflowTests')
def cut(a,b,t):
    global s
    start=s.index(a)
    s=s[:start]+t+s[s.index(b,start):]
p=tests/'WorkOutlinerRegressionTests.swift'
s=p.read_text().replace('contains("Working child")','contains("Stream build logs")').replace('hasPrefix("Checkout at /tmp/")','hasPrefix("Checkout missing at /tmp/1.")')
p.write_text(s)
p=tests/'DesktopLatencyMeasurement.swift'
s=p.read_text().replace('''        for work in [trial.work, trial.checkpointWork] {
            store.reveal(work)
        }''','''        let attendance = store.attendedWork
        store.reveal(trial.work)
        store.reveal(trial.checkpointWork)''').replace('''        for work in [trial.work, trial.checkpointWork] {
            let write = try #require(store.unattend(work))
            try #require(await write.value)
        }''','''        try #require(store.attendedWork == attendance)''')
p.write_text(s)
p=Path('scripts/benchmarks/desktop_latency.py')
s=p.read_text().replace('All Work to Work Page', 'Portfolio to Work Page').replace('Work Page to All Work','Work Page to Portfolio').replace('Attend via store.attend, check navigation','Attend in place via store.attend').replace('Unattend via ⌘W, check navigation','Unattend in place via ⌘W')
p.write_text(s)
p=Path('scripts/benchmarks/desktop-performance/README.md')
s=p.read_text().replace('The sidebar test switches between two attended Works with six local PTYs\nstreaming in a second window.', 'The sidebar test switches between two Work items without changing attendance\nwhile six local PTYs stream in a second window.').replace('| All Work Outliner scroll','| Portfolio scroll')
p.write_text(s)
p=mac.parent/'Design/NativeTextPalette.swift'
s=p.read_text().replace('struct OutlinerTablePalette: Equatable {\n    private let definition: PaletteDefinition','struct OutlinerTablePalette {').replace('last.definition == palette.definition','last.source.definition == palette.definition').replace('        definition = palette.definition\n','')
cut('\n    static func == (lhs: Self', '}\n\nextension NSTextView', '')
p.write_text(s)
p=Path('swift/LoopflowDesign/Data/TreeRow.swift')
s=p.read_text().replace('    let subtitle: String?\n','').replace('subtitle: String? = nil, ', '').replace('        self.subtitle = subtitle\n','')
cut('                    VStack(alignment:', '                .frame(minHeight:', '''                    Text(verbatim: title)
                        .font(Typography.text)
                        .foregroundStyle(expanded != nil && !selected ? palette.textSecondary : palette.text)
                        .lineLimit(1)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    facts
                }
''')
p.write_text(s)
p=mac/'WorkStore.swift'
s=p.read_text().replace('''    var portfolioSearch = ""
    var portfolioFilter = WorkStatusFilter.all''','''    var portfolioSearch = "" { didSet { portfolioFocus = nil } }
    var portfolioFilter = WorkStatusFilter.all { didSet { portfolioFocus = nil } }''')
s=s.replace('''        portfolioFocus = branch
        portfolioFilter = status
        portfolioSearch = ""''','''        portfolioSearch = ""
        portfolioFilter = status
        portfolioFocus = branch''')
s=s.replace('    func toggleBranch(_ id: WorkId) {','''    func moveHorizontally(in rows: [WorkTreeProjection.PortfolioRow], from index: Int, right: Bool) -> Int? {
        let row = rows[index]
        if row.expanded == !right {
            toggleBranch(row.id)
            return index
        }
        if right {
            let next = index + 1
            return rows.indices.contains(next) && rows[next].depth > row.depth ? next : nil
        }
        return rows[..<index].lastIndex { $0.depth < row.depth }
    }

    func toggleBranch(_ id: WorkId) {''')
p.write_text(s)
p=mac/'WorkSidebarView.swift'
s=p.read_text().replace('                        store.portfolioFocus = nil\n','')
cut('        case .leftArrow:', '        case .return,', '''        case .leftArrow, .rightArrow:
            if let next = store.moveHorizontally(in: entries, from: index, right: press.key == .rightArrow) {
                cursor = ids[next]
            }
''')
p.write_text(s)
p=mac/'WorkOutlinerTable.swift'
s=p.read_text()
cut('                let row = content.rows[index]\n                let right', '            default: return false', '''                if let next = store.moveHorizontally(in: content.rows, from: index, right: key == 124) {
                    select(next)
                }
''')
s=s.replace('''            let row = content.rows.indices.contains(index) ? content.rows[index] : nil
            let other = row == nil ? content.unbound[index - content.rows.count] : nil
            cell.configure(row, other: other, layout: content.layout, palette: content.palette, store: store)
            cell.activate = { [weak self] filter in
                guard let self, let row else { return }''','''            cell.open = { [weak self] in self?.open(index) }
            guard content.rows.indices.contains(index) else {
                let row = content.unbound[index - content.rows.count]
                cell.configure(title: row.title, detail: row.detail, layout: content.layout, palette: content.palette)
                cell.activate = nil
                return
            }
            let row = content.rows[index]
            cell.configure(title: row.work.displayName, detail: row.state(in: store.projection, narrow: content.layout.narrow),
                           layout: content.layout, palette: content.palette, row: row, attended: store.isAttended(row.id))
            cell.activate = { [weak self, id = row.id] filter in
                guard let self else { return }''')
s=s.replace('''                if let filter { store.drillDown(row.id, filter) }
                else { store.toggleBranch(row.id) }
            }
            cell.open = { [weak self] in self?.open(index) }''','''                if let filter { store.drillDown(id, filter) }
                else { store.toggleBranch(id) }
            }''')
s=s.replace('''    func configure(_ row: WorkTreeProjection.PortfolioRow?, other: UnboundRow?, layout: OutlinerColumnLayout,
                   palette: OutlinerTablePalette, store: WorkStore) {''','''    func configure(title: String, detail: String, layout: OutlinerColumnLayout, palette: OutlinerTablePalette,
                   row: WorkTreeProjection.PortfolioRow? = nil, attended: Bool = false) {''')
s=s.replace('        let title = row?.work.displayName ?? other?.title ?? ""\n','').replace('        let detail = row?.state(in: store.projection, narrow: layout.narrow) ?? other?.detail ?? ""\n','')
s=s.replace('        if let row, store.isAttended(row.id) {\n            if !attended { addSubview(bell) }\n            attended = true','        if attended {\n            if !self.attended { addSubview(bell) }').replace('        } else if attended {\n            bell.removeFromSuperview()\n            attended = false\n        }','        } else if self.attended {\n            bell.removeFromSuperview()\n        }\n        self.attended = attended')
p.write_text(s)
p=mac/'WorkOutlinerView.swift'
s=p.read_text()
cut('        let filter = Binding(', '        return HStack(spacing:', '''        @Bindable var store = store
''')
s=s.replace('filter.wrappedValue','store.portfolioFilter').replace('selection: filter)', 'selection: $store.portfolioFilter)').replace('text: search, leadingIcon:', 'text: $store.portfolioSearch, leadingIcon:')
p.write_text(s)
