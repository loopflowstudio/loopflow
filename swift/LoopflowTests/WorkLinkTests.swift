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
        let repo = list.works[1].id
        let data = try JSONEncoder().encode(list)
        let query = RegistryQuery(serve: { read in
            #expect(read == .workLs(root: repo, depth: 3, includeEnded: true))
            return ReadOutput(data)
        })
        let target = try RegistryQuery.decode(WorkLink.Target.self, from: """
            {"kind":"wave","repo_path":"/studio","repo_id":"\(repo.rawValue)",
             "wave":"delivery/c537a0/record-run","path":null,"line":null}
            """)
        #expect(try await target.workID(using: query) == list.works[3].id)
    }

    @Test func shortNameWinsOverASiblingsIDPrefix() async throws {
        let list = try PortfolioFixture(largeCatalog: false) { records in
            records[2]["short_name"] = "c537a0"
            records[3]["parent_id"] = records[1]["id"]
            records[3]["id"] = "task_c537a000000040008000000000000000"
            records[3]["short_name"] = NSNull()
        }.list
        let data = try JSONEncoder().encode(list)
        let query = RegistryQuery(serve: { _ in ReadOutput(data) })
        let target = try RegistryQuery.decode(WorkLink.Target.self, from: """
            {"kind":"wave","repo_path":"/studio","repo_id":"\(list.works[1].id.rawValue)",
             "wave":"c537a0","path":null,"line":null}
            """)
        #expect(try await target.workID(using: query) == list.works[2].id)
    }

    @Test func ambiguousWaveLinkDoesNotSelectTheFirstSibling() async throws {
        let list = try PortfolioFixture(largeCatalog: false) { records in
            records[3]["parent_id"] = records[1]["id"]
            records[3]["short_name"] = records[2]["short_name"]
        }.list
        let data = try JSONEncoder().encode(list)
        let query = RegistryQuery(serve: { _ in ReadOutput(data) })
        let target = try RegistryQuery.decode(WorkLink.Target.self, from: """
            {"kind":"wave","repo_path":"/studio","repo_id":"\(list.works[1].id.rawValue)",
             "wave":"delivery","path":null,"line":null}
            """)
        await #expect(throws: RegistryQueryError.self) { try await target.workID(using: query) }
    }
}
