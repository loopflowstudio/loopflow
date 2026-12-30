import Foundation
import Loopflow

/// The Machine that runs a Work and its open Workspace, once it has one.
public struct WorkPlacement: Equatable, Sendable {
    public let machine: String
    public let workspace: WorkspaceId?

    public var address: WorkspaceAddress? {
        workspace.map { WorkspaceAddress(workspace: $0, machine: machine) }
    }
}

public struct WorkNotStarted: LocalizedError {
    public var errorDescription: String? { "No Workspace yet." }
}

extension RemoteMobileClient {
    /// An unreachable owner throws, so it never reads as Not started.
    public func placement(for work: WorkId) async throws -> WorkPlacement {
        let owner = try await query.workDetail(work).work.owner?.machineId ?? savedMachine.machineID
        let workspaces = try await query.workspaces(of: work, machine: owner)
        return WorkPlacement(machine: owner, workspace: workspaces.first { $0.endedAt == nil }?.id)
    }

    private func workspaceAddress(for work: WorkId) async throws -> WorkspaceAddress {
        guard let address = try await placement(for: work).address else { throw WorkNotStarted() }
        return address
    }

    public func file(work: WorkId, path: String, maxBytes: UInt64? = nil) async throws -> TaskFileSnapshot {
        let address = try await workspaceAddress(for: work)
        return try await query.workspaceFile(address.workspace, machine: address.machine, path: path, maxBytes: maxBytes)
    }

    func shell(work: WorkId) async throws -> (WorkspaceId, machine: String, shellID: String) {
        let address = try await workspaceAddress(for: work)
        return (address.workspace, address.machine, Self.shellID(work: work))
    }
}
