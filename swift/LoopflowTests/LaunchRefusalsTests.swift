@testable import Loopflow
import Foundation
import LoopflowDesign
import Testing
import ViewInspector
@testable import LoopflowMac

func missingCheckout(on machine: String? = "away", repository: WorkId = WorkId("repo_app"),
                     revisions: Revisions? = nil) -> ServerError {
    ServerError(code: "not_found", failure: .sentence("Checkout missing at /work/app."), data: .object([
        "reason": .string("checkout_missing"), "machine_id": machine.map(JSONValue.string) ?? .null,
        "repository_id": .string(repository.rawValue),
    ]), revisions: revisions)
}

@MainActor
struct LaunchRefusalsTests {
    private let refusals = LaunchRefusals()
    private let work = WorkId("task_one")

    @Test func unreadableCheckoutKeepsTheOSDiagnosticSeparate() throws {
        let failure = FailureText.sentence("Check access to /work/app.", machine: "Permission denied (os error 13)")
        let error = ServerError(code: "not_found", failure: failure, data: missingCheckout().data)
        #expect(refusals.take(error, for: work))
        let view = try #require(callout(nil))
        #expect(try view.inspect().find(text: "Check access to /work/app.").attributes().font() == Typography.meta)
        #expect(try view.inspect().find(text: "Permission denied (os error 13)").attributes().font() == Typography.mono)
    }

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
        func report(_ checkout: PortfolioFixture.Checkout) throws -> MachineReport {
            let snapshot = try PortfolioFixture.checkouts(local: .current, peer: checkout)
            return try #require(snapshot.machines["away"])
        }
        let current = try report(.current)
        let repo = try #require(current.state?.repositories.first?.repositoryId)
        #expect(refusals.take(missingCheckout(repository: repo), for: work))
        #expect(callout(current) == nil)
        #expect(try callout(report(.temporary)) == nil)
        #expect(try callout(report(.unreadable)) != nil)
        #expect(try callout(report(.removed)) != nil)
        #expect(callout(current.cached) != nil)
        #expect(callout(nil) != nil)
    }

    @Test func missingCheckoutShowsCachedTimeAndOmitsLiveStatus() throws {
        let machines = try PortfolioFixture.checkouts(local: .current, peer: .checkoutMissing).machines
        let live = try #require(machines["away"])
        let repo = try #require(live.state?.repositories.first?.repositoryId)
        #expect(refusals.take(missingCheckout(repository: repo), for: work))
        func labels(_ report: MachineReport) throws -> [String] {
            let view = try #require(callout(report))
            return try view.inspect().findAll(ViewType.Text.self).map { try $0.string() }
        }
        let cached = live.cached
        #expect(try labels(cached).contains(cached.freshness))
        let liveLabels = try labels(live)
        #expect(!liveLabels.contains("live"))
        #expect(!liveLabels.contains(cached.freshness))
    }

    private func callout(_ report: MachineReport?) -> MissingCheckoutCallout? {
        MissingCheckoutCallout(for: work, refusals: refusals, report: { _ in report },
                               machineName: { _ in "Away" }) { _, _, _ in }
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
            throw ServerError(code: "invalid", failure: .sentence("Folder changed.", machine: "Permission denied"), data: .null)
        }
        #expect(!refusals.reconnecting)
        #expect(refusals.entries[work]?.failure == .sentence("Folder changed.", machine: "Permission denied"))
        let view = try #require(callout(machines["away"]))
        #expect(try view.inspect().find(text: "Folder changed.").attributes().font() == Typography.meta)
        #expect(try view.inspect().find(text: "Permission denied").attributes().font() == Typography.mono)
        #expect(refusals.entries[work]?.refusal == refusal)
        await refusals.reconnect(refusal, for: sibling, at: "/moved", report: { machines[$0] }) { _, _, _ in }
        #expect(Set(refusals.entries.keys) == [local, other, unknown])
    }
}
