@testable import Loopflow
import Foundation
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

    @Test func staleButtonsCannotMoveAnotherCheckout() async throws {
        let machines = try PortfolioFixture.checkouts(local: .checkoutMissing, peer: .checkoutMissing,
                                                       foundAt: ["/moved"]).machines
        let repo = try #require(machines["away"]?.state?.repositories.first?.repositoryId)
        let error = missingCheckout(repository: repo)
        let refusal = try #require(error.checkoutRefusal)
        #expect(refusals.take(error, for: work))
        func unexpectedMove(_: WorkId, _: String, _: String) { Issue.record("Stale checkout moved") }
        await refusals.reconnect(refusal, for: work, at: "/moved", report: { machines[$0]?.cached }, relocate: unexpectedMove)
        await refusals.reconnect(refusal, for: work, at: "/old", report: { machines[$0] }, relocate: unexpectedMove)
        #expect(refusals.take(missingCheckout(on: "desk", repository: repo), for: work))
        await refusals.reconnect(refusal, for: work, at: "/moved", report: { machines[$0] }, relocate: unexpectedMove)
    }

    @Test func onlyALiveLaunchableRegistrationHidesTheRefusal() throws {
        let machines = try PortfolioFixture.checkouts(local: .notSelected, peer: .current).machines
        let repo = try #require(machines["away"]?.state?.repositories.first?.repositoryId)
        #expect(refusals.take(missingCheckout(repository: repo), for: work))
        func callout(_ report: MachineReport?) -> MissingCheckoutCallout? {
            MissingCheckoutCallout(for: work, refusals: refusals, report: { _ in report }) { _, _, _ in }
        }
        #expect(callout(machines["away"]) == nil)
        #expect(callout(machines["away"]?.cached) != nil)
        #expect(callout(machines["desk"]) != nil)
        #expect(callout(nil) != nil)
        let temporary = try PortfolioFixture.checkouts(local: .notSelected, peer: .temporary)
        #expect(callout(temporary.machines["away"]) == nil)
    }

    @Test func unreadableCurrentCheckoutKeepsTheRefusalVisible() throws {
        var fields = try loadFixture("contract_machine_state.json")
        var rows = try #require(fields["repositories"] as? [[String: Any]])
        rows[0]["launchable"] = false
        rows[0]["sentence"] = "Checkout unreadable at /src/app."
        fields["repositories"] = rows
        let state = try JSONDecoder().decode(MachineState.self, from: JSONSerialization.data(withJSONObject: fields))
        var report = MachineReport(label: "Away", state: state)
        report.stateReach = .live
        #expect(refusals.take(missingCheckout(repository: state.repositories[0].repositoryId), for: work))
        let callout = MissingCheckoutCallout(for: work, refusals: refusals, report: { _ in report }) { _, _, _ in }
        #expect(callout != nil)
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
        let legacy = try #require(refusals.entries[unknown]?.refusal)
        await refusals.reconnect(legacy, for: unknown, at: "/moved", report: { machines[$0] }) { _, _, _ in
            Issue.record("Missing Machine ID can't authorize a move")
        }
        let refusal = try #require(error.checkoutRefusal)
        await refusals.reconnect(refusal, for: work, at: "/moved", report: { machines[$0] }) { _, _, _ in
            #expect(refusals.reconnecting)
            throw ServerError(code: "invalid", message: "Folder changed.", data: .null)
        }
        #expect(!refusals.reconnecting)
        #expect(refusals.entries[work]?.failure == "Folder changed.")
        #expect(refusals.entries[work]?.refusal == refusal)
        await refusals.reconnect(refusal, for: sibling, at: "/moved", report: { machines[$0] }) { _, _, _ in }
        #expect(Set(refusals.entries.keys) == [local, other, unknown])
    }
}
