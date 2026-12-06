import Foundation
import Loopflow
import Observation
import OSLog

enum AtlasCanvas: Equatable {
    case allWork, ready, page(AtlasSelection)
}

@MainActor @Observable
final class AtlasStore {
    private let transport: any AtlasTransport
    private let cache: AtlasSnapshotCache
    private let preferencesStore: DesktopPreferencesStore
    private let logger = Logger(subsystem: "studio.loopflow", category: "atlas")

    private var workList: WorkList?
    private(set) var machines: [String: MachineRef] = [:]
    private(set) var machineStates: [String: Remote<MachineState>] = [:]
    private(set) var readyLists: [String: Remote<ReadyList>] = [:]
    private(set) var projection: AtlasTreeProjection
    private(set) var workListError: String?
    private(set) var discoveryError: String?
    private(set) var canvas: AtlasCanvas
    var preferences: DesktopPreferences {
        didSet {
            guard preferences != oldValue else { return }
            do { try preferencesStore.save(preferences) }
            catch { logger.error("Could not save Atlas preferences: \(error.localizedDescription)") }
        }
    }

    init(transport: any AtlasTransport, directory: URL = WorkCache.homeDirectory) {
        self.transport = transport
        cache = AtlasSnapshotCache(directory: directory)
        preferencesStore = DesktopPreferencesStore(directory: directory)
        let savedPreferences = preferencesStore.load()
        preferences = savedPreferences
        canvas = savedPreferences.selection.map(AtlasCanvas.page) ?? .allWork

        let snapshot = cache.load()
        let states = (snapshot?.machines ?? [:]).compactMapValues { entry in
            entry.state.map { Remote.cached(at: $0.observedAt, value: $0) }
        }
        let ready = (snapshot?.machines ?? [:]).compactMapValues { entry in
            entry.ready.map { Remote.cached(at: $0.observedAt, value: $0) }
        }
        let refs = (snapshot?.machines ?? [:]).compactMapValues(\.machine)
        workList = snapshot?.work
        machines = refs
        machineStates = states
        readyLists = ready
        projection = AtlasTreeProjection(works: snapshot?.work?.works ?? [], machines: refs, states: states, ready: ready)
    }

    /// The view owns this task. Cache publication has already happened in init.
    func observe() async {
        await withTaskGroup(of: Void.self) { group in
            group.addTask { await self.refreshWorkList() }
            group.addTask { await self.observeMachines() }
            await group.waitForAll()
        }
    }

    func detail(for work: WorkId) async throws -> WorkDetail {
        try await transport.workDetail(work)
    }

    func routing(for work: WorkId) async throws -> [ConfigExplain] {
        try await transport.routing(for: work)
    }

    func usage(for work: WorkId) async throws -> UsageReport? {
        try await transport.usage(for: work)
    }

    func setAgent(_ agent: String?, for key: String, in work: WorkId) async throws -> ConfigExplain {
        try await transport.setAgent(agent, for: key, in: work)
    }

    func show(_ canvas: AtlasCanvas) {
        self.canvas = canvas
        if case .page(let selection) = canvas { preferences.selection = selection }
    }

    func open(_ id: WorkId) {
        preferences.openWork.insert(id)
        show(.page(.work(id)))
    }

    func close(_ id: WorkId) {
        let parent = projection.openAncestor(of: id, in: preferences.openWork)
        preferences.openWork.remove(id)
        guard canvas == .page(.work(id)) else { return }
        if let parent { show(.page(.work(parent.id))) }
        else {
            preferences.selection = nil
            show(.allWork)
        }
    }

    var readyCount: Int {
        projection.readyCount(open: preferences.openWork)
    }

    func run(_ id: RunId, on machine: String) async throws -> Run {
        try await transport.run(id, on: machine)
    }

    func canBind(_ selection: AtlasSelection) -> Bool {
        switch selection {
        case .work: return false
        case .session(let machine, _):
            return projection.session(selection) != nil && isLive(machine)
        case .workspace(let machine, _):
            guard let workspace = projection.workspace(selection) else { return false }
            return workspace.value.workId == nil && isLive(machine)
        }
    }

    func bind(_ selection: AtlasSelection, to work: WorkId) async throws {
        guard canBind(selection), projection.work(work) != nil else {
            throw AtlasBindingUnavailable()
        }
        switch selection {
        case .work: throw AtlasBindingUnavailable()
        case .session(let machine, let id):
            _ = try await transport.bindSession(id, on: machine, to: work)
        case .workspace(let machine, let id):
            _ = try await transport.bindWorkspace(id, on: machine, to: work)
        }
        if canvas == .page(selection) { show(.page(.work(work))) }
    }

    func canOperateWorkspace(_ selection: AtlasSelection) -> Bool {
        guard case .workspace(let machine, _) = selection,
              let report = projection.workspace(selection) else { return false }
        return isLive(machine) && report.value.endedAt == nil
    }

    func workspaceDestinations(from selection: AtlasSelection) -> [String] {
        guard case .workspace(let source, _) = selection else { return [] }
        return machines.keys.filter { $0 != source && isLive($0) }.sorted { (machineName($0), $0) < (machineName($1), $1) }
    }

    func perform(_ action: AtlasWorkspaceAction, on selection: AtlasSelection) async throws -> Workspace {
        guard case .workspace(let source, let id) = selection,
              canOperateWorkspace(selection) else { throw AtlasWorkspaceUnavailable() }
        if case .move(let destination) = action {
            guard workspaceDestinations(from: selection).contains(destination) else { throw AtlasMachineUnavailable() }
        }
        let workspace = try await transport.perform(action, workspace: id, on: source)
        if case .move(let destination) = action, canvas == .page(selection) {
            show(.page(.workspace(machineId: destination, id: workspace.id)))
        }
        return workspace
    }

