exec(open('.lf/scratch/split.py').read().split('p=base/')[0])
shared='transport machines projection localMachineId workListError fleetError observationGeneration publishedWorkTree openRepositoriesWindow retryFleet observe detail proof checkpointReply answerCheckpoint readCheckpoint resolveLink activeCheckout fileAddress isAttended attendanceHelp attendedWork canSetAttended setAttended runReading readRun canBind canOperateWorkspace workspaceDestinations isLive machineName machineFreshness canSteer previewSteer sendSteer observeSteer retractSteer observeSession attachment openViewer checkoutLabel routingSource flushPreferences shellTabs'.split()
def access(s,name='window'):
 s=s.replace(name+'.preferences.shellTabs',name+'.shellTabs').replace(name+'.preferences',name+'.state').replace(name+'.window', name+'.nsWindow')
 return re.sub(r'(\b'+name+r'\.)('+'|'.join(shared)+r')\b',r'\1store.\2',s)
def notices(s,name='window'):
 return re.sub(r'('+name+r'\.store\.(?:setAttended|answerCheckpoint|readCheckpoint)\([^\n]*?)(\)(?=\?| |$|\)))',r'\1, notices: '+name+r'.notices\2',s,flags=re.M)
def replace(s,name='window'):
 s=re.sub(r'\bstore\b',name,s.replace('WorkStore','WorkWindow').replace('workStore','workWindow'))
 s=notices(access(s,name),name)
 return s.replace('$0.preferences','$0.state').replace('$0.projection.waiting','$0.store.projection.waiting').replace('WorkCheckpointDock(window: window,','WorkCheckpointDock(store: window.store, notices: window.notices,')
for p in work.glob('*.swift'):
 s=p.read_text()
 if 'WorkStore' not in s or p.stem in ['WorkStore','WorkWindow','WorkCompanionStore']:continue
 if p.stem=='WorkCheckpointDock':
  a,b=s.split('struct EmptyWorkSession')
  a=a.replace('let store: WorkStore','let store: WorkStore\n    let notices: NoticeCenter').replace('WorkCheckpointCard(store: store,','WorkCheckpointCard(store: store, notices: notices,').replace(', at: stop)',', at: stop, notices: notices)').replace('readCheckpoint(reply)','readCheckpoint(reply, notices: notices)')
  s=a+'struct EmptyWorkSession'+replace(b)
 elif p.stem=='WorkWindowView':
  a,b=s.split('/// Read full steps')
  b,c=b.split('private struct WorkVisitScroll')
  s=replace(a).replace('let deck: WorkSessionDeckStore','private var deck: WorkSessionDeckStore { window.deck }')+'/// Read full steps'+b+'private struct WorkVisitScroll'+replace(c)
 elif p.stem=='WorkSessionDeckView':
  i=s.index('    let store: WorkStore')
  s=s[:i]+replace(s[i:]).replace('from: window)', 'from: window.store)').replace('let checkout = activeCheckout','let checkout = store.activeCheckout')
 elif p.stem=='WorkActions':
  s=replace(s,'workWindow').replace('workWindow?.window = window','workWindow?.nsWindow = window')
 elif p.stem=='WorkRoutingMatrixView':
  a,b=s.split('private extension WorkStore')
  s=replace(a)+'private extension WorkStore'+b
 elif p.stem=='WorkPalette':
  a,b=s.split('    let store: WorkStore')
  s=replace(a,'workWindow')+replace('    let store: WorkStore'+b)
 elif p.stem=='WorkShellDock':
  s=replace(s).replace('preferences.zoomed','state.zoomed').replace('preferences.shellTabs','store.shellTabs').replace('projection.checkouts','store.projection.checkouts')
 else:s=replace(s)
 p.write_text(s)
p=base/'LoopflowApp.swift'
edit(p,('let workDeck = WorkSessionDeckStore()', 'lazy var workWindow = workStore.window()'),('workDeck.surfaces','workWindow.deck.surfaces'),('WorkWindowView(store: delegate.workStore, deck: delegate.workDeck)','WorkWindowView(window: delegate.workWindow)'),('workStore.window,','workWindow.nsWindow,'),('let workStore = delegate.workStore','let workWindow = delegate.workWindow'),('workStore.navigate','workWindow.navigate'),('workStore.navigationGeneration','workWindow.navigationGeneration'),('workStore.notices','workWindow.notices'),('perform(delegate.workStore)','perform(delegate.workWindow)'))
for p in (base/'Repositories').glob('*.swift'):
 s=p.read_text().replace('work.notices','store.notices').replace('WorkCheckpointDock(store: work,','WorkCheckpointDock(store: work, notices: store.notices,')
 if p.stem=='RepositoriesStore':s=s.replace('let work: WorkStore','let work: WorkStore\n    let notices = NoticeCenter()').replace('store.notices.post','notices.post')
 s=re.sub('work\\.(navigate|openWaiting|focusCheckpoint|showAllRecords)\\(',r'work.window().\1(',s)
 p.write_text(s)
