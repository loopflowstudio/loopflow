import LoopflowDesign
import Foundation
import Loopflow
import SwiftUI
import UIKit
import ViewInspector
import XCTest
@testable import LoopflowiOS
@testable import LoopflowMobile

@MainActor
final class MobileTaskCreationTests: XCTestCase {
    private let support = URL.temporaryDirectory.appending(component: UUID().uuidString)
    private var root: URL { support.appending(path: "Loopflow") }
    private var draftURL: URL { root.appending(path: "new-work.json") }
    private let notices = NoticeCenter()
    private let changes = PendingChanges(send: { _, _ in nil })

    override func tearDown() async throws {
        try? FileManager.default.removeItem(at: support)
    }

    private func submissions(_ client: CreationClient) -> MobileSubmissions {
        MobileSubmissions(client: client, changes: changes, notices: notices, support: support) { client.refreshes += 1 }
    }

    func testSheetKeepsUnsavedInstructionsUntilStorageRecovers() async throws {
        let client = CreationClient()
        let model = client.creation(submissions(client))
        XCTAssertFalse(model.hasUnsavedChanges)
        model.editText("Keep this unsaved idea on screen")
        XCTAssertTrue(model.hasUnsavedChanges, "Protect edits before the autosave runs")
        try FileManager.default.createDirectory(at: draftURL, withIntermediateDirectories: true)
        XCTAssertFalse(model.saveDraft())
        let view = Color.clear.sheet(isPresented: .constant(true)) {
            MobileNewTaskView(model: model, onFinish: { _ in XCTFail("No Task was requested") })
        }
        try await capture(view, name: "new-task-storage-recovery") { [self] window in
            let clock = ContinuousClock()
            let presentedDeadline = clock.now + .seconds(3)
            while window.rootViewController?.presentedViewController == nil && clock.now < presentedDeadline {
                try await Task.sleep(for: .milliseconds(10))
            }
            let sheet = try XCTUnwrap(window.rootViewController?.presentedViewController)
            let protectedDeadline = clock.now + .seconds(3)
            while !sheet.isModalInPresentation && clock.now < protectedDeadline {
                try await Task.sleep(for: .milliseconds(10))
            }
            XCTAssertTrue(sheet.isModalInPresentation, "A swipe must not discard instructions that failed to save")
            try FileManager.default.removeItem(at: draftURL)
            XCTAssertTrue(model.saveDraft())
            let savedDeadline = clock.now + .seconds(3)
            while sheet.isModalInPresentation && clock.now < savedDeadline {
                try await Task.sleep(for: .milliseconds(10))
            }
            XCTAssertFalse(sheet.isModalInPresentation, "Saving restores ordinary sheet dismissal")
            let restored = client.creation(submissions(client))
            XCTAssertEqual(restored.draft.text, "Keep this unsaved idea on screen")
            XCTAssertFalse(restored.hasUnsavedChanges)
            XCTAssertTrue(client.requests.isEmpty)
        }
    }

    func testScopeDefaultsOnlyAFreshDraftWithAnAvailableCheckout() async throws {
        let client = CreationClient()
        let pending = submissions(client)
        let missing = client.creation(pending, defaultRepository: .archive)
        XCTAssertEqual(missing.destinations?.selected?.id, .first)
        let fresh = client.creation(pending, defaultRepository: .second)
        XCTAssertEqual(fresh.destinations?.selected?.id, .second)
        XCTAssertFalse(fresh.hasUnsavedChanges)
        fresh.editText("Keep my destination")
        XCTAssertTrue(fresh.saveDraft())
        let restored = client.creation(pending, defaultRepository: .first)
        XCTAssertEqual(restored.draft.repository, .second)
        let retry = client.creation(pending, retrying: client.request(), defaultRepository: .second)
        XCTAssertEqual(retry.draft.repository, .first)
    }

    func testRepositoryRefreshAndSelectionPreserveInstructionsAndSavedDestination() async throws {
        let client = CreationClient()
        client.repositories = []
        let model = client.creation(submissions(client))
        model.editText("Keep this idea while I connect a repository")
        XCTAssertEqual(model.destinations?.canCreate, false)

        client.repositories = [MobileRepository(.first, path: "/work/first"),
                               MobileRepository(.archive, path: "/archive/first"),
                               MobileRepository(.offline, path: "/offline/first", refusal: "Repository is unavailable")]
        let picker = MobileRepositoryPicker(model: model)
        let unavailable = try picker.inspect().find(text: "Repository is unavailable")
        XCTAssertThrowsError(try unavailable.find(ViewType.Button.self, relation: .parent))
        try picker.inspect().find(text: "/archive/first").find(ViewType.Button.self, relation: .parent).tap()
        let saved = client.creation(submissions(client)).draft
        XCTAssertEqual(saved.repository, .archive, "Equal names must still select the exact repository")
        XCTAssertEqual(saved.text, "Keep this idea while I connect a repository")
        XCTAssertEqual(model.destinations?.canCreate, true)

        client.repositories = [MobileRepository(.first, path: "/work/first")]
        XCTAssertEqual(model.draft.repository, .archive, "Refresh cannot silently retarget a saved draft")
        XCTAssertEqual(model.destinations?.canCreate, false)
        let sheet = MobileNewTaskView(model: model, onFinish: { _ in XCTFail() })
        _ = try sheet.inspect().find(text: "The saved repository is unavailable. Choose a destination.")
        client.refreshFailure = "Machine went offline"
        await model.refreshDestinations()
        XCTAssertEqual(model.error, "Machine went offline")
        XCTAssertEqual(client.creation(submissions(client)).draft.repository, .archive)
        XCTAssertEqual(model.draft.text, "Keep this idea while I connect a repository")
        XCTAssertTrue(client.requests.isEmpty)
    }

