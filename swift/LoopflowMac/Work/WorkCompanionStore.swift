import Foundation
import Loopflow
import LoopflowDesign
import Observation

extension CompanionMode {
    @MainActor static var items: [ModeStrip<Self>.Item] {
        zip(allCases, WorkAction.modes).map { mode, action in
            .init(mode, mode.rawValue, symbol: mode.symbol, shortcut: action.key.display)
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
        case .pages, .page: .pages
        }
    }
}

struct WorkCheckoutFiles: Hashable, Codable {
    let workspace: WorkspaceId
    let machine: String

    var place: ViewAddress.Place { .workspace(machineId: machine, id: workspace) }
}

extension WorkTreeProjection {
    func checkouts(for place: ViewAddress.Place) -> [WorkCheckoutFiles] {
        if case .workspace(let machine, let id) = place {
            guard let report = workspace(place), report.value.endedAt == nil else { return [] }
            return [.init(workspace: id, machine: machine)]
        }
        guard let work = workID(for: place) else { return [] }
        return (states[work] ?? []).flatMap { report in
            report.value.workspaces.filter { $0.endedAt == nil }.map {
                WorkCheckoutFiles(workspace: $0.id, machine: report.machine)
            }
        }
    }
}

/// Rev 33 comparisons identify a Machine, even from a specific Workspace.
struct ChangesScope {
    enum Destination: Equatable {
        case chooseMachine
        case ambiguous
        case checkout(WorkCheckoutFiles)
    }

    let machines: [String]
    let machine: String?
    let destination: Destination

    init(_ choices: [WorkCheckoutFiles], requested: String?) {
        let groups = Dictionary(grouping: choices, by: \.machine)
        machines = groups.keys.sorted()
        let selected = requested ?? (machines.count == 1 ? machines.first : nil)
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
    func checkoutLabel(_ files: WorkCheckoutFiles) -> String {
        let branch = projection.workspace(files.place)?.value.branch ?? files.workspace.rawValue
        return "\(machineName(files.machine)) · \(branch)"
    }
}

/// Remember lightweight selections across visits. The visible readers own their snapshots.
@MainActor @Observable
final class WorkCompanionStore {
    private(set) var mode: CompanionMode = .brief
    var target: ViewAddress.Target { destination(mode) }
    private var last: [CompanionMode: ViewAddress.Target] = [:]
    var checkout: WorkCheckoutFiles?
    var diff = DiffPosition()
    var searchRequest = 0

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
        case .pages: return .pages
        }
    }

    func choose(_ files: WorkCheckoutFiles) -> ViewAddress.Target {
        checkout = files
        switch target {
        case .page(let machine, nil, let path) where machine == files.machine:
            return .page(machineId: machine, workspace: files.workspace, path: path)
        case .page, .pages: return .pages
        default: return .files
        }
    }

    func resolve(_ choices: [WorkCheckoutFiles]) -> WorkCheckoutFiles? {
        switch target {
        case .file(let machine, let id, _, _, _), .page(let machine, .some(let id), _):
            return choices.first { $0.workspace == id && $0.machine == machine }
        case .changes(.some(let machine), _), .page(let machine, nil, _):
            let matching = choices.filter { $0.machine == machine }
            return matching.count == 1 ? matching.first : nil
        default:
            if let checkout, choices.contains(checkout) { return checkout }
            return choices.count == 1 ? choices.first : nil
        }
    }
}
