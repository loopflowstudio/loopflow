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

    override func tearDown() async throws {
        try? FileManager.default.removeItem(at: support)
    }

    private func submissions(_ client: CreationClient) -> MobileSubmissions {
        MobileSubmissions(client: client, notices: notices, support: support) { client.refreshes += 1 }
    }

    func testSheetKeepsUnsavedInstructionsUntilStorageRecovers() async throws {
        let client = CreationClient()
        let model = MobileTaskCreation(submissions: submissions(client))
        await model.prepare()
        XCTAssertFalse(model.hasUnsavedChanges)
        model.editText("Keep this unsaved idea on screen")
        XCTAssertTrue(model.hasUnsavedChanges, "Protect edits before the autosave runs")
        try FileManager.default.removeItem(at: draftURL)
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
            let restored = MobileTaskCreation(submissions: submissions(client))
            XCTAssertEqual(restored.draft.text, "Keep this unsaved idea on screen")
            XCTAssertFalse(restored.hasUnsavedChanges)
            XCTAssertTrue(client.requests.isEmpty)
        }
    }

    func testScopeDefaultsOnlyAFreshDraftWithAnAvailableCheckout() async throws {
        let client = CreationClient()
        let pending = submissions(client)
        let missing = MobileTaskCreation(submissions: pending, defaultRepository: .archive)
        await missing.prepare()
        XCTAssertEqual(missing.draft.repository, .first)
        let fresh = MobileTaskCreation(submissions: pending, defaultRepository: .second)
        await fresh.prepare()
        XCTAssertEqual(fresh.draft.repository, .second)
        fresh.editText("Keep my destination")
        XCTAssertTrue(fresh.saveDraft())
        let restored = MobileTaskCreation(submissions: pending, defaultRepository: .first)
        await restored.prepare()
        XCTAssertEqual(restored.draft.repository, .second)
        let retry = MobileTaskCreation(submissions: pending, retrying: client.request(), defaultRepository: .second)
        await retry.prepare()
        XCTAssertEqual(retry.draft.repository, .first)
    }

    func testRepositoryRefreshAndSelectionPreserveInstructionsAndSavedDestination() async throws {
        let client = CreationClient()
        client.repositories = []
        let model = MobileTaskCreation(submissions: submissions(client))
        model.editText("Keep this idea while I connect a repository")
        await model.prepare()
        XCTAssertFalse(model.canCreate)

        client.repositories = [MobileRepository(.first, path: "/work/first"),
                               MobileRepository(.archive, path: "/archive/first"),
                               MobileRepository(.offline, path: "/offline/first", error: "Repository is unavailable")]
        await model.prepare()
        let picker = MobileRepositoryPicker(model: model)
        let unavailable = try picker.inspect().find(text: "/offline/first")
        XCTAssertThrowsError(try unavailable.find(ViewType.Button.self, relation: .parent))
        try picker.inspect().find(text: "/archive/first").find(ViewType.Button.self, relation: .parent).tap()
        let saved = MobileTaskCreation(submissions: submissions(client)).draft
        XCTAssertEqual(saved.repository, .archive, "Equal names must still select the exact repository")
        XCTAssertEqual(saved.text, "Keep this idea while I connect a repository")
        XCTAssertTrue(model.canCreate)

        client.repositories = [MobileRepository(.first, path: "/work/first")]
        await model.prepare()
        XCTAssertEqual(model.draft.repository, .archive, "Refresh cannot silently retarget a saved draft")
        XCTAssertFalse(model.canCreate)
        client.contextFailure = "Machine went offline"
        await model.prepare()
        XCTAssertEqual(model.error, "Machine went offline")
        XCTAssertEqual(MobileTaskCreation(submissions: submissions(client)).draft.repository, .archive)
        XCTAssertEqual(model.draft.text, "Keep this idea while I connect a repository")
        XCTAssertTrue(client.requests.isEmpty)
    }

    func testCreationReadsOnlyLivePairedMatchesAndRelocatesOnThatMachine() async throws {
        let server = try HeldServer(machineID: "studio")
        let client = server.client()
        defer { client.invalidate() }
        let paths = ["/src/copy", "/src/moved"]
        for source in [HeldServer.ArchiveSource.cached, .peer, .unavailable] {
            await server.showArchive(foundAt: paths, source: source)
            let context = try await client.creationContext()
            let archive = try XCTUnwrap(context.repositories.first { $0.id == .archive })
            XCTAssertEqual(archive.path, "/src/archive")
            XCTAssertNil(archive.error)
            XCTAssertTrue(archive.foundAt.isEmpty)
        }

        await server.showArchive(foundAt: [], source: .live)
        let empty = try await client.creationContext()
        let missing = try XCTUnwrap(empty.repositories.first { $0.id == .archive })
        XCTAssertEqual(missing.error, "Checkout missing at /src/archive.")
        XCTAssertNil(missing.path, "An empty directory is not a checkout")
        await server.showArchive(foundAt: paths, source: .live)
        let moved = try await client.creationContext()
        let archive = try XCTUnwrap(moved.repositories.first { $0.id == .archive })
        XCTAssertEqual(archive.error, "Checkout missing at /src/archive. Found at /src/copy and /src/moved.")
        XCTAssertEqual(archive.foundAt, paths)
        XCTAssertNil(moved.repositories.first { $0.id == WorkId(HeldServer.repository) }?.error)

        await server.refuse("Already registered")
        for path in paths {
            do {
                try await client.reconnect(archive.id, at: path)
                XCTFail("Expected a relocation refusal")
            } catch let refusal as ServerError {
                XCTAssertEqual(refusal.message, "Already registered")
            }
        }
        let writes = await server.writes
        let commands = await server.commands
        XCTAssertEqual(Set(writes.compactMap(UUID.init(uuidString:))).count, 2)
        XCTAssertEqual(commands, paths.map { path in
            .object(["kind": .string("repositories.set"), "machine": .null,
                     "change": .object(["action": .string("relocate"), "repository": .string(HeldServer.archive),
                                        "path": .string(path)])])
        })
    }

    private let checkoutMissing = ServerError(code: "not_found", message: "Run lf repo --relocate",
        data: .object(["reason": .string("checkout_missing"), "repository_id": .string(WorkId.first.rawValue)]))
    private let payments = MobileRepository(id: .first, name: "payments", path: nil,
        error: "Checkout missing at /Users/you/src/payments. Found at /Users/you/src/payments-api.",
        foundAt: ["/Users/you/src/payments-api"])
    private let reports = MobileRepository(id: .second, name: "reports", path: nil,
        error: "Checkout missing at /src/reports. Found at /src/archive and /src/reports-api.",
        foundAt: ["/src/archive", "/src/reports-api"])

    func testReconnectSecondMatchReloadsPickerWithoutRetargetingDraft() async throws {
        let client = CreationClient()
        client.repositories = [client.repositories[0], reports]
        let model = MobileTaskCreation(submissions: submissions(client))
        await model.prepare()
        let picker = MobileRepositoryPicker(model: model)
        let buttons = try picker.inspect().findAll(ViewType.Button.self).filter {
            (try? $0.labelView().text().string()) == "Reconnect"
        }
        XCTAssertEqual(buttons.count, 2)
        try XCTUnwrap(buttons.last).tap()
        let deadline = ContinuousClock.now + .seconds(3)
        while client.moves.isEmpty && ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertEqual(client.moves.first?.0, .second)
        XCTAssertEqual(client.moves.first?.1, "/src/reports-api")
        XCTAssertEqual(model.draft.repository, .first)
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
            let model = MobileTaskCreation(submissions: pending)
            model.editText("Check the invoice totals.")
            let sheet = MobileNewTaskView(model: model, onFinish: { _ in XCTFail() })
                .environment(\.theme, theme).environment(\.palette, theme.palette)
                .environment(\.colorScheme, theme.colorScheme)
            try await capture(sheet, name: "reconnect-destination-\(theme.name)") { [self] _ in
                client.repositories = [payments, reports,
                    MobileRepository(id: .archive, name: "website", path: nil,
                                     error: "Checkout missing at /src/website.", foundAt: [])]
                client.failure = checkoutMissing
                await model.submit { _ in XCTFail() }
                XCTAssertEqual(model.selectedRepository, payments)
                XCTAssertNil(model.error)
                XCTAssertEqual(client.requests.count, 1)
                XCTAssertFalse(model.canCreate)
                XCTAssertEqual(model.draft.text, "Check the invoice totals.")
                try await Task.sleep(for: .milliseconds(250))
            }
            let picker = NavigationStack { MobileRepositoryPicker(model: model) }
                .environment(\.theme, theme).environment(\.palette, theme.palette)
                .environment(\.colorScheme, theme.colorScheme)
            try await capture(picker, name: "reconnect-picker-\(theme.name)")
        }
    }

    func testReconnectRestoredDraftDoesNotStartUntilAsked() async throws {
        let client = CreationClient()
        let pending = submissions(client)
        let model = MobileTaskCreation(submissions: pending)
        await model.prepare()
        model.editText("Check the invoice totals.")
        client.repositories = [payments]
        client.failure = checkoutMissing
        await model.submit { _ in XCTFail() }
        client.failure = nil
        let restored = MobileTaskCreation(submissions: pending)
        await restored.prepare()
        XCTAssertEqual(restored.selectedRepository, payments)
        let path = try XCTUnwrap(payments.foundAt.first)
        client.moveFailure = "Checkout moved again"
        await restored.reconnect(.first, at: path)
        XCTAssertEqual(restored.error, client.moveFailure)
        XCTAssertEqual(restored.selectedRepository, payments)
        client.moveFailure = nil
        await restored.reconnect(.first, at: path)
        XCTAssertNil(restored.error)
        XCTAssertEqual(restored.selectedRepository?.path, path)
        XCTAssertTrue(restored.canCreate)
        XCTAssertEqual(client.requests.count, 1, "Reconnect does not retry creation")
        await restored.submit { XCTAssertNotNil($0) }
        XCTAssertEqual(client.requests.map(\.request), ["Check the invoice totals.", "Check the invoice totals."])
    }

    func testRepositoryPickerRendersPathsErrorsAndEmptyState() async throws {
        let client = CreationClient()
        client.repositories = [
            MobileRepository(.first, path: "/Users/developer/src/loopflow"),
            MobileRepository(.second, path: "/Users/developer/experiments/loopflow"),
            MobileRepository(.offline, path: "/Volumes/Projects/website", error: "This repository is unavailable on the Machine."),
        ]
        let model = MobileTaskCreation(submissions: submissions(client))
        await model.prepare()
        for (name, style, size) in [("light", ColorScheme.light, DynamicTypeSize.large),
                                    ("dark", .dark, .large), ("large-text", .light, .accessibility3)] {
            let view = NavigationStack {
                MobileRepositoryPicker(model: model)
            }.environment(\.theme, style == .dark ? .dark : .light).environment(\.colorScheme, style).environment(\.dynamicTypeSize, size)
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
        await model.prepare()
        try await capture(NavigationStack { MobileRepositoryPicker(model: model) },
                          name: "repository-picker-empty")
    }

    func testCreationSheetAndRowsAcrossThemesAndLargeText() async throws {
        let client = CreationClient()
        let model = MobileTaskCreation(submissions: submissions(client))
        await model.prepare()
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
        let list = TaskListView(feed: feed, onForget: {}, onChangeAddress: {}, open: { _ in },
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
        let model = MobileTaskCreation(submissions: pending)
        await model.prepare()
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

    func testLostReplySurvivesRestartAndAnotherPairingUntilLiveReading() async throws {
        let client = CreationClient()
        let pending = submissions(client)
        let model = MobileTaskCreation(submissions: pending)
        await model.prepare()
        model.editText("\n   \n  Fix the retry test  \nMore detail")
        client.failure = ServerError(code: "outcome_unknown", message: "Lost reply", data: .null)
        var dismissed = false
        await model.submit { task in XCTAssertNil(task); dismissed = true }
        XCTAssertTrue(dismissed)
        XCTAssertEqual(pending.rows.first?.submission.displayTitle, "Fix the retry test")
        XCTAssertEqual(pending.rows.first?.state, .waiting)
        pending.invalidate()
        client.machineID = "machine-b"
        let other = submissions(client)
        XCTAssertTrue(other.pending.isEmpty)
        await other.reconcile()?.value
        XCTAssertTrue(client.lookups.isEmpty)

        client.machineID = "machine-a"
        let restored = submissions(client)
        XCTAssertTrue(MobileTaskCreation(submissions: restored).draft.text.isEmpty)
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
        let model = MobileTaskCreation(submissions: pending)
        await model.prepare()
        model.editText("Fix the retry test")
        await model.submit { _ in XCTFail("Choosing a default stays in the sheet") }
        XCTAssertEqual(model.agentChoices, client.agents)
        XCTAssertNil(model.error)
        XCTAssertEqual(MobileTaskCreation(submissions: submissions(client)).draft.text, model.instructions)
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
        let model = MobileTaskCreation(submissions: submissions(client))
        await model.prepare()
        model.editText("Keep this idea")
        for offline in [false, true] {
            client.catalogOffline = offline
            await model.submit { _ in XCTFail() }
            XCTAssertEqual(model.error, client.noAgent.message)
            XCTAssertTrue(model.agentChoices.isEmpty)
            XCTAssertEqual(model.instructions, "Keep this idea")
            XCTAssertTrue(model.canCreate)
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

        let retry = MobileTaskCreation(submissions: pending, retrying: request)
        await retry.prepare()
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
                let model = MobileTaskCreation(submissions: pending)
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
        let model = MobileTaskCreation(submissions: pending)
        await model.prepare()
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
        let newer = MobileTaskCreation(submissions: pending)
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
        let retry = MobileTaskCreation(submissions: restored, retrying: refused.submission)
        await retry.prepare()
        XCTAssertEqual(retry.draft.text, "Try this")
        retry.editText("Revised")
        client.failure = nil
        await retry.submit { _ in }
        XCTAssertEqual(restored.pending.count, 1)
        XCTAssertNotEqual(restored.pending.first?.id, refused.id)
        XCTAssertEqual(client.requests.last?.request, "Revised")
        XCTAssertEqual(MobileTaskCreation(submissions: restored).draft.text, "Leave this idea alone")
    }

    func testRefusedRetriesKeepOnlyTheLatestRequestAndLeaveTheDraftAlone() async throws {
        let client = CreationClient()
        let original = client.request("Original request")
        try submissions(client).store.save(original, refusal: "Repository unavailable")
        let pending = submissions(client)
        let draft = MobileTaskCreation(submissions: pending)
        draft.editText("Separate idea")
        XCTAssertTrue(draft.saveDraft())

        let retry = MobileTaskCreation(submissions: pending, retrying: original)
        await retry.prepare()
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
        XCTAssertEqual(MobileTaskCreation(submissions: restored).draft, draft.draft)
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
        XCTAssertEqual(MobileTaskCreation(submissions: migrated).draft.text, "Unsent")
        XCTAssertFalse(FileManager.default.fileExists(atPath: obsolete.path))

        // Restart after writing individual files, before rewriting the original draft.
        draft["submission"] = legacy("machine-b", "Sent")
        try JSONSerialization.data(withJSONObject: draft).write(to: draftURL)
        XCTAssertEqual(submissions(client).pending, migrated.pending)
        client.machineID = "machine-b"
        let other = submissions(client)
        XCTAssertEqual(other.pending.map(\.submission.request), ["Sent"])
        XCTAssertTrue(MobileTaskCreation(submissions: other).draft.text.isEmpty)
        XCTAssertFalse(String(decoding: try Data(contentsOf: draftURL), as: UTF8.self).contains("savedRequests"))
    }

    func testCorruptDraftOrSubmissionBlocksSendingAndFailedWriteKeepsInstructions() async throws {
        let client = CreationClient()
        let bad = Data("interrupted".utf8)
        let directory = root.appending(path: "submissions/machine-a")
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        for url in [draftURL, directory.appending(path: "broken.json")] {
            try bad.write(to: url)
            let model = MobileTaskCreation(submissions: submissions(client))
            await model.prepare()
            model.editText("Must not overwrite")
            XCTAssertTrue(model.storageUnavailable)
            XCTAssertFalse(model.saveDraft())
            XCTAssertEqual(try Data(contentsOf: url), bad)
            try FileManager.default.removeItem(at: url)
        }
        let model = MobileTaskCreation(submissions: submissions(client))
        await model.prepare()
        model.editText(String(repeating: "🙂", count: 8193))
        XCTAssertFalse(model.canCreate)
        model.editText(String(repeating: "\u{1}", count: 9000))
        XCTAssertFalse(model.canCreate)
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
    var contextFailure: String?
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

    func creationContext() async throws -> MobileCreationContext {
        if let contextFailure { throw RegistryQueryError(contextFailure) }
        return MobileCreationContext(machineID: machineID, name: "Development Mac", repositories: repositories)
    }

    var moves: [(WorkId, String)] = []
    var moveFailure: String?

    func reconnect(_ repository: WorkId, at path: String) async throws {
        moves.append((repository, path))
        if let moveFailure { throw RegistryQueryError(moveFailure) }
        repositories = repositories.map { $0.id == repository ? MobileRepository(repository, path: path) : $0 }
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
    init(_ id: WorkId, path: String, error: String? = nil) {
        self.init(id: id, name: URL(fileURLWithPath: path).lastPathComponent, path: path, error: error, foundAt: [])
    }
}