    func testOpeningNewWorkAndPickerSendsNothingAndFollowsThePairedReading() async throws {
        let server = try HeldServer(machineID: "home_\(UUID().uuidString.lowercased())")
        let paths = ["/src/copy", "/src/moved"]
        await server.showArchive(foundAt: paths, source: .cached)
        let feed = TaskFeed(client: server.client())
        defer { try? feed.forget() }
        await feed.start()
        let deadline = ContinuousClock.now + .seconds(3)
        while !feed.loaded && ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(10))
        }
        let before = await server.messages
        let model = feed.creation()
        XCTAssertEqual(model.destinations?.repositories.map(\.id), [WorkId(HeldServer.repository), .archive])
        XCTAssertEqual(model.destinations?.selected?.registration.path, "/src/fixture")
        XCTAssertNil(model.progress)
        let sheet = MobileNewTaskView(model: model, onFinish: { _ in XCTFail() })
        try await capture(sheet, name: "new-work-paired")
        XCTAssertEqual(try sheet.inspect().find(text: "studio").string(), "studio")
        let picker = MobileRepositoryPicker(model: model)
        try await capture(NavigationStack { picker }, name: "new-work-cached")
        let after = await server.messages
        XCTAssertEqual(after, before)
        model.editText("Use the saved reading")
        XCTAssertEqual(model.destinations?.canCreate, true)
        let buttons = try picker.inspect().findAll(ViewType.Button.self).filter {
            (try? $0.labelView().text().string()) == "Reconnect"
        }
        XCTAssertEqual(buttons.count, 2)
        XCTAssertTrue(buttons.allSatisfy { $0.isDisabled() })
        await model.reconnect(.archive, at: paths[0])
        let writes = await server.writes
        XCTAssertTrue(writes.isEmpty)

        await server.showArchive(foundAt: paths, source: .live)
        await model.refreshDestinations()
        XCTAssertEqual(model.destinations?.live, true)
        feed.pendingChanges.linkLost()
        XCTAssertEqual(model.destinations?.live, false)
        feed.pendingChanges.linkReturned()
        XCTAssertEqual(model.destinations?.live, false)
        await model.reconnect(.archive, at: paths[0])
        let staleWrites = await server.writes
        XCTAssertTrue(staleWrites.isEmpty)

        await model.refreshDestinations()
        XCTAssertEqual(model.destinations?.live, true)
        await server.refuse("Already registered")
        await model.reconnect(.archive, at: paths[1])
        XCTAssertEqual(model.error, "Already registered")
        let commands = await server.commands
        XCTAssertEqual(commands, [
            .object(["kind": .string("repositories.set"), "machine": .null,
                     "change": .object(["action": .string("relocate"), "repository": .string(HeldServer.archive),
                                        "path": .string(paths[1])])])
        ])

        await server.showArchive(foundAt: [], source: .unavailable)
        await model.refreshDestinations()
        XCTAssertEqual(model.error, "Fleet unavailable")
        XCTAssertEqual(model.destinations?.live, false)
        await server.showArchive(foundAt: paths, source: .peer)
        await model.refreshDestinations()
        XCTAssertNil(model.destinations)
        _ = try sheet.inspect().find(button: "Retry connection")
        _ = try sheet.inspect().find(text: "Machine unavailable")
    }

    func testRemovedOrUnreadableSelectionShowsTheReasonUntilLaunchable() throws {
        let client = CreationClient()
        let model = client.creation(submissions(client))
        model.editText("Keep this destination")
        XCTAssertTrue(model.saveDraft())
        let restored = client.creation(submissions(client))
        for (standing, sentence) in [("not_selected", "Removed from Repositories (/work/first)."),
                                     ("current", "Cannot read /work/first.")] {
            client.repositories[0] = MobileRepository(.first, path: "/work/first", standing: standing, refusal: sentence)
            XCTAssertEqual(restored.destinations?.canCreate, false)
            let sheet = MobileNewTaskView(model: restored, onFinish: { _ in XCTFail() })
            _ = try sheet.inspect().find(text: sentence)
            let reason = try MobileRepositoryPicker(model: restored).inspect().find(text: sentence)
            XCTAssertThrowsError(try reason.find(ViewType.Button.self, relation: .parent))
        }
        client.repositories[0] = MobileRepository(.first, path: "/work/first", standing: "not_selected")
        XCTAssertEqual(restored.destinations?.canCreate, true)
        client.machineID = "machine-b"
        let changed = client.creation(submissions(client))
        XCTAssertNil(changed.draft.repository)
        XCTAssertFalse(changed.hasUnsavedChanges)
    }

    private let checkoutMissing = ServerError(code: "not_found", message: "Run lf repo --relocate",
        data: .object(["reason": .string("checkout_missing"), "repository_id": .string(WorkId.first.rawValue)]))
    private let payments = MobileRepository(.first, path: "/Users/you/src/payments", standing: "checkout_missing",
        refusal: "Checkout missing at /Users/you/src/payments. Found at /Users/you/src/payments-api.",
        foundAt: ["/Users/you/src/payments-api"])
    private let reports = MobileRepository(.second, path: "/src/reports", standing: "checkout_missing",
        refusal: "Checkout missing at /src/reports. Found at /src/archive and /src/reports-api.",
        foundAt: ["/src/archive", "/src/reports-api"])

    func testReconnectSecondMatchReloadsPickerWithoutRetargetingDraft() async throws {
        let client = CreationClient()
        client.repositories = [client.repositories[0], reports]
        let model = client.creation(submissions(client))
        let picker = MobileRepositoryPicker(model: model)
        let buttons = try picker.inspect().findAll(ViewType.Button.self).filter {
            (try? $0.labelView().text().string()) == "Reconnect"
        }
        XCTAssertEqual(buttons.count, 2)
        try XCTUnwrap(buttons.last).tap()
        let deadline = ContinuousClock.now + .seconds(3)
        while model.destinations?.repositories.last?.registration.launchable != true && ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertEqual(model.destinations?.selected?.id, .first)
        try picker.inspect().find(text: "/src/reports-api").find(ViewType.Button.self, relation: .parent).tap()
        XCTAssertEqual(model.draft.repository, .second)
        XCTAssertTrue(client.requests.isEmpty)
    }

    func testRefusedStartAndReconnectAcrossThemes() async throws {
        let terracotta = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        for theme in [ThemeDefinition.light, .dark, terracotta] {
            let client = CreationClient()
            client.repositories = [MobileRepository(.first, path: "/Users/you/src/payments")]
            let pending = submissions(client)
            let model = client.creation(pending)
            model.editText("Check the invoice totals.")
            let sheet = MobileNewTaskView(model: model, onFinish: { _ in XCTFail() })
                .environment(\.theme, theme).environment(\.palette, theme.palette)
                .environment(\.colorScheme, theme.colorScheme)
            try await capture(sheet, name: "reconnect-destination-\(theme.name)") { [self] _ in
                client.onRefresh = [payments, reports,
                    MobileRepository(.archive, path: "/src/website", standing: "checkout_missing",
                                     refusal: "Checkout missing at /src/website."),
                    MobileRepository(.offline, path: "/src/archive", standing: "not_selected",
                                     refusal: "Removed from Repositories (/src/archive)."),
                    MobileRepository(WorkId("repo_api"), path: "/src/api")]
                client.failure = checkoutMissing
                await model.submit { _ in XCTFail() }
                XCTAssertEqual(model.destinations?.selected, payments)
                XCTAssertNil(model.error)
                XCTAssertEqual(client.requests.count, 1)
                XCTAssertEqual(model.destinations?.canCreate, false)
                XCTAssertEqual(model.draft.text, "Check the invoice totals.")
                try await Task.sleep(for: .milliseconds(250))
            }
            let picker = NavigationStack { MobileRepositoryPicker(model: model) }
                .environment(\.theme, theme).environment(\.palette, theme.palette)
                .environment(\.colorScheme, theme.colorScheme)
            try await capture(picker, name: "reconnect-picker-\(theme.name)")
            client.live = false
            try await capture(picker, name: "cached-picker-\(theme.name)")
            try await capture(sheet, name: "cached-destination-\(theme.name)")
        }
    }

    func testReconnectRestoredDraftDoesNotStartUntilAsked() async throws {
        let client = CreationClient()
        let pending = submissions(client)
        let model = client.creation(pending)
        model.editText("Check the invoice totals.")
        client.onRefresh = [payments]
        client.failure = checkoutMissing
        await model.submit { _ in XCTFail() }
        client.failure = nil
        let restored = client.creation(pending)
        XCTAssertEqual(restored.destinations?.selected, payments)
        let path = try XCTUnwrap(payments.registration.foundAt.first)
        client.moveFailure = "Checkout moved again"
        await restored.reconnect(.first, at: path)
        XCTAssertEqual(restored.error, client.moveFailure)
        XCTAssertEqual(restored.destinations?.selected, payments)
        client.moveFailure = nil
        await restored.reconnect(.first, at: path)
        XCTAssertNil(restored.error)
        XCTAssertEqual(restored.destinations?.selected?.registration.path, path)
        XCTAssertEqual(restored.destinations?.canCreate, true)
        XCTAssertEqual(client.requests.count, 1, "Reconnect does not retry creation")
        await restored.submit { XCTAssertNotNil($0) }
        XCTAssertEqual(client.requests.map(\.request), ["Check the invoice totals.", "Check the invoice totals."])
    }

    func testRepositoryPickerRendersPathsErrorsAndEmptyState() async throws {
        let client = CreationClient()
        client.repositories = [
            MobileRepository(.first, path: "/Users/developer/src/loopflow"),
            MobileRepository(.second, path: "/Users/developer/experiments/loopflow"),
            MobileRepository(.offline, path: "/src/website", standing: "not_selected",
                             refusal: "Removed from Repositories (/src/website)."),
        ]
        let model = client.creation(submissions(client))
        let terracotta = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        for (name, theme, size) in [("light", ThemeDefinition.light, DynamicTypeSize.large),
                                    ("dark", .dark, .large), ("terracotta", terracotta, .large),
                                    ("large-text", .light, .accessibility3)] {
            let view = NavigationStack {
                MobileRepositoryPicker(model: model)
            }.environment(\.theme, theme).environment(\.palette, theme.palette)
                .environment(\.colorScheme, theme.colorScheme).environment(\.dynamicTypeSize, size)
            try await capture(view, name: "repository-picker-\(name)")
        }
        try await capture(NavigationStack { MobileRepositoryPicker(model: model) },
                          name: "repository-picker-search") { window in
            let search = try XCTUnwrap(window.firstView(UITextField.self))
            XCTAssertTrue(search.becomeFirstResponder())
            search.insertText("experiments")
            try await Task.sleep(for: .milliseconds(250))
        }
        client.repositories = []
        try await capture(NavigationStack { MobileRepositoryPicker(model: model) },
                          name: "repository-picker-empty")
    }

    func testCreationSheetAndRowsAcrossThemesAndLargeText() async throws {
        let client = CreationClient()
        let model = client.creation(submissions(client))
        model.editText("Make the Task sidebar easier to scan.")
        // Launch with one request awaiting a receipt, one refused, and one
        // filed Task without a Session that would normally be collapsed.
        client.machineID = "home_\(UUID().uuidString.lowercased())"
        let server = try HeldServer(machineID: client.machineID)
        let feed = TaskFeed(client: server.client())
        let store = MobileSubmissionStore(support: .applicationSupportDirectory, machineID: client.machineID)
        let inspect = client.request("Session unavailable")
        await server.inspectCreation(inspect.id)
        try store.save(inspect)
        try store.save(client.request("Add retry metrics for webhook delivery"))
        try store.save(client.request("Test the release build"), refusal: client.refusal.message)
        defer {
            for item in feed.submissions.pending { feed.submissions.discard(item.id) }
            try? feed.forget()
        }
        await feed.start()
        let deadline = ContinuousClock.now + .seconds(5)
        let task = WorkId(HeldServer.task(3))
        while (!feed.loaded || feed.submissions.note(for: task) == nil) && ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertEqual(feed.submissions.note(for: task), client.explanation)
        XCTAssertEqual(feed.submissions.rows.count, 2)
        let send = try feed.submissions.start(client.request("Review the new sidebar"))
        let list = TaskListView(feed: feed, machineMenu: .fixture, open: { _ in },
                                scope: nil, active: nil, agentsExpanded: .constant(false), stepIn: { _ in })
        let row = try XCTUnwrap(feed.row(task))
        XCTAssertEqual(try list.link(row).inspect().find(text: client.explanation).string(), client.explanation)
        let terracotta = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        for (name, theme, size) in [("light", ThemeDefinition.light, DynamicTypeSize.large),
                                    ("dark", .dark, .large), ("terracotta", terracotta, .large),
                                    ("large-text", .light, .accessibility3)] {
            let sheet = MobileNewTaskView(model: model, onFinish: { _ in })
                .environment(\.theme, theme).environment(\.palette, theme.palette)
                .environment(\.colorScheme, theme.colorScheme).environment(\.dynamicTypeSize, size)
            try await capture(sheet, name: "new-task-\(name)")
            let work = list.environment(\.theme, theme).environment(\.palette, theme.palette)
                .environment(\.colorScheme, theme.colorScheme).environment(\.dynamicTypeSize, size)
            try await capture(work, name: "pending-work-\(name)")
        }
        send.cancel()
        _ = await send.value
    }

    func testStartOpensTheAnswersConversationWithoutAnotherRequest() async throws {
        let client = CreationClient()
        let pending = submissions(client)
        let model = client.creation(pending)
        model.editText("Open my conversation")
        var opened: MobileTask?
        await model.submit { opened = $0 }
        XCTAssertEqual(opened?.id, client.task.id.rawValue)
        XCTAssertEqual(opened?.primarySession, "session_fixture")
        XCTAssertEqual(client.requests.count, 1)
        XCTAssertTrue(client.lookups.isEmpty)
        pending.opened(client.task.id)
        XCTAssertTrue(submissions(client).pending.isEmpty)
    }

    func testLinkReturnFindsTheReceiptWithoutResendingNewWork() async throws {
        let client = CreationClient()
        let pending = submissions(client)
        let request = client.request()
        client.failure = URLError(.networkConnectionLost)
        _ = try await pending.start(request).value
        XCTAssertEqual(pending.rows.first?.state, .waiting)

        client.failure = nil
        client.dispositions = [.complete]
        changes.linkLost()
        changes.linkReturned()
        try await Self.until { pending.rows.first?.task == client.task.id }
        XCTAssertEqual(client.lookups, [request.id])
        XCTAssertEqual(client.requests, [request])
        pending.observed([client.task.id: client.task])
        XCTAssertTrue(pending.rows.isEmpty)
    }

    func testLostReplySurvivesRestartAndAnotherPairingUntilLiveReading() async throws {
        let client = CreationClient()
        let pending = submissions(client)
        let model = client.creation(pending)
        model.editText("\n   \n  Fix the retry test  \nMore detail")
        client.failure = ServerError(code: "outcome_unknown", message: "Lost reply", data: .null)
        var dismissed = false
        await model.submit { task in XCTAssertNil(task); dismissed = true }
        XCTAssertTrue(dismissed)
        XCTAssertEqual(pending.rows.first?.submission.displayTitle, "Fix the retry test")
        XCTAssertEqual(pending.rows.first?.state, .waiting)
        XCTAssertEqual(pending.rows.first?.submission.machineName, "Development Mac")
        pending.invalidate()
        client.machineID = "machine-b"
        let other = submissions(client)
        XCTAssertTrue(other.pending.isEmpty)
        await other.reconcile()?.value
        XCTAssertTrue(client.lookups.isEmpty)

        client.machineID = "machine-a"
        let restored = submissions(client)
        XCTAssertTrue(client.creation(restored).draft.text.isEmpty)
        client.dispositions = [.complete]
        await restored.reconcile()?.value
        XCTAssertEqual(client.requests.count, 1)
        XCTAssertEqual(client.lookups, client.requests.map(\.id))
        XCTAssertEqual(client.refreshes, 1)
        XCTAssertEqual(restored.pending.count, 1)
        restored.observed([client.task.id: client.task])
        XCTAssertTrue(restored.pending.isEmpty)
        XCTAssertTrue(submissions(client).pending.isEmpty)
    }

    func testFailedLookupIsNotAbsenceAndAbsentOrContinueResendsOriginalIntent() async throws {
        for disposition in [CreationLookup.Disposition?.none, .continue] {
            let client = CreationClient()
            let pending = submissions(client)
            let request = client.request()
            client.failure = URLError(.networkConnectionLost)
            _ = try await pending.start(request).value
            client.lookupFailure = true
            await pending.reconcile()?.value
            XCTAssertEqual(client.requests, [request])
            client.lookupFailure = false
            client.failure = nil
            client.dispositions = [disposition]
            pending.observed([client.task.id: client.task])
            await pending.reconcile()?.value
            XCTAssertEqual(client.requests, [request, request])
            XCTAssertTrue(pending.pending.isEmpty)
        }
    }

    func testRefusedContinuationChecksForAnUpdatedReceiptBeforeShowingExplanation() async throws {
        for updated in [CreationLookup.Disposition?.none, .complete, .inspect, .continue] {
            let client = CreationClient()
            let request = client.request()
            try submissions(client).store.save(request)
            let restored = submissions(client)
            client.dispositions = [.continue, updated]
            client.failure = client.refusal
            restored.observed([client.task.id: client.task])
            await restored.reconcile()?.value
            XCTAssertEqual(client.requests, [request])
            XCTAssertEqual(client.lookups, [request.id, request.id])
            XCTAssertTrue(restored.rows.isEmpty)
            if updated == .complete {
                XCTAssertTrue(restored.pending.isEmpty)
            } else {
                XCTAssertEqual(restored.note(for: client.task.id), updated == .inspect ? client.explanation : client.refusal.message)
                restored.opened(client.task.id)
                XCTAssertTrue(submissions(client).pending.isEmpty)
            }
        }
    }

    func testInspectWaitsForANewerReadingAndClearsOnRunOrRemoval() async throws {
        for result in ["missing", "ended", "unnamed", "running"] {
            let client = CreationClient()
            let request = client.request()
            try submissions(client).store.save(request)
            let pending = submissions(client)
            pending.observed([:])
            client.dispositions = [.inspect]
            client.unnamed = result == "unnamed"
            let posted = notices.posted
            await pending.reconcile()?.value
            if !client.unnamed {
                XCTAssertEqual(pending.rows.count, 1)
                XCTAssertEqual(notices.posted, posted)
            }
            var row = client.task
            switch result {
            case "running":
                pending.observed([row.id: row])
                XCTAssertTrue(pending.rows.isEmpty)
                XCTAssertEqual(pending.note(for: row.id), client.explanation)
                var execution = HeldServer.execution(1, status: "working", session: nil, workspace: nil, sentence: "Running")
                execution["primary_run"] = ["id": HeldServer.run, "state": "running", "current_step_id": NSNull()]
                row.placements = [.init(machine: client.machineID, execution: try JSONDecoder().decode(
                    WorkExecution.self, from: JSONSerialization.data(withJSONObject: execution)))]
                pending.observed([row.id: row])
                XCTAssertEqual(notices.posted, posted)
            default:
                row.ended = true
                pending.observed(result == "ended" ? [row.id: row] : [:])
                pending.observed([:])
                XCTAssertEqual(notices.posted, posted + 1)
                XCTAssertEqual(notices.event?.text, client.explanation)
            }
            XCTAssertTrue(pending.pending.isEmpty)
            XCTAssertTrue(submissions(client).pending.isEmpty)
        }
    }

    func testAgentChoicePreservesTheDraftAndRetriesOnlyAfterSaving() async throws {
        let client = CreationClient()
        client.failure = client.noAgent
        client.agents = try installedAgents()
        let pending = submissions(client)
        let model = client.creation(pending)
        model.editText("Fix the retry test")
        await model.submit { _ in XCTFail("Choosing a default stays in the sheet") }
        XCTAssertEqual(model.agentChoices, client.agents)
        XCTAssertNil(model.error)
        XCTAssertEqual(client.creation(submissions(client)).draft.text, model.instructions)
        XCTAssertTrue(pending.pending.isEmpty)

        client.saveFailure = "Couldn’t save settings"
        await model.submit(defaultAgent: "codex") { _ in XCTFail("A failed save must not submit") }
        XCTAssertEqual(model.agentChoices, client.agents)
        XCTAssertEqual(model.error, client.saveFailure)
        XCTAssertEqual(client.requests.count, 1)

        client.saveFailure = nil
        var opened: MobileTask?
        await model.submit(defaultAgent: "codex") { opened = $0 }
        XCTAssertEqual(client.defaultAgent, "codex")
        XCTAssertEqual(opened?.primarySession, "session_fixture")
        XCTAssertEqual(client.requests.map(\.request), ["Fix the retry test", "Fix the retry test"])
        XCTAssertNotEqual(client.requests.first?.id, client.requests.last?.id)
        XCTAssertTrue(model.agentChoices.isEmpty)
        XCTAssertNil(model.error)
        pending.opened(client.task.id)
        XCTAssertTrue(submissions(client).pending.isEmpty)
    }

    func testAgentChoiceFallsBackToTheMachineSentenceWithoutACatalog() async {
        let client = CreationClient()
        client.failure = client.noAgent
        let model = client.creation(submissions(client))
        model.editText("Keep this idea")
        for offline in [false, true] {
            client.catalogOffline = offline
            await model.submit { _ in XCTFail() }
            XCTAssertEqual(model.error, client.noAgent.message)
            XCTAssertTrue(model.agentChoices.isEmpty)
            XCTAssertEqual(model.instructions, "Keep this idea")
            XCTAssertEqual(model.destinations?.canCreate, true)
        }
    }

    func testWaitingForAnAgentBecomesRetryableAndSurvivesClosingTheChoice() async throws {
        let client = CreationClient()
        client.failure = client.noAgent
        client.agents = try installedAgents()
        let request = client.request()
        try submissions(client).store.save(request)
        let pending = submissions(client)
        await pending.reconcile()?.value
        await pending.reconcile()?.value
        XCTAssertEqual(client.requests, [request])
        XCTAssertEqual(pending.rows.first?.state, .refused(client.noAgent.message))

        let retry = client.creation(pending, retrying: request)
        await retry.submit { _ in XCTFail() }
        XCTAssertEqual(retry.agentChoices, client.agents)
        let saved = submissions(client).rows
        XCTAssertEqual(saved.map(\.state), [.refused(client.noAgent.message)])
        XCTAssertEqual(saved.first?.submission.request, request.request)
        await retry.submit(defaultAgent: "claude") { task in XCTAssertEqual(task?.id, client.task.id.rawValue) }
        pending.opened(client.task.id)
        XCTAssertTrue(submissions(client).pending.isEmpty)
    }

    private func installedAgents() throws -> [HarnessDetail] {
        let url = try XCTUnwrap(Bundle(for: Self.self)
            .url(forResource: "harness_catalog_answer", withExtension: "json", subdirectory: "server"))
        guard case .response(_, _, let result, _) = try ServerMessage(line: Data(contentsOf: url)) else {
            throw RegistryQueryError("Missing catalog response")
        }
        return try result.decode(HarnessCatalog.self).harnesses.filter(\.installed)
    }

    func testAgentChoiceAcrossThemesAndLargeText() async throws {
        let client = CreationClient()
        client.failure = client.noAgent
        let pending = submissions(client)
        let agents = try installedAgents()
        let terracotta = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        for theme in [ThemeDefinition.light, .dark, terracotta] {
            for size in [DynamicTypeSize.large, .accessibility3] {
                client.agents = size == .large ? Array(agents.prefix(2)) : agents
                let model = client.creation(pending)
                model.editText("Make the Task sidebar easier to scan.")
                let sheet = MobileNewTaskView(model: model, onFinish: { _ in XCTFail() })
                    .environment(\.theme, theme).environment(\.palette, theme.palette)
                    .environment(\.colorScheme, theme.colorScheme).environment(\.dynamicTypeSize, size)
                try await capture(sheet, name: "agent-choice-\(theme.name)-\(size)") { _ in
                    await model.submit { _ in XCTFail() }
                    XCTAssertEqual(model.agentChoices, client.agents)
                    try await Task.sleep(for: .milliseconds(250))
                }
            }
        }
    }

    func testRefusalWhileOpenKeepsDraftButAfterCloseLeavesRetryableRow() async throws {
        let client = CreationClient()
        let pending = submissions(client)
        let model = client.creation(pending)
        client.failure = client.refusal
        model.editText("Try this")
        await model.submit { _ in XCTFail("Refusals stay open") }
        XCTAssertTrue(pending.pending.isEmpty)
        XCTAssertEqual(model.draft.text, "Try this")
        XCTAssertEqual(model.error, client.refusal.message)

        client.hold = true
        let action = Task { await model.submit { _ in XCTFail("Closed sheet opened a Task") } }
        await client.started()
        XCTAssertEqual(model.instructions, "Try this")
        XCTAssertEqual(submissions(client).pending.count, 1, "Save before sending")
        await pending.reconcile()?.value
        XCTAssertTrue(client.lookups.isEmpty)
        action.cancel()
        let newer = client.creation(pending)
        newer.editText("Leave this idea alone")
        XCTAssertTrue(newer.saveDraft())
        client.release()
        await action.value
        XCTAssertTrue(model.saveDraft(), "A late onDisappear must leave the newer draft alone")
        let restored = submissions(client)
        await restored.reconcile()?.value
        XCTAssertTrue(client.lookups.isEmpty)
        let refused = try XCTUnwrap(restored.rows.first)
        XCTAssertEqual(refused.state, .refused(client.refusal.message))
        let retry = client.creation(restored, retrying: refused.submission)
        XCTAssertEqual(retry.draft.text, "Try this")
        retry.editText("Revised")
        client.failure = nil
        await retry.submit { _ in }
        XCTAssertEqual(restored.pending.count, 1)
        XCTAssertNotEqual(restored.pending.first?.id, refused.id)
        XCTAssertEqual(client.requests.last?.request, "Revised")
        XCTAssertEqual(client.creation(restored).draft.text, "Leave this idea alone")
    }

    func testRefusedRetriesKeepOnlyTheLatestRequestAndLeaveTheDraftAlone() async throws {
        let client = CreationClient()
        let original = client.request("Original request")
        try submissions(client).store.save(original, refusal: "Repository unavailable")
        let pending = submissions(client)
        let draft = client.creation(pending)
        draft.editText("Separate idea")
        XCTAssertTrue(draft.saveDraft())

        let retry = client.creation(pending, retrying: original)
        client.failure = client.refusal
        for words in ["Revised request", "Revised again"] {
            retry.editText(words)
            await retry.submit { _ in XCTFail("Refusals stay open") }
            XCTAssertEqual(retry.instructions, words)
            XCTAssertEqual(retry.error, client.refusal.message)
            XCTAssertEqual(pending.rows.map(\.submission.request), [words])
            XCTAssertEqual(pending.rows.map(\.state), [.refused(client.refusal.message)])
        }

        XCTAssertTrue(retry.saveDraft(), "Close the retry sheet")
        let restored = submissions(client)
        XCTAssertEqual(restored.rows, pending.rows)
        XCTAssertEqual(client.creation(restored).draft, draft.draft)
    }

    func testMigrationSplitsMachinesPreservesUnsentTextAndIgnoresOutdatedOutcomes() throws {
        let client = CreationClient()
        func legacy(_ machine: String, _ text: String) -> [String: Any] {
            ["id": UUID().uuidString, "request": text, "machineID": machine, "machineName": "Mac",
             "repository": "repo_first", "repositoryName": "First"]
        }
        let older = legacy("machine-a", "Older")
        let newer = legacy("machine-a", "Newer")
        let saved: [[String: Any]] = [newer, older].map { ["submission": $0, "outcome": ["obsolete": true]] }
        var draft: [String: Any] = ["text": "Unsent", "repository": "repo_first", "machineID": "machine-a",
                                    "savedRequests": saved]
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        let obsolete = support.appending(path: "submissions-machine-a")
        try FileManager.default.createDirectory(at: obsolete, withIntermediateDirectories: true)
        try JSONSerialization.data(withJSONObject: draft).write(to: draftURL)
        let migrated = submissions(client)
        XCTAssertEqual(migrated.pending.map(\.submission.request), ["Older", "Newer"])
        XCTAssertEqual(client.creation(migrated).draft.text, "Unsent")
        XCTAssertFalse(FileManager.default.fileExists(atPath: obsolete.path))

        // Restart after writing individual files, before rewriting the original draft.
        draft["submission"] = legacy("machine-b", "Sent")
        try JSONSerialization.data(withJSONObject: draft).write(to: draftURL)
        XCTAssertEqual(submissions(client).pending, migrated.pending)
        client.machineID = "machine-b"
        let other = submissions(client)
        XCTAssertEqual(other.pending.map(\.submission.request), ["Sent"])
        XCTAssertTrue(client.creation(other).draft.text.isEmpty)
        XCTAssertFalse(String(decoding: try Data(contentsOf: draftURL), as: UTF8.self).contains("savedRequests"))
    }

    func testCorruptDraftOrSubmissionBlocksSendingAndFailedWriteKeepsInstructions() async throws {
        let client = CreationClient()
        let bad = Data("interrupted".utf8)
        let directory = root.appending(path: "submissions/machine-a")
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        for url in [draftURL, directory.appending(path: "broken.json")] {
            try bad.write(to: url)
            let model = client.creation(submissions(client))
            model.editText("Must not overwrite")
            XCTAssertTrue(model.storageUnavailable)
            XCTAssertFalse(model.saveDraft())
            XCTAssertEqual(try Data(contentsOf: url), bad)
            try FileManager.default.removeItem(at: url)
        }
        let model = client.creation(submissions(client))
        model.editText(String(repeating: "🙂", count: 8193))
        XCTAssertEqual(model.destinations?.canCreate, false)
        model.editText(String(repeating: "\u{1}", count: 9000))
        XCTAssertEqual(model.destinations?.canCreate, false)
        model.editText("Don’t send without recovery")
        try FileManager.default.removeItem(at: directory)
        try bad.write(to: directory)
        await model.submit { _ in XCTFail() }
        XCTAssertNotNil(model.error)
        XCTAssertEqual(model.draft.text, "Don’t send without recovery")
        XCTAssertTrue(client.requests.isEmpty)
    }
}