    func isLive(_ id: String) -> Bool {
        if case .live = machineStates[id] { return true }
        return false
    }

    func reply(_ request: CheckpointReplyRequest, on machine: String) async throws -> CheckpointReplyResult {
        guard isLive(machine) else { throw AtlasMachineUnavailable() }
        // Send the exact previewed generation, even if another answer is
        // already visible. The holder decides the CAS and names the winner.
        return try await transport.reply(request, on: machine)
    }

    func machineName(_ id: String) -> String {
        machines[id].map(atlasMachineName) ?? id
    }

    func machineFreshness(_ id: String) -> String {
        atlasFreshness(machineStates[id])
    }

    func canSteer(_ target: SteerTarget, on machine: String?) -> Bool {
        switch target {
        case .work(let work): return !projection.steerReach(for: work).sessions.isEmpty
        case .session(let id):
            guard let machine else { return false }
            return projection.hasLiveSession(.init(machine: machine, id: id))
        }
    }

    func sendSteer(_ body: String, to target: SteerTarget, on machine: String?) async throws -> Steer {
        guard canSteer(target, on: machine) else { throw AtlasMachineUnavailable() }
        return try await transport.sendSteer(body, to: target)
    }

    func observeSteer(_ id: String) async -> AsyncStream<Steer> {
        await transport.observeSteer(id)
    }

    func retractSteer(_ id: String) async throws -> Steer {
        try await transport.retractSteer(id)
    }

    func observeSession(_ address: AtlasTreeProjection.SessionAddress) async -> AsyncThrowingStream<Session, any Error> {
        await transport.observeSession(address.id, on: address.machine)
    }

    func attachment(for address: AtlasTreeProjection.SessionAddress) async throws -> AtlasTerminalAttachment? {
        guard projection.hasLiveSession(address) else { throw AtlasMachineUnavailable() }
        return try await transport.attachment(for: address.id, on: address.machine)
    }

    func openViewer(_ viewer: AtlasTerminalViewer, for address: AtlasTreeProjection.SessionAddress) async throws {
        guard projection.hasLiveSession(address) else { throw AtlasMachineUnavailable() }
        try await transport.openViewer(viewer, argv: ["lf", "session", "attach", address.id], on: address.machine)
    }

    private func refreshWorkList() async {
        do {
            let list = try await transport.workList()
            try Task.checkCancellation()
            workList = list
            workListError = nil
            rebuildProjection()
            await persist { try await self.cache.saveWork(list) }
        } catch {
            guard !Task.isCancelled else { return }
            workListError = error.localizedDescription
        }
    }

    private func observeMachines() async {
        do {
            let inventory = try await transport.machines()
            try Task.checkCancellation()
            for machine in inventory {
                if let id = machine.id { machines[id] = machine }
            }
            discoveryError = nil
        } catch {
            guard !Task.isCancelled else { return }
            discoveryError = error.localizedDescription
        }
        rebuildProjection()

        // Previously seen Machines are still worth probing when discovery is
        // incomplete. A failed probe can then identify what is unreachable.
        await withTaskGroup(of: Void.self) { group in
            for (id, machine) in machines {
                group.addTask { await self.observeMachine(id, machine: machine) }
            }
            await group.waitForAll()
        }
    }

    private func observeMachine(_ id: String, machine: MachineRef) async {
        let feed = await transport.observeMachine(id)
        var reason = "Machine feed closed."
        do {
            for try await update in feed {
                try Task.checkCancellation()
                switch update {
                case .state(let state):
                    guard state != machineStates[id] else { continue }
                    machineStates[id] = state
                    rebuildProjection()
                    if case .live(let value) = state {
                        await persist { try await self.cache.saveState(value, machine: id) }
                    }
                case .ready(let ready):
                    guard ready != readyLists[id] else { continue }
                    readyLists[id] = ready
                    rebuildProjection()
                    if case .live(let value) = ready {
                        await persist { try await self.cache.saveReady(value, machine: id) }
                    }
                }
            }
        } catch {
            reason = error.localizedDescription
        }

        let cancelled = Task.isCancelled
        func closed<Value>(_ reading: Remote<Value>?, observedAt: (Value) -> Int64) -> Remote<Value>? {
            let lastSeenAt: Int64?
            switch reading {
            case .live(let value):
                let at = observedAt(value)
                if cancelled { return .cached(at: at, value: value) }
                lastSeenAt = at
            case .cached(let at, _):
                lastSeenAt = at
            case .unreachable:
                return reading
            case nil:
                lastSeenAt = nil
            }
            if cancelled { return reading }
            return .unreachable(machine: machine, lastSeenAt: lastSeenAt, reason: reason)
        }
        machineStates[id] = closed(machineStates[id], observedAt: \.observedAt)
        readyLists[id] = closed(readyLists[id], observedAt: \.observedAt)
        rebuildProjection()
    }

    private func rebuildProjection() {
        projection = AtlasTreeProjection(works: workList?.works ?? [], machines: machines,
                                         states: machineStates, ready: readyLists)
    }

    private func persist(_ write: () async throws -> Void) async {
        do { try await write() }
        catch { logger.error("Could not save Atlas snapshot: \(error.localizedDescription)") }
    }
}

private struct AtlasBindingUnavailable: LocalizedError {
    var errorDescription: String? { "Binding requires a live Machine and an unbound Session or Workspace." }
}

private struct AtlasMachineUnavailable: LocalizedError {
    var errorDescription: String? { "The target Machine is not live." }
}


private struct AtlasWorkspaceUnavailable: LocalizedError {
    var errorDescription: String? { "Workspace actions require a live checkout." }
}
