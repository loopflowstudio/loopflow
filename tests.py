exec(open('.lf/scratch/views.py').read().split('for p in work.glob')[0])
edit(work/'WorkWindowView.swift',('WorkKeyMonitor(window:', 'WorkKeyMonitor(workWindow:'))
edit(work/'WorkShellDock.swift',('window.store.store.', 'window.store.'))
for n in 'WorkScopeTests WorkPortfolioTests WorkOutlinerRegressionTests WorkDesktopNavigationTests WorkDesktopTerminalTests WorkDesktopTests WorkShellDockTests WorkCompanionTests WorkPaletteShellTests DesktopCheckpointSteerTests ChromaBudgetTests WindowFrameInvariantTests OffscreenSnapshotHarnessTests DesktopLatencyMeasurement DesignCatalog/DesignCatalogSnapshotTests'.split():
 p=tests/(n+'.swift')
 s=p.read_text()
 def convert(s):
  s=re.sub(r'\bWorkStore\b(?!\()', 'WorkWindow',s)
  s=re.sub(r'(let (?:store|warmStore|relaunched) = WorkStore\(.*\))',r'\1.window()',s)
  s=re.sub(r'\bstore\b','workWindow',s)
  s=notices(access(s,'workWindow'),'workWindow')
  s=s.replace('workWindow: workWindow','window: workWindow').replace('workWindow: warmStore','window: warmStore').replace('WorkKeyMonitor.Coordinator(window:', 'WorkKeyMonitor.Coordinator(workWindow:').replace('workWindow: try #require(fixture.', 'window: try #require(fixture.')
  s=s.replace('RepositoriesWindowView(window:', 'RepositoriesWindowView(store:').replace('window: workWindow, stop:', 'store: workWindow.store, notices: workWindow.notices, stop:')
  s=s.replace('deck.attachment(for: address, from: workWindow)', 'deck.attachment(for: address, from: workWindow.store)')
  s=re.sub(r'(WorkWindowView\(window: .*?), deck: (?:fixture\.)?deck\)',r'\1)',s)
  return s
 if n=='OffscreenSnapshotHarnessTests':
  i=s.index('    fileprivate func seedCheckouts')
  j=s.index('    fileprivate func seedPortfolio')
  s=convert(s[:i])+s[i:j]+convert(s[j:]).replace('.window()', '.window(deck: deck)')
 elif n=='WindowFrameInvariantTests':
  i=s.index('                let store = try #require(fixture.page)')
  s=s[:i]+convert(s[i:])
 elif n=='WorkPortfolioTests':
  i=s.index('    @Test func bellsExplain')
  s=convert(s[:i])+s[i:]
  s=s.replace('DesktopPreferencesStore.load(from: directory) ==','DesktopPreferencesStore.load(from: directory).windows.first ==').replace('load(from: directory).sidebarFilter.attendedOnly','load(from: directory).windows.first?.sidebarFilter.attendedOnly == true')
  s=s.replace('WorkId("task_old2", notices: workWindow.notices)', 'WorkId("task_old2"), notices: workWindow.notices')
  i=s.index('    @Test func legacyPreferences')
  j=s.index('\n    }',i)
  s=s[:i]+'''    @Test func expansionSeedsOnlyOnceAfterTheFirstMachineReport() throws {
        let fixture = try PortfolioFixture(attended: true)
        var state = WorkWindowState()
        state.seedExpansion(in: WorkTreeProjection(works: fixture.list.works, machines: [:]))
        #expect(state.expandedWork == nil)
        state.seedExpansion(in: fixture.tree)
        #expect(state.expandedWork?.contains(WorkId("intermediate")) == true)
        state.expandedWork = []
        let data = try JSONEncoder().encode(state)
        var restored = try JSONDecoder().decode(WorkWindowState.self, from: data)
        restored.seedExpansion(in: fixture.tree)
        #expect(restored.expandedWork == [])'''+s[j:]
 else:s=convert(s)
 if n=='WorkScopeTests':s=s.replace('decode(DesktopPreferences.self','decode(WorkWindowState.self')
 if n=='WorkDesktopNavigationTests':
  s=s.replace('relaunched.preferences','relaunched.state').replace('DesktopPreferences(selection:', 'WorkWindowState(selection:').replace('decode(DesktopPreferences.self, from: saved)','decode(WorkWindowState.self, from: saved)')
  s=s[:s.index('    @Test func olderDesktopPreferences')]+s[s.index('    @Test func readyVisit'):]
  s=s.replace('let saved = try decoder.decode(DesktopPreferences.self, from: Data(json.utf8))','let saved = try decoder.decode(DesktopPreferences.self, from: Data(json.utf8))\n        let state = try #require(saved.windows.first)\n        #expect(saved.windows.count == 1 && state.visits.current.scope == nil)').replace('saved.visits.', 'state.visits.').replace('saved.sidebar','state.sidebar')
 if n=='WorkOutlinerRegressionTests':s=s.replace('        let deck = WorkSessionDeckStore()\n','')
 if n=='DesktopLatencyMeasurement':
  s=s.replace('window: workWindow, window: window','workWindow: workWindow, window: window').replace('load(from: directory).visits.', 'load(from: directory).windows.first?.visits.')
  s=s.replace('        let deck = deck(in: directory)\n','')
  s=s.replace('.window()', '.window(deck: deck(in: directory))').replace('        let key = try #require(deck.presentation', '        let deck = workWindow.deck\n        let key = try #require(deck.presentation')
 if n=='WorkDesktopTests':
  s=s.replace('let deck = WorkSessionDeckStore(transcripts: transcripts)','let deck = workWindow.deck').replace('let deck = WorkSessionDeckStore(query: query, transcripts: transcripts)','let deck = workWindow.deck')
  s=s.replace('let transcripts = SessionTranscriptRegistry(directory: directory)','let transcripts = workWindow.deck.transcripts')
  i=s.index('            let query = RegistryQuery(serve: { read in',s.index('let transcripts = workWindow.deck.transcripts'))
  j=s.index('            let deck = workWindow.deck',i)
  query=s[i:j]
  s=s[:i]+s[j:]
  s=s.replace('let workWindow = WorkStore(transport: fixture, directory: directory).window()',query.replace('            ','    ')+'''    let deck = WorkSessionDeckStore(query: query, transcripts: SessionTranscriptRegistry(directory: directory))
    let workWindow = WorkStore(transport: fixture, directory: directory).window(deck: deck)''')
 p.write_text(s)
