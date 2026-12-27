from pathlib import Path
import re
base=Path('swift/LoopflowMac')
work=base/'Work'
tests=base.parent/'LoopflowTests'
def edit(p, *subs):
 s=p.read_text()
 for a,b in subs: s=s.replace(a,b)
 p.write_text(s)
p=base/'LoopflowState.swift'
(base/'LaunchArguments.swift').write_text('import Foundation\n\nenum LaunchArguments'+p.read_text().split('enum LaunchArguments')[1])
p.unlink()
(tests/'LoopflowStateTests.swift').unlink()
p=work/'DesktopPreferencesStore.swift'
s=p.read_text()
s=s.replace('struct DesktopPreferences: Codable, Equatable {','''struct WorkWindowID: Codable, Hashable {
    let rawValue: UUID

    init() { rawValue = UUID() }
}

struct WorkWindowState: Codable, Equatable {
    let id: WorkWindowID''').replace('    var shellTabs: [WorkspaceAddress: [String]] = [:]\n','').replace('    private var legacyCollapsed: Set<WorkId> = []\n','')
s=s.replace('expandedWork = expanded.subtracting(legacyCollapsed)\n        legacyCollapsed = []','expandedWork = expanded').replace('init(selection: ViewAddress.Place? = nil) {','init(id: WorkWindowID = WorkWindowID(), selection: ViewAddress.Place? = nil) {\n        self.id = id')
s=s[:s.index('        let legacy')] + '''        id = try fields.decodeIfPresent(WorkWindowID.self, forKey: .id) ?? WorkWindowID()
        visits = try fields.decode(WorkVisitLog.self, forKey: .visits)
''' +s[s.index('        primarySplitRatio ='):]
tabs=next(line for line in s.splitlines(True) if 'shellTabs = try' in line)
s=s.replace(tabs,'')
s=s[:s.index('        if expandedWork == nil')] + '''    }

    private enum CodingKeys: String, CodingKey {
        case id, sidebarFilter, expandedWork, visits, sidebarCollapsed, primarySplitRatio, shellHeightRatio, zoomed
        case portfolioRecords = "portfolioScope"
    }
}

struct DesktopPreferences: Codable, Equatable {
    var windows: [WorkWindowState] = []
    var shellTabs: [WorkspaceAddress: [String]] = [:]

    init() {}

    init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        // The previous file stored one window alongside the shared shell tabs.
        windows = try fields.decodeIfPresent([WorkWindowState].self, forKey: .windows)
            ?? [WorkWindowState(from: decoder)]
''' +tabs+'''    }
}

''' +s[s.index('actor DesktopPreferencesStore'):]
p.write_text(s)
p=work/'WorkStore.swift'
lines=p.read_text().splitlines(True)
def L(a,b):return ''.join(lines[a-1:b])
s=L(1,18)+L(20,20)+L(22,30)+L(32,32)+L(35,36)+L(45,45)+L(51,81)+'''
    private struct WindowReference {
        weak var window: WorkWindow?
    }

    private var windows: [WindowReference] = []
    var openWindows: [WorkWindow] { windows.compactMap(\\.window) }

    func window(for id: WorkWindowID? = nil, deck: @autoclosure () -> WorkSessionDeckStore = WorkSessionDeckStore()) -> WorkWindow {
        let id = id ?? preferences.windows.first?.id ?? WorkWindowID()
        if let existing = openWindows.first(where: { $0.state.id == id }) { return existing }
        var state = preferences.windows.first { $0.id == id } ?? WorkWindowState(id: id)
        state.seedExpansion(in: projection)
        let window = WorkWindow(store: self, state: state, deck: deck())
        windows.removeAll { $0.window == nil }
        windows.append(WindowReference(window: window))
        if !preferences.windows.contains(where: { $0.id == id }) { preferences.windows.append(state) }
        else { save(state) }
        return window
    }

    func save(_ state: WorkWindowState) {
        guard let index = preferences.windows.firstIndex(where: { $0.id == state.id }),
              preferences.windows[index] != state else { return }
        preferences.windows[index] = state
    }

    var shellTabs: [WorkspaceAddress: [String]] {
        get { preferences.shellTabs }
        set { preferences.shellTabs = newValue }
    }

    let imageDirectory: URL
''' + L(85,117).replace('    var preferences:', '    private var preferences:')+'''        preferences = DesktopPreferencesStore.load(from: directory)
''' +L(124,131)+L(133,160)+L(231,248).replace('private func','func')+L(309,312).replace('private func','func').replace('detail: String)', 'detail: String, notices: NoticeCenter)')+L(339,346)+'''    func checkpointTarget(for work: WorkId) -> WaitingStop? {
''' +L(443,471)+L(518,569)+L(624,756)+L(765,776)+L(790,952)+'''        for window in openWindows {
            if window.state.expandedWork == nil { window.state.seedExpansion(in: next) }
            if let id = next.workID(for: window.canvas), previous.work(id) == nil { window.reveal(id) }
        }
'''+L(955,983)+L(988,990)
s=s.replace('the Work window and repository windows','all windows').replace('self.preferences.sidebarFilter.run == .done','self.openWindows.contains { $0.state.sidebarFilter.run == .done }').replace('window?.isKeyWindow == true {\n                canvas.selection','let key = openWindows.first(where: { $0.nsWindow?.isKeyWindow == true }) {\n                key.canvas.selection')
s=s.replace('at stop: WaitingStop) async','at stop: WaitingStop, notices: NoticeCenter) async').replace('readCheckpoint(_ reply: CheckpointReply)','readCheckpoint(_ reply: CheckpointReply, notices: NoticeCenter)').replace('sendHeldAnswer(notices: notices, reply:', 'sendHeldAnswer(reply:').replace('for id: WorkId, failureAction:', 'for id: WorkId, notices: NoticeCenter, failureAction:').replace('detail: error.localizedDescription)','detail: error.localizedDescription, notices: notices)')
p.write_text(s)
w=L(1,6)+'''@MainActor @Observable
final class WorkWindow {
    let store: WorkStore
    let deck: WorkSessionDeckStore
    @ObservationIgnored weak var nsWindow: NSWindow?
    var state: WorkWindowState {
        didSet { if state != oldValue { store.save(state) } }
    }
''' +L(31,31)+L(33,34)+L(37,44)+L(46,51)+L(82,84)+'''
    init(store: WorkStore, state: WorkWindowState, deck: WorkSessionDeckStore) {
        self.store = store
        self.state = state
        self.deck = deck
''' +L(120,123).replace('savedPreferences','state')+'''    }

'''+L(161,230)+L(249,308)+L(313,338)+L(347,442)+'''        return store.checkpointTarget(for: work)
    }

'''+L(472,517)+L(570,623)+L(757,764)+L(777,789)+'''}

'''+L(984,987)+L(993,995)
w=w.replace('preferences.', 'state.').replace('for: id, failureAction:', 'for: id, notices: notices, failureAction:').replace('[transport, logger]', '[transport = store.transport]').replace('logger.error','Logger(subsystem: "studio.loopflow", category: "work").error')
w=re.sub(r'(?<![.\w])(attendedWork|machines|projection|isAttended|canSetAttended|setAttended|canApply|currentRun|reportTriageFailure|resolveLink|localMachineId|fileAddress|imageDirectory|canBind|canOperateWorkspace|workspaceDestinations|transport)(?!\w)',r'store.\1',w)
w=w.replace('store.transport = store.transport','transport = store.transport').replace('store.transport.stageSessionDraft','transport.stageSessionDraft').replace('draftText(store.imageDirectory:', 'draftText(imageDirectory:').replace('store.reportTriageFailure','store.reportTriageFailure')
w=re.sub(r'(store.reportTriageFailure.*)\)',r'\1, notices: notices)',w)
(work/'WorkWindow.swift').write_text(w.replace('\n\n}\n','\n}\n'))
p=base.parent/'Loopflow/Services/CheckpointReply.swift'
edit(p, ('    private var stillWaiting', '    private var heldNotices: NoticeCenter?\n    private var stillWaiting'), ('if state == .ready { state = .held(value) }','if state == .ready {\n                heldNotices = notices\n                state = .held(value)\n            }'),('requestID = nil\n','requestID = nil\n        heldNotices = nil\n'), ('if case .held = state { state = .ready }','if case .held = state { invalidate() }'),('sendHeldAnswer(notices: NoticeCenter, reply: Submit)', 'sendHeldAnswer(reply: Submit)'),('guard case .held(let value) = state else { return }','guard case .held(let value) = state, let notices = heldNotices else { return }\n        heldNotices = nil'))
edit(tests/'ChatCheckpointTests.swift',('sendHeldAnswer(notices: notices, reply:', 'sendHeldAnswer(reply:'))
edit(work/'WorkTreeProjection.swift',('            let inBranch = inBranch || filter?.focusBranch == id','            if let portfolio, portfolio.filter != .done, work.ended != nil { return }\n            let inBranch = inBranch || filter?.focusBranch == id'))
