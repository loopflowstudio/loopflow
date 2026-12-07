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
    private(set) var machineStates: [String: MachineReading<MachineState>] = [:]
    private var localMachine: String?
    private var watchingRequests: Set<WorkId> = []
    private(set) var watchingError: String?
    private(set) var projection = AtlasTreeProjection(works: [], machines: [:], states: [:])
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
        for (id, entry) in snapshot?.machines ?? [:] {
            machines[id] = MachineRef(id: id, label: entry.label)
            machineStates[id] = MachineReading(
                machine: id, label: entry.label, reading: .cached(at: entry.state.observedAt, value: entry.state)
            )
        }
        workList = snapshot?.work
        projection = AtlasTreeProjection(works: workList?.works ?? [], machines: machines, states: machineStates)
    }

    /// The view owns this task. Cache publication has already happened in init.
    func observe() async {
        await withTaskGroup(of: Void.self) { group in
            group.addTask { await self.observeWorkTree() }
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

    func canSetWatching(_ id: WorkId, watching: Bool) -> Bool {
        !watchingRequests.contains(id) && watchingMachine(for: id, watching: watching) != nil
    }

    func setWatching(_ id: WorkId, watching: Bool) async {
        guard !watchingRequests.contains(id),
              let machine = watchingMachine(for: id, watching: watching) else { return }
        watchingRequests.insert(id)
        defer { watchingRequests.remove(id) }
        watchingError = nil
        let previousCanvas = canvas
        do {
            let execution = try await transport.setWorkWatching(id, watching: watching, on: machine)
            guard canvas == previousCanvas else { return }
            if execution.watching {
                show(.page(.work(id)))
            } else if canvas == .page(.work(id)) {
                if let parent = projection.openAncestor(of: id) {
                    show(.page(.work(parent.id)))
                } else {
                    preferences.selection = nil
                    show(.allWork)
                }
            }
        } catch {
            watchingError = error.localizedDescription
        }
    }

    private func watchingMachine(for id: WorkId, watching: Bool) -> String? {
        let reports = projection.states[id] ?? []
        if !watching {
            return reports.first(where: { $0.cachedAt == nil && $0.value.watching })?.machine.id
        }
        let machine = projection.work(id)?.owner?.machineId
            ?? reports.first(where: { $0.cachedAt == nil && $0.value.primaryRun != nil })?.machine.id
            ?? localMachine
        return machine.flatMap { isLive($0) ? $0 : nil }
    }

    var readyCount: Int { projection.ready.count }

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
        if case .live = machineStates[id]?.reading { return true }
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
        steerMachine(for: target, on: machine) != nil
    }

    private func steerMachine(for target: SteerTarget, on machine: String?) -> String? {
        switch target {
        case .work(let work):
            guard !projection.steerReach(for: work).sessions.isEmpty,
                  let accepting = projection.work(work)?.owner?.machineId ?? localMachine,
                  isLive(accepting) else { return nil }
            return accepting
        case .session(let id):
            guard let machine, projection.hasLiveSession(.init(machine: machine, id: id)) else { return nil }
            return machine
        }
    }

    func sendSteer(_ body: String, to target: SteerTarget, on machine: String?) async throws -> AtlasSteerReceipt {
        guard let accepting = steerMachine(for: target, on: machine) else { throw AtlasMachineUnavailable() }
        return try await transport.sendSteer(body, to: target, on: accepting)
    }

    func observeSteer(_ receipt: AtlasSteerReceipt) async -> AsyncStream<Steer> {
        await transport.observeSteer(receipt.steer.id, on: receipt.machine)
    }

    func retractSteer(_ receipt: AtlasSteerReceipt) async throws -> AtlasSteerReceipt {
        let steer = try await transport.retractSteer(receipt.steer.id, on: receipt.machine)
        return AtlasSteerReceipt(machine: receipt.machine, steer: steer)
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

    private func observeWorkTree() async {
        do {
            let feed = await transport.observeWorkTree(root: nil, depth: nil, includeEnded: false)
            for try await list in feed {
                try Task.checkCancellation()
                workListError = nil
                guard workList != list else { continue }
                workList = list
                rebuildProjection()
                await persist { try await self.cache.saveWork(list) }
            }
            guard !Task.isCancelled else { return }
            workListError = "Work tree feed closed."
        } catch {
            guard !Task.isCancelled else { return }
            workListError = error.localizedDescription
        }
    }

    private func observeMachines() async {
        do {
            let inventory = try await transport.machines()
            try Task.checkCancellation()
            localMachine = inventory.first?.id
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
            for try await state in feed {
                try Task.checkCancellation()
                guard state.machine == id else {
                    reason = "Machine feed reported a different identity."
                    break
                }
                guard state != machineStates[id] else { continue }
                machineStates[id] = state
                machines[id] = MachineRef(id: id, label: state.label)
                rebuildProjection()
                if case .live(let value) = state.reading {
                    await persist { try await self.cache.saveState(value, machine: id, label: state.label) }
                }
            }
        } catch {
            reason = error.localizedDescription
        }

        let previous = machineStates[id]
        let label = previous?.label ?? atlasMachineName(machine)
        let lastSeenAt: Int64?
        switch previous?.reading {
        case .live(let value):
            if Task.isCancelled {
                machineStates[id] = MachineReading(
                    machine: id, label: label,
                    reading: .cached(at: value.observedAt, value: value)
                )
                rebuildProjection()
                return
            }
            lastSeenAt = value.observedAt
        case .cached(let at, _): lastSeenAt = at
        case .unreachable: return
        case nil: lastSeenAt = nil
        }
        guard !Task.isCancelled else { return }
        machineStates[id] = MachineReading(
            machine: id, label: label,
            reading: .unreachable(lastSeenAt: lastSeenAt, reason: reason)
        )
        rebuildProjection()
    }

    private func rebuildProjection() {
        projection = AtlasTreeProjection(works: workList?.works ?? [], machines: machines, states: machineStates)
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