@MainActor
private final class CreationClient: MobileTaskCreationClient {
    var machineID = "machine-a"
    var requests: [MobileTaskSubmission] = []
    var lookups: [UUID] = []
    var refreshes = 0
    var repositories = [MobileRepository(.first, path: "/work/first"), MobileRepository(.second, path: "/work/second")]
    var refreshFailure: String?
    var live = true
    var onRefresh: [MobileRepository]?
    var failure: (any Error)?
    var lookupFailure = false
    var unnamed = false
    var dispositions: [CreationLookup.Disposition?] = []
    let task = MobileTaskRow(id: WorkId(HeldServer.task(1)), title: "Created")
    let explanation = "Task created; start unconfirmed"
    let refusal = ServerError(code: "invalid", message: "Choose a repository with a checkout.", data: .null)
    let noAgent = ServerError(code: "unavailable", message: "Select a default agent.",
                              data: .object(["reason": .string("agent_selection")]))
    var agents: [HarnessDetail] = []
    var catalogOffline = false
    var saveFailure: String?
    var defaultAgent: String?
    var hold = false
    private var reply: CheckedContinuation<Void, Never>?
    private var waiting: CheckedContinuation<Void, Never>?

    func started() async {
        if reply == nil { await withCheckedContinuation { waiting = $0 } }
    }

