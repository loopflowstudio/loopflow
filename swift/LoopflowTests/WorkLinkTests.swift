import Foundation
import Testing
import Loopflow

struct WorkLinkTests {
    @Test func waveLinksResolveBelowTheNamedRepositoryWithoutALocalRunner() async throws {
        let list = try PortfolioFixture(largeCatalog: false) { records in
            records[3]["parent_id"] = "task_c537a000000040008000000000000000"
            let sprint = try #require(records.firstIndex { $0["id"] as? String == "intermediate" })
            records[sprint]["id"] = records[3]["parent_id"]
        }.list
        #expect(try await resolve("delivery/c537a0/record-run", in: list) == list.works[3].id)
    }

    @Test func shortNameWinsOverASiblingsIDPrefix() async throws {
        let list = try PortfolioFixture(largeCatalog: false) { records in
            records[2]["short_name"] = "c537a0"
            records[3]["parent_id"] = records[1]["id"]
            records[3]["id"] = "task_c537a000000040008000000000000000"
            records[3]["short_name"] = NSNull()
        }.list
        #expect(try await resolve("c537a0", in: list) == list.works[2].id)
    }

    @Test func ambiguousWaveLinkDoesNotSelectTheFirstSibling() async throws {
        let list = try PortfolioFixture(largeCatalog: false) { records in
            records[3]["parent_id"] = records[1]["id"]
            records[3]["short_name"] = records[2]["short_name"]
        }.list
        await #expect(throws: RegistryQueryError.self) { try await resolve("delivery", in: list) }
    }

    private func resolve(_ path: String, in list: WorkList) async throws -> WorkId {
        let repo = list.works[1].id
        let depth = UInt32(path.split(separator: "/").count)
        let data = try JSONEncoder().encode(list)
        let query = RegistryQuery(serve: { read in
            #expect(read == .workLs(root: repo, depth: depth, includeEnded: true))
            return ReadOutput(data)
        })
        let target = try RegistryQuery.decode(WorkLink.Target.self, from: """
            {"kind":"wave","repo_path":"/studio","repo_id":"\(repo.rawValue)",
             "task":null,"task_id":null,"session":null,"execution_machine":null,
             "wave":"\(path)","path":null,"line":null}
            """)
        return try await target.workID(using: query)
    }
}
