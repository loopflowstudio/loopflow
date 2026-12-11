#if os(macOS)
import Foundation
import Testing
@testable import Loopflow
@testable import LoopflowMac

let fixtureMachineId = "home_00000000000000000000000000000001"
func fixtureWorkspace(_ path: String) -> WorkspaceIdentity {
    WorkspaceIdentity(machineId: fixtureMachineId, worktree: path)
}

func fixtureViewPlan(owner: WorkWorkspaceKey, members: [WorkViewPlan.Content],
                     slots: DashboardSlotLayout = DashboardSlotLayout(root: .slot(0))) -> WorkViewPlan {
    let refs = members.map { WorkMemberRef(source: [owner.id], work: $0.work) }
    return WorkViewPlan(name: nil, pinned: false, dashboardID: nil, repository: owner.repository, repositoryPath: "/src/fixture",
        selection: WorkSelection(id: owner.id, expression: owner.kind == .repository ? .repository : .wave(owner.id)), savedRevision: nil,
        resolution: WorkSelectionResolution(attention: [], members: refs, unavailable: []),
        arrangement: WorkArrangement(order: refs, hidden: [], mode: .auto),
        projection: WorkArrangementProjection(visible: refs, suppressed: []), slots: slots, contents: members, viewer: nil)
}
func fixtureStartedPlan(_ tasks: [(id: String, states: [WorkSelectionState])], repository: String = "repo") -> WorkViewPlan {
    let members = tasks.map {
        WorkViewPlan.Content(work: .init(repository: repository, kind: .task, id: $0.id), title: $0.id,
            states: $0.states, identifier: nil, workingGroup: .active, graphStep: nil, primarySession: nil, location: nil, argv: nil, unavailable: [], openChildren: nil)
    }
    return fixtureViewPlan(owner: .init(repository: repository, kind: .repository, id: repository), members: members)
}

func fixtureWorkingPlan(_ ids: [String]) -> WorkViewPlan {
    fixtureStartedPlan(ids.map { ($0, [.open, .working]) })
}

/// A command in a terminal of its own, as a Ghostty pane would run it.
@MainActor
final class TerminalRun {
    private let process: Process
    private let input = Pipe()
    private let output: URL
    private let exited: AsyncStream<Int32>

    init(_ process: Process, output: URL) throws {
        self.process = process
        self.output = output
        try Data().write(to: output)
        process.standardInput = input
        process.standardOutput = try FileHandle(forWritingTo: output)
        process.standardError = process.standardOutput
        let (exited, ended) = AsyncStream<Int32>.makeStream()
        self.exited = exited
        process.terminationHandler = { ended.yield($0.terminationStatus); ended.finish() }
        try process.run()
    }

    var text: String { (try? String(contentsOf: output, encoding: .utf8)) ?? "" }

    func waitFor(_ expected: String, at location: SourceLocation = #_sourceLocation) async throws {
        try await eventually("terminal shows \(expected)", at: location, showing: { self.text }) { self.text.contains(expected) }
    }

    func send(_ text: String) { input.fileHandleForWriting.write(Data(text.utf8)) }

    /// Close the terminal's input and wait for the command to end.
    func finish() async throws -> (status: Int32, output: String) {
        try? input.fileHandleForWriting.close()
        var status: Int32 = -1
        for await code in exited { status = code }
        return (status, text)
    }

    /// Close this viewer only, as closing its window would; what it attached to keeps running.
    func detach() async {
        process.terminate()
        for await _ in exited {}
    }
}

extension BuiltLf {
    func json<T: Decodable>(_ args: [String], cwd: URL? = nil, as type: T.Type) async throws -> T {
        try JSONDecoder().decode(type, from: Data(try await run(args, cwd: cwd).utf8))
    }

    /// `argv` under `script(1)`, which gives it a terminal.
    @MainActor
    func startTerminal(_ argv: [String], cwd: URL? = nil) throws -> TerminalRun {
        let output = FileManager.default.temporaryDirectory.appendingPathComponent("terminal-\(UUID().uuidString)")
        return try TerminalRun(process(["-q", "/dev/null"] + argv, cwd: cwd, executable: "/usr/bin/script"), output: output)
    }
}

@MainActor
func eventually(_ condition: @MainActor () -> Bool) async throws {
    let deadline = ContinuousClock.now + .seconds(3)
    while !condition() {
        guard ContinuousClock.now < deadline else {
            Issue.record("condition did not hold in time")
            throw CancellationError()
        }
        try await Task.sleep(for: .milliseconds(5))
    }
}

#endif