    func release() {
        hold = false
        reply?.resume()
        reply = nil
    }

    func request(_ text: String = "Fix the retry test") -> MobileTaskSubmission {
        MobileTaskSubmission(id: UUID(), machineID: machineID, machineName: "Development Mac", repository: .first,
                             repositoryName: "First", request: text, submittedAt: .now)
    }

    func creation(_ submissions: MobileSubmissions, retrying: MobileTaskSubmission? = nil,
                  defaultRepository: WorkId? = nil) -> MobileTaskCreation {
        MobileTaskCreation(submissions: submissions, retrying: retrying, defaultRepository: defaultRepository, destinations: {
            MobileDestinations(machineName: "Development Mac", repositories: self.repositories, live: self.live)
        }, refresh: {
            if let failure = self.refreshFailure { throw RegistryQueryError(failure) }
            if let repositories = self.onRefresh {
                self.repositories = repositories
                self.onRefresh = nil
            }
        })
    }

    var moveFailure: String?

    func reconnect(_ repository: WorkId, at path: String, on machine: String?) async throws {
        if let moveFailure { throw RegistryQueryError(moveFailure) }
        onRefresh = repositories.map { $0.id == repository ? MobileRepository(repository, path: path) : $0 }
    }

    func installedAgents() async throws -> [HarnessDetail] {
        if catalogOffline { throw URLError(.networkConnectionLost) }
        return agents
    }

