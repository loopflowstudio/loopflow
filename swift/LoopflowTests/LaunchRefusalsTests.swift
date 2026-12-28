import Loopflow
import Testing
@testable import LoopflowMac

func missingCheckout(on machine: String? = "away", repository: WorkId = WorkId("repo_app"),
                     revisions: Revisions? = nil) -> ServerError {
    ServerError(code: "not_found", message: "Checkout missing at /work/app.", data: .object([
        "reason": .string("checkout_missing"), "machine_id": machine.map(JSONValue.string) ?? .null,
        "repository_id": .string(repository.rawValue),
    ]), revisions: revisions)
}

@MainActor
struct LaunchRefusalsTests {
    private let refusals = LaunchRefusals()
    private let work = WorkId("task_one")

    @Test(arguments: [[], ["/moved"], ["/first", "/moved"]])
    func onlyLiveMatchesOnTheRefusingMachineCanReconnect(_ paths: [String]) async throws {
        let snapshot = try PortfolioFixture.checkouts(local: .current, peer: .checkoutMissing, foundAt: paths)
        let machines = snapshot.machines
        let repo = try #require(machines["away"]?.state?.repositories.first?.repositoryId)
        let error = missingCheckout(repository: repo)
        #expect(refusals.take(error, for: work))
        #expect(refusals.active(for: work, in: machines) == error.checkoutRefusal)
        var calls = 0
        func move(_ repository: WorkId, _ path: String, _ machine: String) {
            calls += 1
            #expect(repository == repo && path == "/moved" && machine == "away")
        }
        var cached = machines
        cached["away"]?.stateReach = .cached(at: nil)
        #expect(await !refusals.reconnect(work, at: "/moved", in: cached, relocate: move))
        #expect(await !refusals.reconnect(work, at: "/stale", in: machines, relocate: move))
        #expect(calls == 0)
        let repaired = await refusals.reconnect(work, at: "/moved", in: machines, relocate: move)
        #expect(repaired == !paths.isEmpty)
        #expect(calls == (paths.isEmpty ? 0 : 1))
    }

    @Test func onlyALiveCurrentRegistrationHidesTheRefusal() throws {
        var machines = try PortfolioFixture.checkouts(local: .notSelected, peer: .current).machines
        let repo = try #require(machines["away"]?.state?.repositories.first?.repositoryId)
        #expect(refusals.take(missingCheckout(repository: repo), for: work))
        #expect(refusals.active(for: work, in: machines) == nil)
        machines["away"]?.stateReach = .cached(at: nil)
        #expect(refusals.active(for: work, in: machines) != nil)
        machines["away"] = machines["desk"]
        #expect(refusals.active(for: work, in: machines) != nil)
        #expect(refusals.active(for: work, in: [:]) != nil)
        refusals.dismiss(work)
        #expect(refusals.active(for: work, in: machines) == nil)
    }

    @Test func failedMoveKeepsGuidanceAndRetryClearsOnlyTheSameRegistration() async throws {
        let machines = try PortfolioFixture.checkouts(local: .checkoutMissing, peer: .checkoutMissing,
                                                       foundAt: ["/moved"]).machines
        let repo = try #require(machines["away"]?.state?.repositories.first?.repositoryId)
        let sibling = WorkId("task_two")
        let local = WorkId("task_local")
        let other = WorkId("task_other")
        let unknown = WorkId("task_legacy")
        let error = missingCheckout(repository: repo)
        #expect(refusals.take(error, for: work))
        #expect(refusals.take(error, for: sibling))
        #expect(refusals.take(missingCheckout(on: "desk", repository: repo), for: local))
        #expect(refusals.take(missingCheckout(repository: WorkId("repo_other")), for: other))
        #expect(refusals.take(missingCheckout(on: nil, repository: repo), for: unknown))
        let guessed = await refusals.reconnect(unknown, at: "/moved", in: machines) { _, _, _ in
            Issue.record("Missing Machine ID can't authorize a move")
        }
        #expect(!guessed)
        let failed = await refusals.reconnect(work, at: "/moved", in: machines) { _, _, _ in
            #expect(refusals.reconnecting)
            throw ServerError(code: "invalid", message: "Folder changed.", data: .null)
        }
        #expect(!failed && !refusals.reconnecting)
        #expect(refusals.failure(for: work) == "Folder changed.")
        #expect(refusals.active(for: work, in: machines) == error.checkoutRefusal)
        let repaired = await refusals.reconnect(sibling, at: "/moved", in: machines) { _, _, _ in }
        #expect(repaired)
        #expect(refusals.failure(for: work) == nil)
        #expect(refusals.active(for: work, in: machines) == nil)
        #expect(refusals.active(for: sibling, in: machines) == nil)
        for untouched in [local, other, unknown] {
            #expect(refusals.active(for: untouched, in: machines) != nil)
        }
    }
}
