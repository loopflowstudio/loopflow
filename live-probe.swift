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
        defer { try? feed.forget() }
        try await tap(button, in: feed)
        try await until { await !server.commands.isEmpty }
        let commands = await server.commands
        return try XCTUnwrap(commands.first)
    }

    private func tap(_ button: String, in feed: WorkFeed) async throws {
        let root = MobileDeckView(feed: feed, machineMenu: .fixture)
        try root.inspect().find(button: "Work").tap()
        await feed.start()
        try await until { feed.loaded }
        let row = try XCTUnwrap(feed.row(WorkId(HeldServer.task(1))))
        root.deck.select(MobileWork(row))
        try root.inspect().find(WorkPanelsView.self).find(button: button).tap()
    }

    func testNoticeBodyFitsThreeLinesWithOrWithoutDiagnostic() {
        let size = CGSize(width: 366, height: UIView.layoutFittingExpandedSize.height)
        for machine in [nil, "one\ntwo\nthree"] {
            func height(_ text: String) -> CGFloat {
                let notice = Notice(text, machine: machine)
                let pill = NoticePill(notice: notice, center: NoticeCenter(), palette: .light)
                    .dynamicTypeSize(.large)
                return UIHostingController(rootView: pill).sizeThatFits(in: size).height
            }
            let three = height("a\nb\nc")
            XCTAssertLessThan(height("a\nb"), three)
            XCTAssertEqual(height("a\nb\nc\nd"), three)
        }
    }

    func testLivePlainNotice() async throws {
        let center = NoticeCenter()
        let notice = Notice("Rewrite the pairing handshake so a second Mac reconnects cleanly couldn't be completed: There are open children.")
        center.post(notice)
        let posted = center.posted
        try await withWindow(NoticePill(notice: notice, center: center, palette: .light), width: 390) { window in
            let press = NoticeTouchHoldRecognizer()
            window.addGestureRecognizer(press)
            let point = window.convert(CGPoint(x: window.bounds.midX, y: window.bounds.midY), to: window.screen.coordinateSpace)
            print("BEGIN-NOTICE-TOUCH", Int(point.x), Int(point.y))
            try await Self.until(for: .seconds(45)) { press.state == .began || press.state == .changed }
            print("NOTICE-RESULT press", press.location(in: window), center.posted)
            try await Task.sleep(for: .seconds(6.25))
            center.expire(posted)
            print("NOTICE-RESULT held", center.event != nil, center.posted, press.state.rawValue)
            XCTAssertEqual(center.event?.id, notice.id)
            XCTAssertEqual(center.posted, posted)
            try await until { center.posted == posted + 1 }
            center.expire(posted)
            XCTAssertEqual(center.event?.id, notice.id)
            center.expire(center.posted)
            XCTAssertNil(center.event)
        }
    }

    func testPlainNoticeRecognizesTouchDown() async throws {
        let center = NoticeCenter()
        let notice = Notice("Release checklist couldn't be completed: There are open children.")
        center.post(notice)
        try await withWindow(NoticePill(notice: notice, center: center, palette: .light), width: 390) { window in
            let point = CGPoint(x: window.bounds.midX, y: window.bounds.midY)
            print("hit test", window.hitTest(point, with: nil) as Any)
            func dumpViews(_ view: UIView) {
                print("mounted", type(of: view), view.gestureRecognizers?.map { String(describing: type(of: $0)) } ?? [])
                for child in view.subviews { dumpViews(child) }
            }
            dumpViews(window)
            XCTAssertNotNil(window.firstView(UIView.self) { view in
                view.gestureRecognizers?.contains { $0 is NoticeTouchHoldRecognizer } == true
            })
        }
    }

    func testNoticeHoldSharesTouchesWithCopyAndActions() {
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

    func testNoticeHoldRestartsExpiryOnReleaseOrCancellation() {
        let center = NoticeCenter()
        for machine in [nil, "database is locked"] {
            for end in [UIGestureRecognizer.State.ended, .cancelled, .failed] {
                let notice = Notice("Reply couldn’t be sent", machine: machine)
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
    }

    private let longTitle = "Rewrite the pairing handshake so a second Mac reconnects cleanly"

    func testRefusedCompletionNamesUnticketedWorkOnWorkList() async throws {
        let reason = "There are open children."
        let cases = [
            ("unticketed", "Update the guide"),
            ("real-title", "Use noticeName for iPhone write failure Notices"),
            ("long-title", longTitle),
        ]
        for (name, title) in cases {
            let text = try await completionFailure(name, title: title, code: "conflict", reason: reason)
            XCTAssertEqual(text, "\(title) couldn't be completed: \(reason)")
        }
    }

    func testUnconfirmedCompletionShowsDiagnosticOnWorkList() async throws {
        let guidance = "Inspect the affected work before retrying."
        let short = try await completionFailure("diagnostic", code: "outcome_unknown", reason: guidance,
                                                machine: "database is locked")
        XCTAssertEqual(short, "LOO-2 may not have been completed. \(guidance)")

        let long = try await completionFailure(
            "long-diagnostic", title: longTitle, code: "outcome_unknown", reason: guidance,
            machine: "connection closed while waiting for the Machine to confirm the result of work.complete")
        XCTAssertEqual(long, "\(longTitle) may not have been completed. \(guidance)")
    }

    private func completionFailure(_ name: String, title: String? = nil, code: String, reason: String,
                                   machine: String? = nil) async throws -> String {
        let server = try HeldServer(machineID: "home_\(UUID().uuidString.lowercased())",
                                    leadingRepository: title.map { ("loopflow", [$0]) })
        await server.refuse(reason, code: code, machine: machine)
        let feed = WorkFeed(client: server.client())
        defer { try? feed.forget() }
        await feed.start()
        try await until { feed.loaded }
        let row = try XCTUnwrap(feed.row(WorkId(HeldServer.task(title == nil ? 2 : 5))))
        feed.complete(row)
        let completed = try XCTUnwrap(feed.notices.event)
        XCTAssertEqual(completed.text, "Completed \(title ?? "LOO-2")")
        try await until { feed.notices.event?.id != completed.id }
        let failure = try XCTUnwrap(feed.notices.event)
        XCTAssertEqual(failure.machine, machine)

        let root = MobileDeckView(feed: feed, machineMenu: .fixture)
        root.deck.homePage = .work
        let terracotta = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        for theme in [ThemeDefinition.dark, .light, terracotta] {
            try await capture(root.scene(theme), name: "notice-\(name)-\(theme.name)")
        }
        return failure.text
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
        try await tap("Pause", in: feed)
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
