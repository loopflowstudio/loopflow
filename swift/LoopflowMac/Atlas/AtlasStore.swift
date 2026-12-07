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
    private var stateError: String?
    private var readyError: String?
    var fleetError: String? { stateError ?? readyError }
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
            group.addTask { await self.observeWorkList() }
            group.addTask { await self.observeFleet() }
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

    func reply(_ request: CheckpointReplyRequest, work: WorkId) async throws -> CheckpointReplyResult {
        // Send the exact previewed generation, even if another answer is
        // already visible. The holder decides the CAS and names the winner.
        return try await transport.reply(request, work: work, requestID: UUID().uuidString)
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

    func sendSteer(_ body: String, to target: SteerTarget, on machine: String?) async throws -> SteerReceipt {
        let task: WorkId?
        if case .session(let id) = target, let machine {
            task = projection.states.first { _, reports in
                reports.contains { $0.machine.id == machine && $0.value.sessions.contains { $0.id == id } }
            }?.key
        } else {
            task = nil
        }
        return try await transport.sendSteer(body, to: target, task: task,
                                             delivery: .immediate, requestID: UUID().uuidString)
    }

    func observeSteer(_ id: String, task: String?) async -> AsyncThrowingStream<Steer, any Error> {
        await transport.observeSteer(id, task: task)
    }

    func retractSteer(_ id: String) async throws -> SteerRetraction {
        try await transport.retractSteer(id, requestID: UUID().uuidString)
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
        try await transport.openViewer(viewer, argv: ["lf", "session", "resume", address.id], on: address.machine)
    }

    private func observeWorkList() async {
        do {
            for try await reading in await transport.observeWorkList() {
                try Task.checkCancellation()
                workListError = reading.failure
                if let list = reading.current, list != workList {
                    workList = list
                    rebuildProjection()
                    await persist { try await self.cache.saveWork(list) }
                }
            }
        } catch {
            if !Task.isCancelled { workListError = error.localizedDescription }
        }
    }

    private func observeFleet() async {
        for await update in await transport.observeFleet() {
            guard !Task.isCancelled else { break }
            switch update {
            case .state(let reading):
                stateError = reading.failure
                if let rows = reading.current {
                    machineStates = indexed(rows, machine: \.machine)
                    machines = machineStates.mapValues { machine($0, body: \.machine) }
                    rebuildProjection()
                    await persist { try await self.cache.saveStates(self.machineStates) }
                } else {
                    machineStates = cached(machineStates, observedAt: \.observedAt)
                    rebuildProjection()
                }
            case .ready(let reading):
                readyError = reading.failure
                if let rows = reading.current {
                    readyLists = indexed(rows, machine: \.machine)
                    rebuildProjection()
                    await persist { try await self.cache.saveReadyLists(self.readyLists) }
                } else {
                    readyLists = cached(readyLists, observedAt: \.observedAt)
                    rebuildProjection()
                }
            }
        }
        machineStates = cached(machineStates, observedAt: \.observedAt)
        readyLists = cached(readyLists, observedAt: \.observedAt)
        rebuildProjection()
    }

    private func indexed<Value>(_ rows: [Remote<Value>], machine body: KeyPath<Value, MachineRef>) -> [String: Remote<Value>] {
        rows.reduce(into: [:]) { result, row in
            if let id = machine(row, body: body).id { result[id] = row }
        }
    }

    private func machine<Value>(_ row: Remote<Value>, body: KeyPath<Value, MachineRef>) -> MachineRef {
        switch row {
        case .live(let value), .cached(_, let value): value[keyPath: body]
        case .unreachable(let machine, _, _): machine
        }
    }

    private func cached<Value>(_ rows: [String: Remote<Value>],
                               observedAt: KeyPath<Value, Int64>) -> [String: Remote<Value>] {
        rows.mapValues { row in
            if case .live(let value) = row { return .cached(at: value[keyPath: observedAt], value: value) }
            return row
        }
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
