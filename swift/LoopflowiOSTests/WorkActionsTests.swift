import Foundation
@testable import Loopflow
import LoopflowDesign
import UIKit
import SwiftUI
import ViewInspector
import XCTest
@testable import LoopflowiOS
@testable import LoopflowMobile

/// What the Work screen's menu offers for the row the Machines report, and the
/// operation each button sends.
@MainActor
final class WorkActionsTests: XCTestCase {
    private func until(_ condition: () async -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(10)
        while await !condition() {
            guard ContinuousClock.now < deadline else { return XCTFail("condition did not hold in time") }
            try await Task.sleep(for: .milliseconds(10))
        }
    }

    /// Opens `LOO-1`, taps `button` in its menu and answers what the Machine was sent.
    private func sent(by button: String, paused: Bool = false,
                      run: String? = nil, attended: Bool = false) async throws -> JSONValue {
        let server = try HeldServer(machineID: "HOME_\(UUID().uuidString.lowercased())", paused: paused, run: run,
                                    attended: attended)
        let feed = WorkFeed(client: server.client())
        let root = MobileDeckView(feed: feed, machineMenu: .fixture)
        try root.inspect().find(button: "Work").tap()
        defer { try? feed.forget() }
        await feed.start()
        try await until { feed.loaded }
        let row = try XCTUnwrap(feed.shown(in: WorkId(HeldServer.repository)).rows.first)
        root.deck.select(MobileWork(row))
        try root.inspect().find(WorkPanelsView.self).find(button: button).tap()
        try await until { await !server.commands.isEmpty }
        let commands = await server.commands
        return try XCTUnwrap(commands.first)
    }

    func testDiagnosticHoldSharesTouchesWithCopyAndActions() {
        let press = NoticeTouchHoldRecognizer()
        XCTAssertEqual(press.minimumPressDuration, 0)
        XCTAssertEqual(press.allowableMovement, .greatestFiniteMagnitude)
        XCTAssertFalse(press.cancelsTouchesInView)
        XCTAssertFalse(press.delaysTouchesBegan)
        XCTAssertFalse(press.delaysTouchesEnded)
        for other in [UILongPressGestureRecognizer(), UITapGestureRecognizer()] {
            XCTAssertEqual(press.delegate?.gestureRecognizer?(press, shouldRecognizeSimultaneouslyWith: other), true)
        }
    }

    func testDiagnosticHoldRestartsExpiryOnReleaseOrCancellation() {
        let center = NoticeCenter()
        for end in [UIGestureRecognizer.State.ended, .cancelled, .failed] {
            let notice = Notice("Reply couldn’t be sent", machine: "database is locked")
            center.post(notice)
            let posted = center.posted
            let hold = NoticeHold(notice: notice, center: center)
            hold.changed(.began)
            center.expire(posted)
            XCTAssertNotNil(center.event)
            hold.changed(end)
            XCTAssertEqual(center.posted, posted + 1)
            center.expire(posted)
            XCTAssertNotNil(center.event)
            center.expire(center.posted)
            XCTAssertNil(center.event)
        }
    }

    func testRefusedCompletionNamesUnticketedWorkOnWorkList() async throws {
        let cases = [
            ("unticketed", "Update the guide"),
            ("real-title", "Use noticeName for iPhone write failure Notices"),
            ("long-title", "Rewrite the pairing handshake so a second Mac reconnects cleanly"),
        ]
        let terracotta = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        for (name, title) in cases {
            let server = try HeldServer(machineID: "home_\(UUID().uuidString.lowercased())",
                                        leadingRepository: ("loopflow", [title]))
            await server.refuse("There are open children.")
            let feed = WorkFeed(client: server.client())
            defer { try? feed.forget() }
            await feed.start()
            try await until { feed.loaded }
            let row = try XCTUnwrap(feed.row(WorkId(HeldServer.task(5))))
            feed.complete(row)
            XCTAssertEqual(feed.notices.event?.text, "Completed \(title)")
            try await until { feed.notices.event?.text.contains("couldn't be") == true }
            XCTAssertEqual(feed.notices.event?.text, "\(title) couldn't be completed: There are open children.")
            XCTAssertNil(feed.notices.event?.machine)

            let root = MobileDeckView(feed: feed, machineMenu: .fixture)
            root.deck.homePage = .work
            for theme in [ThemeDefinition.dark, .light, terracotta] {
                try await capture(root.scene(theme), name: "notice-\(name)-\(theme.name)")
            }
        }
    }

    func testUnconfirmedCompletionShowsDiagnosticOnWorkList() async throws {
        let server = try HeldServer(machineID: "home_\(UUID().uuidString.lowercased())")
        let guidance = "Inspect the affected work before retrying."
        await server.refuse(guidance, code: "outcome_unknown", machine: "database is locked")
        let feed = WorkFeed(client: server.client())
        defer { try? feed.forget() }
        await feed.start()
        try await until { feed.loaded }
        let root = MobileDeckView(feed: feed, machineMenu: .fixture)
        root.deck.homePage = .work
        let row = try XCTUnwrap(feed.row(WorkId(HeldServer.task(2))))
        feed.complete(row)
        try await until { feed.notices.event?.machine != nil }
        XCTAssertEqual(feed.notices.event?.text, "LOO-2 may not have been completed. \(guidance)")
        XCTAssertEqual(feed.notices.event?.machine, "database is locked")
        let terracotta = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        for theme in [ThemeDefinition.dark, .light, terracotta] {
            try await capture(root.scene(theme), name: "notice-diagnostic-\(theme.name)")
        }
    }

