import Foundation
import Loopflow
import LoopflowDesign
import Observation

extension CompanionMode {
    @MainActor static func items(for work: WorkId?) -> [ModeStrip<Self>.Item] {
        let allowed = modes(for: work)
        return WorkAction.modes.compactMap { action in
            guard let mode = action.companionMode, allowed.contains(mode) else { return nil }
            return .init(mode, mode.label(for: work), symbol: mode.symbol, shortcut: action.key.display)
        }
    }
}

extension ViewAddress.Target {
    var mode: CompanionMode {
        switch self {
        case .brief: .brief
        case .files, .file: .files
        case .changes: .changes
        case .workflow: .workflow
        case .review, .page, .retainedPage, .landed: .review
        }
    }
}

extension WorkTreeProjection {
    func boundCheckout(_ files: WorkspaceAddress?) -> WorkspaceAddress? {
        guard let files, workID(for: files.place) != nil else { return nil }
        return files
    }

    func checkouts(for place: ViewAddress.Place) -> [WorkspaceAddress] {
        if case .workspace(let machine, let id) = place {
            guard let report = workspace(place), report.value.endedAt == nil else { return [] }
            return [.init(workspace: id, machine: machine)]
        }
        if let session = session(place), let id = session.value.workspaceId {
            let checkout = checkouts(for: .workspace(machineId: session.machine, id: id))
            if !checkout.isEmpty { return checkout }
        }
        guard let work = workID(for: place) else { return [] }
        return (states[work] ?? []).flatMap { report in
            report.value.workspaces.filter { $0.endedAt == nil }.map {
                WorkspaceAddress(workspace: $0.id, machine: report.machine)
            }
        }
    }
}

/// Work comparisons identify a Machine, even from a specific Workspace.
struct ChangesScope {
    enum Destination: Equatable {
        case chooseMachine
        case ambiguous
        case checkout(WorkspaceAddress)
    }

    let machines: [String]
    let machine: String?
    let destination: Destination

    init(_ choices: [WorkspaceAddress], requested: String?, preferred: String? = nil) {
        let groups = Dictionary(grouping: choices, by: \.machine)
        machines = groups.keys.sorted()
        let available = preferred.flatMap { groups[$0] == nil ? nil : $0 }
        let selected = requested ?? available ?? (machines.count == 1 ? machines.first : nil)
        guard let selected, let matches = groups[selected], let first = matches.first else {
            machine = nil
            destination = .chooseMachine
            return
        }
        machine = selected
        destination = matches.count == 1 ? .checkout(first) : .ambiguous
    }
}

extension WorkStore {
    func checkoutLabel(_ files: WorkspaceAddress) -> String {
        let branch = projection.workspace(files.place)?.value.branch ?? files.workspace.rawValue
        return "\(machineName(files.machine)) · \(branch)"
    }
}

/// Remember lightweight selections across visits. The visible readers own their snapshots.
@MainActor @Observable
final class WorkCompanionStore {
    private var mode: CompanionMode = .brief
    var target: ViewAddress.Target { destination(mode) }
    private var last: [CompanionMode: ViewAddress.Target] = [:]
    var checkout: WorkspaceAddress?
    var diff = DiffPosition()
    var searchRequest = 0

    // A restored Workspace may have no binding until the first Machine reading.
    func shownTarget(for work: WorkId?) -> ViewAddress.Target {
        CompanionMode.modes(for: work).contains(mode) ? target : .brief
    }

    func select(_ target: ViewAddress.Target) {
        if case .changes = target, target != last[.changes] { diff = DiffPosition() }
        mode = target.mode
        last[mode] = target
    }

    func destination(_ mode: CompanionMode) -> ViewAddress.Target {
        if let saved = last[mode] { return saved }
        switch mode {
        case .brief: return .brief
        case .changes: return .changes()
        case .workflow: return .workflow()
        case .files: return .files
        case .review: return .review
        }
    }

    func resolve(_ choices: [WorkspaceAddress]) -> WorkspaceAddress? {
        switch target {
        case .file(let machine, let id, _, _, _):
            return choices.first { $0.workspace == id && $0.machine == machine }
        case .changes(.some(let machine), _):
            let matching = choices.filter { $0.machine == machine }
            return matching.count == 1 ? matching.first : nil
        default:
            if let checkout, choices.contains(checkout) { return checkout }
            return choices.count == 1 ? choices.first : nil
        }
    }
}
