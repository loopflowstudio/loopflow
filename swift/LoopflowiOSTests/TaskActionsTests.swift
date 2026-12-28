import Foundation
import Loopflow
import SwiftUI
import ViewInspector
import XCTest
@testable import LoopflowiOS
@testable import LoopflowMobile

/// What the Task screen's menu offers for the row the Machines report, and the
/// operation each button sends.
@MainActor
final class TaskActionsTests: XCTestCase {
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
        let feed = TaskFeed(client: server.client())
        let root = MobileDeckView(feed: feed, machineMenu: .fixture)
        try root.inspect().find(button: "Work").tap()
        defer { try? feed.forget() }
        await feed.start()
        try await until { feed.loaded }
        let row = try XCTUnwrap(feed.shown(in: WorkId(HeldServer.repository)).rows.first)
        root.deck.select(MobileTask(row))
        try root.inspect().find(TaskWorkspaceView.self).find(button: button).tap()
        try await until { await !server.commands.isEmpty }
        let commands = await server.commands
        return try XCTUnwrap(commands.first)
    }

    func testRepositoryOpensCompanionWithoutCompletionOrAbandon() async throws {
        let server = try HeldServer(machineID: "home_\(UUID().uuidString.lowercased())")
        let feed = TaskFeed(client: server.client())
        defer { try? feed.forget() }
        await feed.start()
        try await until { feed.loaded }
        let root = MobileDeckView(feed: feed, machineMenu: .fixture)
        let repository = try XCTUnwrap(feed.shown(in: nil).rows.first)
        root.deck.select(MobileTask(repository))
        XCTAssertEqual(root.deck.resting, .companion)
        let workspace = try root.inspect().find(TaskWorkspaceView.self)
        XCTAssertNoThrow(try workspace.find(button: "Copy Work ID"))
        XCTAssertThrowsError(try workspace.find(button: "Complete Work"))
        XCTAssertThrowsError(try workspace.find(button: "Abandon Work…"))
    }

    func testLinkLossReplacesRunControlsWithoutReloadingTheOpenWork() async throws {
        let server = try HeldServer(machineID: "home_\(UUID().uuidString.lowercased())", run: "running")
        let feed = TaskFeed(client: server.client())
        defer { try? feed.forget() }
        await feed.start()
        try await until { feed.loaded }
        let root = MobileDeckView(feed: feed, machineMenu: .fixture)
        let work = WorkId(HeldServer.task(1))
        let row = try XCTUnwrap(feed.row(work))
        root.deck.select(MobileTask(row))
        root.deck.mode = .brief
        root.deck.rest(on: .companion)
        let workspace = try root.inspect().find(TaskWorkspaceView.self).actualView()
        try await ViewHosting.host(workspace) {
            // Proof is only read once the brief has rendered.
            try await until { await server.requests.contains("work.proof") }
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
            try await until { await server.requests.contains("run.ls") }
            root.deck.mode = .brief
            try await until { await server.requests.filter { $0 == "work.proof" }.count == 2 }
            let requests = await server.requests
            XCTAssertEqual(requests.filter { $0 == "work.show" }.count, 1)
            XCTAssertEqual(requests.filter { $0 == "run.show" }.count, 1)
        }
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