    func setDefaultAgent(_ harness: String) async throws {
        if let saveFailure { throw RegistryQueryError(saveFailure) }
        defaultAgent = harness
        failure = nil
    }

    func create(_ submission: MobileTaskSubmission) async throws -> TaskCreated {
        requests.append(submission)
        if hold {
            await withCheckedContinuation {
                reply = $0
                waiting?.resume()
                waiting = nil
            }
        }
        if let failure { throw failure }
        let object: [String: Any] = [
            "task": ["id": task.id.rawValue, "identifier": "LOO-1", "title": task.title],
            "milestone": "admitted", "graph": "code", "session_id": "session_fixture", "session": NSNull()
        ]
        return try JSONDecoder().decode(TaskCreated.self, from: JSONSerialization.data(withJSONObject: object))
    }

    func receipt(_ id: UUID) async throws -> CreationLookup? {
        lookups.append(id)
        if lookupFailure { throw URLError(.networkConnectionLost) }
        guard !dispositions.isEmpty, let disposition = dispositions.removeFirst() else { return nil }
        let object: [String: Any] = [
            "creation_id": id.uuidString.lowercased(), "kind": "work.create", "milestone": "admitted",
            "disposition": disposition.rawValue, "explanation": explanation, "run": true,
            "task_id": unnamed ? NSNull() : task.id.rawValue as Any, "session_id": NSNull(), "artifact_key": NSNull(),
            "result": NSNull(), "launch": NSNull(), "created_at": 1, "updated_at": 1
        ]
        return try JSONDecoder().decode(CreationLookup.self, from: JSONSerialization.data(withJSONObject: object))
    }
}

private extension WorkId {
    static let first = WorkId("repo_first"), second = WorkId("repo_second")
    static let archive = WorkId("repo_archive"), offline = WorkId("repo_offline")
}

private extension MobileRepository {
    init(_ id: WorkId, path: String, standing: String = "current", refusal: String? = nil, foundAt: [String] = []) {
        let row: [String: Any] = [
            "repository_id": id.rawValue, "path": path, "standing": standing, "launchable": refusal == nil,
            "sentence": refusal ?? path, "found_at": foundAt
        ]
        let registration = try! JSONDecoder().decode(RepositoryRegistration.self, from: JSONSerialization.data(withJSONObject: row))
        self.init(name: URL(fileURLWithPath: path).lastPathComponent, registration: registration)
    }
}
