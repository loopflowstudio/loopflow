import Foundation
import Testing
import Loopflow
@testable import LoopflowMac

/// The built CLI resolves Work addresses; production Swift routing consumes them.
@Suite("Work addresses from the built CLI", .serialized)
@MainActor
struct WorkOpeningCLITests {
    @Test func sameNamedRepositoriesOpenOnlyWhenQualified() async throws {
        let fixture = try Fixture()
        defer { fixture.remove() }
        var identities: [(path: String, id: String)] = []
        for parent in ["one", "two"] {
            let repo = try fixture.repository(parent: parent, name: "alpha")
            let identity = try await fixture.query.repositoryIdentity(cwd: repo.path)
            identities.append((repo.path, identity.id))
        }

        let router = WorkLinkRouter()
        await #expect(throws: ServerError.self) {
            _ = try await fixture.query.workLink(URL(string: "loopflow://alpha")!)
        }
        #expect(router.inspect().openings.isEmpty, "an ambiguous address changes nothing")

        let chosen = identities[1]
        let address = "loopflow://alpha?repository=\(chosen.id)"
        let resolved = try await fixture.query.workLink(URL(string: address)!)
        #expect(resolved.url == address)
        #expect(resolved.target.kind == .repository)
        #expect(try await resolved.target.atlasWorkID(using: fixture.query) == WorkId(chosen.id))
        #expect(LinkedWork(resolved) == nil, "a repository root delivers no Task or Wave")
        var opened: [RepositoryWorkspace] = []
        let workspace = try await router.openRepository(path: resolved.target.repositoryPath, link: LinkedWork(resolved),
                                                        address: resolved.url, query: fixture.query) { opened.append($0) }
        #expect(opened == [workspace])
        #expect(workspace.id == chosen.id)
        #expect(workspace.path.normalizedFilePath == URL(fileURLWithPath: chosen.path).resolvingSymlinksInPath().path.normalizedFilePath)
        #expect(router.inspect().openings.map(\.url) == [address])
    }

    /// Registered only through the CLI: the Task and its Wave open in that
    /// repository's one window, the Task as its conversation.
    @Test func taskAndWaveAddressesDeliverToTheirRepositoryWindow() async throws {
        let fixture = try Fixture()
        defer { fixture.remove() }
        let repo = try fixture.repository(parent: "work", name: "beta", planningRemote: true)
        struct Created: Decodable, Sendable {
            struct Task: Decodable, Sendable { let identifier: String }
            let task: Task
        }
        let identifier = try await fixture.json(["task", "create", "--wave", "proof", "--title", "Arrives through CLI", "--json"],
                                                cwd: repo, as: Created.self).task.identifier

        let router = WorkLinkRouter()
        var windows: [RepositoryWorkspace] = []
        var received: [LinkedWork] = []
        for address in ["loopflow://beta/task/\(identifier)", "loopflow://beta/wave/proof"] {
            let resolved = try await fixture.query.workLink(URL(string: address)!)
            #expect(resolved.url == address)
            let work = try await resolved.target.atlasWorkID(using: fixture.query)
            let saved = try await fixture.query.workDetail(directory: repo.path, work: work.rawValue)
            #expect(saved.work.title == (resolved.target.kind == .task ? "Arrives through CLI" : "proof"))
            let link = try #require(LinkedWork(resolved))
            let workspace = try await router.openRepository(path: resolved.target.repositoryPath, link: link,
                                                            address: resolved.url, query: fixture.query) { windows.append($0) }
            if !router.hasWindow(workspace.id) {
                router.register(UUID(), repository: workspace.id, openingRequests: router.workspaceRequests(workspace.id),
                                focus: {}, inspect: Self.inspection, perform: { DesktopActionOutcome(pane: $0.pane?.pane, tab: $0.pane?.tab) },
                                readText: { _ in throw RegistryQueryError("No terminal") }) { received.append($0) }
            }
        }
        while received.count < 2 { await Task.yield() }
        #expect(windows.count == 1, "both open in the repository's one window")
        guard case .task(let task) = received[0] else { Issue.record("Expected the Task first"); return }
        #expect(task.issue == identifier)
        #expect(task.conversation, "an external Task link opens its conversation")
        #expect(task.address == "loopflow://beta/task/\(identifier)")
        #expect(received[1] == .wave(id: "proof", address: "loopflow://beta/wave/proof"))
    }

    @Test func localCreatedAndReopenedNamesPrecedeRoadmapDelivery() async throws {
        let fixture = try Fixture()
        defer { fixture.remove() }
        let repo = try fixture.repository(parent: "local", name: "readable", planningRemote: true)
        struct Created: Decodable, Sendable {
            struct Task: Decodable, Sendable { let identifier: String }
            let task: Task
        }
        let created = try await fixture.json(["task", "create", "--title", "Locally readable", "--json"],
                                              cwd: repo, as: Created.self)
        let identifier = created.task.identifier
        let model = WorkModel(query: fixture.query, repoPath: repo.path)
        for reopened in [false, true] {
            if reopened {
                _ = try await fixture.lf.run(["task", "complete", identifier, "--json"], cwd: repo)
                _ = try await fixture.lf.run(["task", "reopen", identifier, "--json"], cwd: repo)
            }
            let plan = try await fixture.query.viewPlan(expression: "task:" + identifier, repoPath: repo.path)
            let content = try #require(plan.contents.first { $0.work.kind == .task })
            // Deliver only the local selection; neither tracker nor roadmap is needed to name it.
            model.applySelectionPlans([plan], reason: "")
            #expect(model.roadmap.isLoading)
            #expect(model.workspaceTitle(content.work) == "Locally readable")
            #expect(model.taskPresentation(id: content.work.id).identifier == identifier)
            #expect(model.taskPresentation(id: content.work.id).context == nil)
            #expect(model.taskOpening == nil, "display identity never establishes conversation readiness")
        }
    }

    private static func inspection(_ repository: String, _ window: UUID) -> DesktopWindowInspection {
        DesktopWindowInspection(repository: repository, window: window.uuidString, path: nil,
            destination: .work(WorkWorkspaceKey(repository: "repo", kind: .repository, id: "repo")), history: DesktopHistory(back: 0, forward: 0), reading: "loading", reason: nil,
            task: nil, session: nil, list: [], actions: [], workspaces: [], openWork: [], view: nil, viewParts: [], opening: nil)
    }

    private struct Fixture {
        let root: URL
        let lf: BuiltLf
        /// One query, so one private server: each `lf.query` starts its own.
        let query: RegistryQuery

        init() throws {
            root = FileManager.default.temporaryDirectory.appendingPathComponent("work-open-\(UUID().uuidString)")
                .resolvingSymlinksInPath()
            let home = root.appendingPathComponent("home")
            try FileManager.default.createDirectory(at: home, withIntermediateDirectories: true)
            lf = try BuiltLf(home: home)
            query = lf.query
        }

        func remove() { try? FileManager.default.removeItem(at: root) }

        func repository(parent: String, name: String, planningRemote: Bool = false) throws -> URL {
            let repo = root.appendingPathComponent(parent).appendingPathComponent(name)
            try FileManager.default.createDirectory(at: repo, withIntermediateDirectories: true)
            try Self.git(["init", "-q", "-b", "main"], in: repo)
            try Self.git(["-c", "user.name=T", "-c", "user.email=t@e", "commit", "-q", "--allow-empty", "-m", "init"], in: repo)
            if planningRemote {
                let remote = root.appendingPathComponent("\(name)-planning.git").path
                try Self.git(["init", "-q", "--bare", remote], in: repo)
                try Self.git(["remote", "add", "origin", remote], in: repo)
            }
            return repo
        }

        func json<T: Decodable & Sendable>(_ args: [String], cwd: URL, as type: T.Type) async throws -> T {
            try JSONDecoder().decode(type, from: Data(try await lf.run(args, cwd: cwd).utf8))
        }

        private static func git(_ args: [String], in directory: URL) throws {
            let process = Process()
            process.executableURL = URL(fileURLWithPath: "/usr/bin/git")
            process.arguments = args
            process.currentDirectoryURL = directory
            process.environment = ["PATH": "/usr/bin:/bin", "GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": "/dev/null"]
            try process.run()
            process.waitUntilExit()
            guard process.terminationStatus == 0 else { throw RegistryQueryError("git \(args.joined(separator: " ")) failed") }
        }
    }
}
