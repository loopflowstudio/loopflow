import Foundation
import Loopflow

/// The Machine that runs a Work and its open Workspace, once it has one.
struct WorkPlacement: Equatable, Sendable {
    let machine: String
    let workspace: WorkspaceId?

    var address: WorkspaceAddress? {
        workspace.map { WorkspaceAddress(workspace: $0, machine: machine) }
    }
}

public struct WorkNotStarted: StructuredError {
    public var failure: FailureText { .sentence("No Workspace yet.") }
}

extension RemoteMobileClient {
    /// An unreachable owner throws, so it never reads as Not started.
    func placement(for work: WorkId) async throws -> WorkPlacement {
        let owner = try await query.workDetail(work).work.owner?.machineId ?? machineID
        let workspaces = try await query.workspaces(of: work, machine: owner)
        return WorkPlacement(machine: owner, workspace: workspaces.first { $0.endedAt == nil }?.id)
    }

    public func workspaceAddress(for work: WorkId, checkout: WorkspaceAddress? = nil) async throws -> WorkspaceAddress {
        if let checkout { return checkout }
        guard let address = try await placement(for: work).address else { throw WorkNotStarted() }
        return address
    }

    public func file(work: WorkId, path: String, maxBytes: UInt64? = nil) async throws -> WorkspaceFileSnapshot {
        let address = try await workspaceAddress(for: work)
        return try await query.workspaceFile(address, path: path, maxBytes: maxBytes)
    }

    public func changes(work: WorkId, checkout: WorkspaceAddress? = nil) async throws -> WorkspaceChangesSnapshot {
        let address = try await workspaceAddress(for: work, checkout: checkout)
        return try await query.workspaceChanges(address)
    }

    public func diff(work: WorkId, path: String, checkout: WorkspaceAddress? = nil) async throws -> WorkspaceDiffSnapshot {
        let address = try await workspaceAddress(for: work, checkout: checkout)
        return try await query.workspaceDiff(address, path: path)
    }

    func shell(work: WorkId) async throws -> (workspace: WorkspaceId, machine: String, shellID: String) {
        let address = try await workspaceAddress(for: work)
        return (address.workspace, address.machine, Self.shellID(work: work))
    }
}
