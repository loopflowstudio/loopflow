#if os(macOS)
import Foundation
import Loopflow
import Testing
@testable import LoopflowMac

@MainActor
struct WorkAdmissionVerticalSliceTests {
    @Test(arguments: [false, true])
    func desktopAndCLIRetryTheSameAdmission(existingWorkspace: Bool) async throws {
        let fixture = try WorkCLIFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        try await fixture.prepare()
        let created = try await fixture.json([
            "work", "create", "--title", "Desktop admission", "--description", "Keep the plan portable", "--json",
        ])
        let task = try #require(created["task"] as? [String: Any])
        let work = try #require(task["id"] as? String)
        let directory = fixture.repo.path
        let request = RunAdmitRequest(directory: directory, creationId: "req-1", work: work,
                                      flow: .named(name: "proof"), from: "review", agent: nil, approve: false)
        func sql(_ query: String) async throws -> String {
            try await fixture.run(["-readonly", fixture.root.appending(path: "loopflow.db").path, query],
                                  executable: "/usr/bin/sqlite3").trimmingCharacters(in: .newlines)
        }
        func worktreeList() async throws -> String {
            try await fixture.run(["worktree", "list", "--porcelain"], executable: "/usr/bin/git")
        }
        if existingWorkspace {
            _ = try await fixture.run(["work", "checkout", work, "--json"])
        }
        let priorWorkspace = try await sql("SELECT id FROM workspaces WHERE work_id='\(work)' AND ended_at IS NULL")
        let priorWorktrees = try await worktreeList()
        #expect(priorWorkspace.isEmpty == !existingWorkspace)
        let primaryRuns = "SELECT run_id FROM runs WHERE task_id='\(work)' AND is_primary=1"
        #expect(try await sql(primaryRuns).isEmpty)

        let server = LocalServerFixture(fixture.lf)
        do {
            let endpoint = ServerEndpoint.unix(path: try await server.location().path())
            let link = try await ServerLink.open(ServerEndpoint(client: endpoint.client, control: {
                try await DropReply(carrier: endpoint.control())
            }, ticketed: endpoint.ticketed))
            let interrupted = RegistryQuery.served(readDeadline: ServerLink.readDeadline) { link }
            do {
                _ = try await interrupted.admitRun(request)
                Issue.record("The reply must not reach Desktop")
            } catch {
                try #require(ServerLink.lostLink(error), "Expected a lost reply, got \(error)")
            }
            await link.close()

            // Read the receipt before anyone retries. The response was lost after commit.
            let committed = try await sql("""
                SELECT json_extract(result,'$.workspace_id'), json_extract(result,'$.run_id')
                FROM creation_receipts WHERE request_id='req-1' AND milestone='complete'
                """)
            try #require(!committed.isEmpty)
            // Admitting the Run and recording its breakpoint are distinct.
            _ = try await fixture.run(["work", "wait", work, "--until", "breakpoint", "--timeout", "15s"])
            let worktrees = try await worktreeList()
            let desktop = fixture.lf.query(server)
            let recovered = try await desktop.admitRun(request)
            let cli = try await fixture.run(["work", "admit", work, "proof", "--from", "review",
                                             "--request-id", "req-1", "--json"])
            #expect(try RegistryQuery.decode(RunAdmitResult.self, from: cli) == recovered)
            #expect(recovered.creationId == request.creationId)
            #expect(recovered.workId.rawValue == work)
            #expect("\(recovered.workspace.id.rawValue)|\(recovered.runId.rawValue)" == committed)
            #expect(recovered.workspace.primaryRunId == recovered.runId)
            #expect(recovered.state == .waiting && recovered.sentence.contains("review"))
            if existingWorkspace {
                #expect(recovered.workspace.id.rawValue == priorWorkspace)
                #expect(worktrees == priorWorktrees)
            }
            #expect(worktrees.contains("worktree \(recovered.workspace.path)\n"))

            for (id, from) in [("req-1", nil), ("fresh-request", "review")] as [(String, String?)] {
                let conflicting = RunAdmitRequest(directory: directory, creationId: id, work: work,
                                                  flow: .named(name: "proof"), from: from, agent: nil, approve: false)
                do {
                    _ = try await desktop.admitRun(conflicting)
                    Issue.record("\(id) should have conflicted")
                } catch let error as ServerError {
                    #expect(error.code == .conflict)
                    if id != request.creationId {
                        #expect(error.message.contains(recovered.runId.rawValue))
                        #expect(error.message.contains("lf run"))
                    }
                }
            }
            #expect(try await desktop.admitRun(request) == recovered)
            #expect(try await sql("SELECT count(*) FROM workspaces WHERE work_id='\(work)'") == "1")
            #expect(try await sql(primaryRuns) == recovered.runId.rawValue)
            #expect(try await worktreeList() == worktrees)

            let detail = try await desktop.workDetail(directory: directory, work: work)
            let cliDetail = try await fixture.run(["work", "get", work, "--json"])
            #expect(try RegistryQuery.decode(WorkDetail.self, from: cliDetail) == detail)
            #expect(detail.lineage.last == detail.work)
            #expect(detail.brief == "Keep the plan portable")
        } catch {
            await server.stop()
            throw error
        }
        await server.stop()
    }
}

/// Give ServerLink a real socket and drop it when the server sends the reply.
private struct DropReply: ServerCarrier {
    let carrier: any ServerCarrier

    func send(_ message: Data) async throws { try await carrier.send(message) }

    func receive() async throws -> Data? {
        guard let data = try await carrier.receive() else { return nil }
        if case .response = try ServerMessage(line: data) {
            await carrier.close()
            return nil
        }
        return data
    }

    func close() async { await carrier.close() }
}
#endif
