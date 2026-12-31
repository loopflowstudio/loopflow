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
        case .changes, .turn: .changes
        case .workflow: .workflow
        case .review, .page, .retainedPage, .landed: .review
        }
    }
}

extension WorkTreeProjection {
    // A Session can belong to a Work while its Workspace remains unbound.
    func pageOwner(_ files: WorkspaceAddress?, asking: WorkId?) -> WorkId? {
        files.flatMap { workID(for: $0.place) } ?? asking
    }

    func checkout(for session: SessionAddress) -> WorkspaceAddress? {
        let choices = checkouts(for: session.place).filter { $0.machine == session.machine }
        return choices.count == 1 ? choices.first : nil
    }

    func checkouts(for place: ViewAddress.Place, including requested: WorkspaceAddress?) -> [WorkspaceAddress] {
        let choices = checkouts(for: place)
        // A turn opened on a Work page may come from a separate, unbound checkout.
        guard let requested, !choices.contains(requested), checkouts(for: requested.place).contains(requested) else {
            return choices
        }
        return [requested] + choices
    }

    func checkouts(for place: ViewAddress.Place) -> [WorkspaceAddress] {
        if case .workspace(let machine, let id) = place {
            guard let report = workspace(place), report.value.endedAt == nil else { return [] }
            return [.init(workspace: id, machine: machine)]
        }
        if let workspace = session(place)?.workspacePlace {
            let checkout = checkouts(for: workspace)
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
        if target.mode == .changes, target != last[.changes] { diff = DiffPosition() }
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

    func choose(_ files: WorkspaceAddress) -> ViewAddress.Target {
        checkout = files
        // A saved file or turn must not override the picker when switching modes.
        if mode == .changes {
            last[.files] = nil
            return .changes(checkout: files)
        }
        last[.changes] = nil
        return .files
    }

    func resolve(_ choices: [WorkspaceAddress]) -> WorkspaceAddress? {
        switch target {
        case .file(let machine, let id, _, _, _):
            return choices.first { $0.workspace == id && $0.machine == machine }
        case .changes(let requested?) where choices.contains(requested):
            return requested
        default:
            if let checkout, choices.contains(checkout) { return checkout }
            return choices.count == 1 ? choices.first : nil
        }
    }
}
