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
    /// Opens `LOO-1`, taps `button` in its menu and answers what the Machine was sent.
    private func sent(by button: String, paused: Bool = false,
                      run: String? = nil) async throws -> JSONValue {
        let server = try HeldServer(machineID: "HOME_\(UUID().uuidString.lowercased())", paused: paused, run: run)
        let feed = WorkFeed(client: server.client())
        defer { try? feed.forget() }
        try await tap(button, in: feed)
        try await Self.until { await !server.commands.isEmpty }
        let commands = await server.commands
        return try XCTUnwrap(commands.first)
    }

    @discardableResult
    private func tap(_ button: String, in feed: WorkFeed) async throws -> MobileDeckView {
        let root = MobileDeckView(feed: feed, machineMenu: .fixture)
        try root.inspect().find(button: "Work").tap()
        await feed.start()
        try await Self.until { feed.loaded }
        let row = try XCTUnwrap(feed.row(WorkId(HeldServer.task(1))))
        root.deck.select(MobileWork(row))
        try root.inspect().find(WorkPanelsView.self).find(button: button).tap()
        return root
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

    func testNoticeHoldRestartsExpiryOnReleaseOrCancellation() throws {
        let center = NoticeCenter()
        for machine in [nil, "database is locked"] {
            for end in [UIGestureRecognizer.State.ended, .cancelled, .failed] {
                let notice = Notice("Reply couldn’t be sent", machine: machine)
                center.post(notice)
                let posted = center.posted
                let pill = NoticePill(notice: notice, center: center, palette: .light)
                let hold = try pill.inspect().find(ViewType.VStack.self).modifier(NoticeHold.self).actualView()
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
    private let diagnostic = "connection closed while waiting for the Machine to confirm the result of work.complete"

    private func themes() throws -> [ThemeDefinition] {
        [.dark, .light, try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })]
    }

    func testEndingDialogsAcrossThemes() async throws {
        let server = try HeldServer(machineID: "home_\(UUID().uuidString.lowercased())", openChildren: [1: 2])
        let feed = WorkFeed(client: server.client())
        defer { try? feed.forget() }
        await feed.start()
        try await Self.until { feed.loaded }
        let parent = try XCTUnwrap(feed.row(WorkId(HeldServer.task(2))))
        let leaf = try XCTUnwrap(feed.row(WorkId(HeldServer.task(1))))
        let pair = ["Publish release notes", "Update clients"]
        let many = pair + ["Check the migration", "Verify the build", "Update the guide", "Tag", "Publish"]

        for theme in try themes() {
            let root = MobileDeckView(feed: feed, machineMenu: .fixture)
            root.deck.select(MobileWork(parent))
            root.deck.mode = .brief
            root.deck.rest(on: .companion)
            try await withWindow(root.scene(theme), width: 390) { window in
                window.overrideUserInterfaceStyle = theme.colorScheme == .dark ? .dark : .light

                @MainActor func dialog(_ row: MobileWorkRow, _ ending: WorkEnding, _ name: String) async throws {
                    feed.end(row, ending)
                    try await Self.until {
                        guard let sheet = window.rootViewController?.presentedViewController else { return false }
                        return sheet.transitionCoordinator == nil
                    }
                    let question = try XCTUnwrap(feed.asking)
                    let dialog = try XCTUnwrap(window.rootViewController?.presentedViewController as? UIAlertController)
                    XCTAssertEqual(dialog.title, question.title)
                    XCTAssertEqual(dialog.message, question.message)
                    let actions = dialog.actions.filter { $0.style != .cancel }
                    if let children = question.children {
                        let finish = children.allMerged ? "Finish Children" : "Abandon Children"
                        XCTAssertEqual(Set(actions.compactMap(\.title)), [children.moveTitle, finish])
                        if name == "many" {
                            XCTAssertTrue(question.message.contains("and 2 more"))
                            XCTAssertFalse(question.message.contains("Tag"))
                        }
                    } else {
                        XCTAssertEqual(actions.map(\.title), ["Abandon Work"])
                    }
                    for action in actions {
                        let destructive = ending == .abandon || action.title == "Abandon Children"
                        XCTAssertEqual(action.style, destructive ? .destructive : .default)
                    }
                    try await capture(window, name: "ending-\(name)-\(theme.name)")
                    feed.asking = nil
                    try await Self.until { window.rootViewController?.presentedViewController == nil }
                }

                for ending in [WorkEnding.complete, .abandon] {
                    try await server.preview(pair)
                    try await dialog(parent, ending, ending.rawValue)
                    try await server.preview(pair, merged: true, destination: "Release")
                    try await dialog(parent, ending, "\(ending.rawValue)-merged")
                }
                try await server.preview(many, grandchild: true)
                try await dialog(parent, .abandon, "many")
                root.deck.select(MobileWork(leaf))
                root.deck.rest(on: .companion)
                try await dialog(leaf, .abandon, "leaf")
            }
        }
    }

    func testNoticeViewAnchorsToItsEdgeOnPhone() throws {
        let phone = CGSize(width: 390, height: 844)
        let horizontalPadding = 2 * Spacing.md
        let available = CGSize(width: phone.width - horizontalPadding, height: phone.height)
        let message = "\(longTitle) couldn't be completed: There are open children."
        for notice in [Notice("Saved"), Notice(message), Notice(message, machine: diagnostic)] {
            let center = NoticeCenter()
            center.post(notice)
            let pill = NoticePill(notice: notice, center: center, palette: .light)
            let content = UIHostingController(rootView: pill.dynamicTypeSize(.large)).sizeThatFits(in: available)

            func check(_ view: NoticeView, inset: CGFloat, y: CGFloat) throws {
                let overlay = view.scene(.light).dynamicTypeSize(.large)
                let host = UIHostingController(rootView: overlay)
                let size = host.sizeThatFits(in: phone)
                XCTAssertEqual(size.width, content.width + horizontalPadding, accuracy: 0.5)
                XCTAssertLessThanOrEqual(size.width, phone.width)
                let minimum = host.sizeThatFits(in: CGSize(width: phone.width, height: 0))
                XCTAssertEqual(minimum.height, content.height + inset, accuracy: 0.5)

                let rows = try opaqueRows(in: overlay.frame(width: phone.width, height: phone.height))
                XCTAssertEqual(CGFloat(rows.lowerBound), y, accuracy: 1)
                XCTAssertEqual(CGFloat(rows.count), content.height, accuracy: 1)
            }

            try check(NoticeView(center: center, edge: .top), inset: Spacing.md, y: Spacing.md)
            try check(NoticeView(center: center), inset: Spacing.xl, y: phone.height - Spacing.xl - content.height)
        }
    }

    // Sample the center column at 1× to exclude rounded corners and the translucent shadow.
    private func opaqueRows(in view: some View) throws -> ClosedRange<Int> {
        let image = try XCTUnwrap(ImageRenderer(content: view).cgImage)
        let alphaOnly = CGBitmapInfo(rawValue: CGImageAlphaInfo.alphaOnly.rawValue)
        let column = try XCTUnwrap(CGContext(data: nil, width: 1, height: image.height, bitsPerComponent: 8,
                                             bytesPerRow: 1, space: nil, bitmapInfo: alphaOnly))
        column.draw(image, in: CGRect(x: -image.width / 2, y: 0, width: image.width, height: image.height))
        let alpha = Data(bytes: try XCTUnwrap(column.data), count: image.height)
        let first = try XCTUnwrap(alpha.firstIndex(of: 255))
        let last = try XCTUnwrap(alpha.lastIndex(of: 255))
        return first...last
    }

    func testFailedCompletionInWaitingListAndDetail() async throws {
        let machine = "home_\(UUID().uuidString.lowercased())"
        let server = try HeldServer(machineID: machine)
        let sentence = "PR #1980 was closed without merging; publish again or abandon the Task"
        await server.failCompletion(on: 2, sentence: sentence)
        let client = server.client()
        let feed = WorkFeed(client: client)
        defer { try? feed.forget() }
        await feed.start()
        let watch = Task { await feed.ready.follow(client) }
        defer { watch.cancel() }
        try await Self.until { feed.loaded && feed.ready.loaded }
        let id = WorkId(HeldServer.task(2))
        feed.filter = .waiting
        XCTAssertEqual(feed.shown(in: nil).rows.map(\.id), [id])
        XCTAssertEqual(feed.tree?.parentRollup(WorkId(HeldServer.repository))?.waiting, 1)
        let row = try XCTUnwrap(feed.row(id))
        let work = try XCTUnwrap(feed.ready.reports[machine]?.state?.works.first)
        let waiting = MobileReadyView(feed: feed, visible: true, retry: {}, open: { _ in }, openDeepLink: { _ in })
        let detail = waiting.detail(.init(machine: machine, title: row.title, work: work))
        XCTAssertNoThrow(try waiting.inspect().find(text: sentence))
        XCTAssertNoThrow(try detail.inspect().find(text: sentence))
        for theme in try themes() {
            try await capture(waiting.scene(theme), name: "completion-list-\(theme.name)")
            try await capture(NavigationStack { detail }.scene(theme), name: "completion-detail-\(theme.name)")
        }
    }

    func testSheetNoticesInsetAcrossThemes() async throws {
        let server = try HeldServer(machineID: "home_\(UUID().uuidString.lowercased())", run: "waiting")
        let feed = WorkFeed(client: server.client())
        defer { try? feed.forget() }
        await feed.start()
        try await Self.until { feed.loaded }
        let row = try XCTUnwrap(feed.row(WorkId(HeldServer.task(1))))
        let panels = MobileDeckView(feed: feed, machineMenu: .fixture)
        panels.deck.select(MobileWork(row))
        let workspace = try panels.inspect().find(WorkPanelsView.self).actualView()
        let notice = Notice("\(longTitle) may not have been completed. Check the Work before retrying.",
                            machine: diagnostic)
        for theme in try themes() {
            feed.notices.post(notice)
            try await capture(panels.scene(theme), name: "notice-panel-\(theme.name)")
            feed.notices.dismiss()
        }
        workspace.sheet.present(.headlessSessions)

        let home = MobileDeckView(feed: feed, machineMenu: .fixture)
        let waiting = try home.inspect().find(MobileReadyView.self).actualView()
        let placement = try XCTUnwrap(row.placements.first)
        let entry = MobileReadyView.Entry(machine: placement.machine, title: row.title, work: placement.execution)
        let detail = home.sheet(item: .constant(entry), content: waiting.detailSheet)

        func postNotice(in window: UIWindow) async throws {
            try await Self.until {
                guard let sheet = window.rootViewController?.presentedViewController else { return false }
                return sheet.transitionCoordinator == nil && feed.ready.readyTarget(for: row.id) != nil
            }
            feed.notices.post(notice)
        }

        for theme in try themes() {
            try await capture(panels.scene(theme), name: "notice-sheet-\(theme.name)", interact: postNotice)
            feed.notices.dismiss()
            try await capture(detail.scene(theme), name: "notice-ready-sheet-\(theme.name)", interact: postNotice)
            feed.notices.dismiss()
        }
    }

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
            "long-diagnostic", title: longTitle, code: "outcome_unknown", reason: guidance, machine: diagnostic)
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
        try await Self.until { feed.loaded }
        let row = try XCTUnwrap(feed.row(WorkId(HeldServer.task(title == nil ? 2 : 5))))
        feed.end(row, .complete)
        let completed = try XCTUnwrap(feed.notices.event)
        XCTAssertEqual(completed.text, "Completed \(title ?? "LOO-2")")
        try await Self.until { feed.notices.event?.id != completed.id }
        let failure = try XCTUnwrap(feed.notices.event)
        XCTAssertEqual(failure.machine, machine)

        let root = MobileDeckView(feed: feed, machineMenu: .fixture)
        root.deck.homePage = .work
        for theme in try themes() {
            try await capture(root.scene(theme), name: "notice-\(name)-\(theme.name)")
        }
        return failure.text
    }

    func testRepositoryOpensCompanionWithoutCompletionOrAbandon() async throws {
        let server = try HeldServer(machineID: "home_\(UUID().uuidString.lowercased())")
        let feed = WorkFeed(client: server.client())
        defer { try? feed.forget() }
        await feed.start()
        try await Self.until { feed.loaded }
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
        try await Self.until { feed.loaded }
        let root = MobileDeckView(feed: feed, machineMenu: .fixture)
        let work = WorkId(HeldServer.task(1))
        let row = try XCTUnwrap(feed.row(work))
        root.deck.select(MobileWork(row))
        root.deck.mode = .brief
        root.deck.rest(on: .companion)
        let workspace = try root.inspect().find(WorkPanelsView.self).actualView()
        try await ViewHosting.host(workspace) {
            // Proof is only read once the brief has rendered.
            try await Self.until { await server.requestCounts["work.proof"] == 1 }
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
            try await Self.until { await server.requestCounts["run.ls"] != nil }
            root.deck.mode = .brief
            try await Self.until { await server.requestCounts["work.proof"] == 2 }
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
        try await Self.until { feed.notices.event != nil }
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

    func testAttendLeavesMachineSelectionToTheServer() async throws {
        let operation = try await sent(by: "Attend")
        XCTAssertEqual(operation["kind"], .string("work.attend"))
        XCTAssertEqual(operation["work_id"], .string(HeldServer.task(1)))
        XCTAssertEqual(operation["attended"], .bool(true))
        XCTAssertEqual(operation["machine"], .null)
    }

    func testUnattendTargetsOnlyHoldersAndDisablesAttendanceWhilePending() async throws {
        let paired = "home_\(UUID().uuidString.lowercased())"
        for targets in [[paired], ["mini"], [paired, "mini"]] {
            let server = try HeldServer(machineID: paired, attended: targets.contains(paired))
            await server.setPeerOnline(true, attended: targets.contains("mini"))
            let feed = WorkFeed(client: server.client())
            defer { try? feed.forget() }
            let root = try await tap("Unattend", in: feed)
            try await Self.until { await server.commands.count >= targets.count }
            let commands = await server.commands
            XCTAssertEqual(commands.count, targets.count)
            XCTAssertEqual(Set(commands.map { $0["machine"] }), Set(targets.map(JSONValue.string)))
            for command in commands {
                XCTAssertEqual(command["kind"], .string("work.attend"))
                XCTAssertEqual(command["work_id"], .string(HeldServer.task(1)))
                XCTAssertEqual(command["attended"], .bool(false))
            }
            let menu = try root.inspect().find(WorkPanelsView.self)
            XCTAssertTrue(try menu.find(button: "Attend").isDisabled())
            if targets == ["mini"] {
                try await server.confirmPeerUnattend()
                let work = WorkId(HeldServer.task(1))
                try await Self.until { !feed.pendingChanges.hasPendingAttendance(for: work) }
                XCTAssertEqual(feed.row(work)?.holders, [])
                XCTAssertFalse(try root.inspect().find(WorkPanelsView.self).find(button: "Attend").isDisabled())
            }
        }
    }

    func testRefusedUnattendNamesThePeerAndOffersRetryAcrossThemes() async throws {
        let server = try HeldServer(machineID: "home_\(UUID().uuidString.lowercased())")
        await server.setPeerOnline(true, attended: true)
        await server.refuse("Machine offline.", code: "unavailable")
        let feed = WorkFeed(client: server.client())
        defer { try? feed.forget() }
        let root = try await tap("Unattend", in: feed)
        try await Self.until { feed.notices.event != nil }
        let notice = try XCTUnwrap(feed.notices.event)
        XCTAssertEqual(notice.text, "LOO-1 couldn't be left unattended on Mini: Machine offline.")
        XCTAssertFalse(try root.inspect().find(WorkPanelsView.self).find(button: "Unattend").isDisabled())
        for theme in try themes() {
            feed.notices.post(notice)
            try await capture(root.scene(theme), name: "notice-unattend-\(theme.name)")
        }
    }
}
