import Foundation
import Loopflow
import LoopflowDesign
import Observation

enum CompanionMode: String, CaseIterable {
    case brief = "Brief", changes = "Changes", files = "Files", workflow = "Workflow", pages = "Pages"

    @MainActor static let items: [ModeStrip<Self>.Item] = [
        .init(.brief, "Brief", symbol: "doc.text", shortcut: "⌥⌘1"),
        .init(.changes, "Changes", symbol: "plus.forwardslash.minus", shortcut: "⌥⌘2"),
        .init(.files, "Files", symbol: "folder", shortcut: "⌥⌘3"),
        .init(.workflow, "Workflow", symbol: "list.number", shortcut: "⌥⌘4"),
        .init(.pages, "Pages", symbol: "book", shortcut: "⌥⌘5")
    ]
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

/// Remember lightweight selections across visits. The visible readers own their snapshots.
@MainActor @Observable
final class WorkCompanionStore {
    private(set) var target: ViewAddress.Target = .brief
    private var last: [CompanionMode: ViewAddress.Target] = [:]
    var checkout: WorkCheckoutFiles?
    var diff = DiffPosition()
    var searchRequest = 0

    func select(_ target: ViewAddress.Target) {
        if case .changes = target, target != last[.changes] { diff = DiffPosition() }
        self.target = target
        last[target.mode] = target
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
