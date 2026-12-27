exec(open('.lf/scratch/split.py').read().split('p=base/')[0])
edit(work/'WorkWindow.swift', ('machineName(machine)', 'store.machineName(machine)'))
edit(work/'WorkStore.swift', ('private struct WorkMachineUnavailable:', 'struct WorkMachineUnavailable:'))
p=work/'WorkShellDock.swift'
s=p.read_text().replace('    private(set) var tabs: [String]','    private let store: WorkStore\n    var tabs: [String] { store.shellTabs[checkout] ?? [] }')
s=s.replace('init(checkout: WorkspaceAddress, saved: [String]) {','init(checkout: WorkspaceAddress, store: WorkStore) {\n        self.store = store\n        let saved = store.shellTabs[checkout] ?? []').replace('        tabs = saved.isEmpty ? [first] : saved','        if saved.isEmpty { store.shellTabs[checkout] = [first] }')
s=s.replace('            tabs[index] = id\n            viewers[ended] = nil','            store.shellTabs[checkout]?[index] = id\n            removeViewer(ended)').replace('            tabs.append(id)','            store.shellTabs[checkout, default: []].append(id)').replace('        window.store.shellTabs[checkout] = tabs\n','')
s=s.replace('func close(_ id: String, in window: WorkWindow)', 'func close(_ id: String)').replace('try await window.store.transport.closeShell','try await store.transport.closeShell')
i=s.index('        tabs.removeAll')
j=s.index('        guard selected == id',i)
s=s[:i]+'''        store.shellTabs[checkout]?.removeAll { $0 == id }
        if tabs.isEmpty { store.shellTabs[checkout] = nil }
        removeViewer(id)
    }

    private func removeViewer(_ id: String) {
        for window in store.openWindows {
            guard let dock = window.shellDock, dock.checkout == checkout else { continue }
            dock.viewers[id] = nil
            if dock.selected == id, let next = tabs.first {
                dock.mount(next)
            } else if tabs.isEmpty {
                if window.visitFocus == .shell { window.noteFocus(dock.previousFocus, on: window.canvas) }
                window.shellDock = nil
            }
        }
    }
}

'''+s[s.index('extension WorkWindow {',j):]
s=s.replace('saved: store.shellTabs[checkout] ?? []','store: store').replace('        store.shellTabs[checkout] = dock.tabs\n','').replace('dock.close(id, in: window)','dock.close(id)')
p.write_text(s)
p=tests/'WorkShellDockTests.swift'
s=p.read_text()
i=s.index('            let saved = try JSONDecoder')
j=s.index('            #expect(restored.tabs',i)
s=s[:i]+'''            await workWindow.store.flushPreferences()
            let relaunched = WorkStore(transport: transport, directory: fixture.directory)
            let restored = WorkShellDockStore(checkout: checkout, store: relaunched)
'''+s[j:]
s=re.sub(r'dock.close\((\w+), in: workWindow\)', r'dock.close(\1)',s)
s=s.replace('    @Test func toggleReveals','''    @Test func twoWindowsShareShellsAndKeepIndependentViewers() async throws {
        try await WorkWindowSnapshotFixture.use { fixture in
            let first = try #require(fixture.page)
            let second = first.store.window(for: WorkWindowID())
            second.navigate(to: .init(place: first.canvas))
            first.toggleShell()
            second.toggleShell()
            let a = try #require(first.shellDock)
            let b = try #require(second.shellDock)
            let shared = a.selected
            #expect(b.selected == shared && b.viewers[shared]?.create == false)
            a.add(in: first)
            b.add(in: second)
            #expect(a.tabs == [shared, a.selected, b.selected])
            #expect(b.tabs == a.tabs && !b.mountedTabs.contains(a.selected))
            await a.close(b.selected)
            #expect(b.selected == shared && a.tabs.count == 2)
            #expect(a.selected != b.selected)
        }
    }

    @Test func toggleReveals''')
p.write_text(s)
edit(tests/'OffscreenSnapshotHarnessTests.swift',('    fileprivate let directory = FileManager.default.temporaryDirectory','    let directory = FileManager.default.temporaryDirectory'))