    func testRepositoryOpensCompanionWithoutCompletionOrAbandon() async throws {
        let server = try HeldServer(machineID: "home_\(UUID().uuidString.lowercased())")
        let feed = WorkFeed(client: server.client())
        defer { try? feed.forget() }
        await feed.start()
        try await until { feed.loaded }
        let root = MobileDeckView(feed: feed, machineMenu: .fixture)
        let repository = try XCTUnwrap(feed.shown(in: nil).rows.first)
        root.deck.select(MobileWork(repository))
        XCTAssertEqual(root.deck.resting, .companion)
        let workspace = try root.inspect().find(WorkPanelsView.self)
        XCTAssertNoThrow(try workspace.find(button: "Copy Work ID"))
        XCTAssertThrowsError(try workspace.find(button: "Complete Work"))
        XCTAssertThrowsError(try workspace.find(button: "Abandon Work…"))
    }

    func testLinkLossReplacesRunControlsWithoutReloadingTheOpenWork() async throws {
        let server = try HeldServer(machineID: "home_\(UUID().uuidString.lowercased())", run: "running")
        let feed = WorkFeed(client: server.client())
        defer { try? feed.forget() }
        await feed.start()
        try await until { feed.loaded }
        let root = MobileDeckView(feed: feed, machineMenu: .fixture)
        let work = WorkId(HeldServer.task(1))
        let row = try XCTUnwrap(feed.row(work))
        root.deck.select(MobileWork(row))
        root.deck.mode = .brief
        root.deck.rest(on: .companion)
        let workspace = try root.inspect().find(WorkPanelsView.self).actualView()
        try await ViewHosting.host(workspace) {
            // Proof is only read once the brief has rendered.
            try await until { await server.requestCounts["work.proof"] == 1 }
            XCTAssertNoThrow(try workspace.inspect().find(button: "Pause"))
            feed.pendingChanges.linkLost()
            let unread = try XCTUnwrap(feed.row(work)?.unread)
            XCTAssertTrue(unread.hasPrefix("as of "))
            let refusal = try workspace.inspect().find(text: unread)
            XCTAssertEqual(try refusal.accessibilityIdentifier(), "task-actions-refusal")
            XCTAssertThrowsError(try workspace.inspect().find(button: "Pause"))
            XCTAssertThrowsError(try workspace.inspect().find(button: "Interrupt step"))
            XCTAssertThrowsError(try workspace.inspect().find(TaskStartFromMenu.self))

            root.deck.mode = .workflow
            try await until { await server.requestCounts["run.ls"] != nil }
            root.deck.mode = .brief
            try await until { await server.requestCounts["work.proof"] == 2 }
            let counts = await server.requestCounts
            XCTAssertEqual(counts["work.show"], 1)
            XCTAssertEqual(counts["run.show"], 1)
        }
    }

    func testUnconfirmedPauseUsesShortNameBeforeTicket() async throws {
        let server = try HeldServer(machineID: "home_\(UUID().uuidString.lowercased())", run: "running")
        try await server.setShortName("sync", on: 1)
        await server.refuse("Check the Run.", code: "outcome_unknown")
        let feed = WorkFeed(client: server.client())
        defer { try? feed.forget() }
        await feed.start()
        try await until { feed.loaded }
        let root = MobileDeckView(feed: feed, machineMenu: .fixture)
        let row = try XCTUnwrap(feed.row(WorkId(HeldServer.task(1))))
        root.deck.select(MobileWork(row))
        try root.inspect().find(WorkPanelsView.self).find(button: "Pause").tap()
        try await until { feed.notices.event != nil }
        XCTAssertEqual(feed.notices.event?.text, "sync may not have been paused. Check the Run.")
    }

    func testARunningRunIsPausedByItsID() async throws {
        let operation = try await sent(by: "Pause", run: "running")
        XCTAssertEqual(operation["kind"], .string("run.pause"))
        XCTAssertEqual(operation["run_id"], .string(HeldServer.run))
        XCTAssertEqual(operation["stop"], .bool(false))
    }

    func testInterruptingStopsTheRunningStep() async throws {
        let operation = try await sent(by: "Interrupt step", run: "running")
        XCTAssertEqual(operation["kind"], .string("run.pause"))
        XCTAssertEqual(operation["stop"], .bool(true))
    }

    func testAHeldTaskContinuesItsRun() async throws {
        let operation = try await sent(by: "Continue", paused: true)
        XCTAssertEqual(operation["kind"], .string("run.continue"))
        XCTAssertEqual(operation["work_id"], .string(HeldServer.task(1)))
        XCTAssertEqual(operation["from"], .null)
    }

    func testAnInterruptedRunOffersRun() async throws {
        let operation = try await sent(by: "Run", run: "interrupted")
        XCTAssertEqual(operation["kind"], .string("run.continue"))
    }

    func testTheMenuOffersAttendOrUnattendByTheRowsState() async throws {
        for (button, attended) in [("Attend", false), ("Unattend", true)] {
            let operation = try await sent(by: button, attended: attended)
            XCTAssertEqual(operation["kind"], .string("work.attend"))
            XCTAssertEqual(operation["work_id"], .string(HeldServer.task(1)))
            XCTAssertEqual(operation["attended"], .bool(!attended))
        }
    }
}
