import Foundation
import Loopflow
import Observation
import OSLog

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
        preferences = preferencesStore.load()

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