p=tests/'WorkStoreTests.swift'
s=p.read_text()
def separate(m):
 s=m.group()
 s=re.sub(r'store\.(sidebarEntries|navigate|selectSidebarWork|step|sidebarSelection|clearSidebarSelection|toggleBranch|canvas|preferences|notices|navigationTargets|canStep)\b',r'window.\1',s).replace('window.preferences','window.state').replace('relaunched.preferences','relaunched.window().state')
 s=s.replace('for: work)', 'for: work, notices: window.notices)') if 'setAttended' in s else s
 if 'window.' in s:s=re.sub(r'(        let store = WorkStore\(.*\))',r'\1\n        let window = store.window()',s)
 return s
s=re.sub(r'    func [^\n]+[\s\S]*?\n    }',separate,s)
s=re.sub(r'    @Test func [^\n]+[\s\S]*?\n    }',separate,s)
s=s.replace('        let window = store.window()\n        let window = store.window()', '        let window = store.window()')
p.write_text(s)
edit(tests/'WorkWindowBehaviorTests.swift',('delegate.workStore.window = window','delegate.workWindow.nsWindow = window'))
edit(tests/'DesktopAppDelegateReopenTests.swift',('try #require(fixture.page)','try #require(fixture.page).store'),('delegate.workStore.canvas','delegate.workWindow.canvas'))
edit(tests/'RepositoriesTests.swift',('        work.switcher.open','        let window = work.window()\n        window.switcher.open'),('work.switcher.', 'window.switcher.'),('in: work)','in: window)'),('        let rows = RepositoryWaiting(store:', '        let window = work.window()\n        let rows = RepositoryWaiting(store:'),('work.canvas.selection','window.canvas.selection'),('work.checkpointTarget','window.checkpointTarget'))
edit(tests/'ServerClientTests.swift',('let composer = store.composer','let window = store.window()\n        let composer = window.composer'),('composer.submit(to: store)','composer.submit(to: window)'))
p=tests/'LiveWorkTransportTests.swift'
s=p.read_text().replace('                store.reveal(work)','                let window = store.window()\n                window.reveal(work)')
s=re.sub(r'store\.(selectSidebarWork|sidebarEntries|triage|canUndoTriage|notices|undoTriage)',r'window.\1',s)
s=s.replace('for: work))','for: work, notices: NoticeCenter()))')
p.write_text(s)
