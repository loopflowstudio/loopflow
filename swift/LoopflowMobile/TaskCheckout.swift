import Foundation
import Loopflow

/// Where a Task's files and shell are: the Machine that runs it, and its
/// Workspace there once it has one.
public struct TaskCheckout: Equatable, Sendable {
    public let machine: String
    public let workspace: Workspace?
}

/// A Task with no Workspace yet, so nothing to read or open.
public struct TaskNotStarted: LocalizedError {
    public var errorDescription: String? { "The Task has no checkout yet." }
}

extension RemoteMobileClient {
    /// The Work's owner names the Machine; that Machine names its open Workspace.
    /// An unreachable owner throws, so it never reads as Not started.
    public func checkout(task: String) async throws -> TaskCheckout {
        let owner = try await query.workDetail(task).work.owner?.machineId ?? savedMachine.machineID
        let workspaces = try await query.workspaces(of: WorkId(task), machine: owner)
        return TaskCheckout(machine: owner, workspace: workspaces.first { $0.endedAt == nil })
    }

    private func workspace(task: String) async throws -> (WorkspaceId, machine: String) {
        let checkout = try await checkout(task: task)
        guard let workspace = checkout.workspace else { throw TaskNotStarted() }
        return (workspace.id, checkout.machine)
    }

    /// One file of the Task's checkout, or its version at commit `at`.
    public func file(task: String, path: String, maxBytes: UInt64? = nil) async throws -> TaskFileSnapshot {
        let (workspace, machine) = try await workspace(task: task)
        return try await query.workspaceFile(workspace, machine: machine, path: path, maxBytes: maxBytes)
    }

    /// The phone's one shell in a Task's Workspace.
    func shell(task: String) async throws -> (WorkspaceId, machine: String, shellID: String) {
        let (workspace, machine) = try await workspace(task: task)
        return (workspace, machine, Self.shellID(task: task))
    }

    /// Every Machine's Workspaces and Runs, kept current.
    func observeMachines() -> ServerWatch<SubscriptionFrame<[MachineReading<MachineState>]>> {
        ServerLink.watchReadings(.machinesState(), as: [MachineReading<MachineState>].self,
                                 retry: .persistent()) { [self] in try await connection() }
    }
}
