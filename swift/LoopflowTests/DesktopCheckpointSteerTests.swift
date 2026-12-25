#if os(macOS)
import AppKit
import Foundation
import LoopflowDesign
import Observation
import os
import SwiftUI
import Testing
import ViewInspector

@testable import Loopflow
@testable import LoopflowMac

@Suite(.serialized)
@MainActor
struct DesktopCheckpointSteerTests {
    @Test(arguments: [InterfaceDensity.compact, InterfaceDensity.comfortable])
    func checkpointCardKeepsHeightStableWhenSendingFitsInline(_ density: InterfaceDensity) throws {
        let host = NSHostingView(rootView: cardView(receipt: nil, allowsAnswer: true, density: density, width: 720))
        host.frame = CGRect(x: 0, y: 0, width: 720, height: 240)
        host.layoutSubtreeIfNeeded()
        let restingHeight = host.fittingSize.height
        #expect(restingHeight > 0)

        host.rootView = cardView(receipt: "Sending · Continue", allowsAnswer: false, density: density, width: 720)
        host.layoutSubtreeIfNeeded()
        let sendingHeight = host.fittingSize.height
        #expect(abs(sendingHeight - restingHeight) < 0.01)

        let card = CheckpointCard(question: "Land the checked head?", detail: "review · desktop", answer: .init(
            options: ["Continue", "Hold"],
            receipt: "Sending · Continue",
            allowsAnswer: false,
            select: { _ in },
            steer: {}
        ))
        let inspected = try card.inspect()
        #expect(try inspected.find(text: "Sending · Continue").string() == "Sending · Continue")
        #expect(inspected.findAll(KeycapButton.self).count == 2)
        _ = try inspected.find(viewWithAccessibilityIdentifier: "chat-checkpoint")
    }

    @Test func checkpointCardWrapsReceiptCleanlyWhenNarrowAndPreservesAction() throws {
        let longReceipt = "Held for generation 1 until Machine answers · Continue"
        let restingHost = NSHostingView(rootView: cardView(receipt: nil, allowsAnswer: true, density: .compact, width: 240))
        restingHost.frame = CGRect(x: 0, y: 0, width: 240, height: 320)
        restingHost.layoutSubtreeIfNeeded()
        let restingHeight = restingHost.fittingSize.height

        var cancelled = false
        let wrappedCard = CheckpointCard(question: "Land the checked head?", detail: "review · desktop", answer: .init(
            options: ["Continue", "Hold"],
            receipt: longReceipt,
            allowsAnswer: false,
            select: { _ in },
            steer: {},
            action: ("Cancel", true, { cancelled = true })
        ))
        let wrappedHost = NSHostingView(rootView: wrappedCard.frame(width: 240, alignment: .leading))
        wrappedHost.frame = CGRect(x: 0, y: 0, width: 240, height: 320)
        wrappedHost.layoutSubtreeIfNeeded()
        #expect(wrappedHost.fittingSize.height > restingHeight)

        let inspected = try wrappedCard.inspect()
        #expect(try inspected.find(text: longReceipt).string() == longReceipt)
        try inspected.find(button: "Cancel").tap()
        #expect(cancelled)
    }

    @Test func workCheckpointDockReadsRunWhenDetailStartsEmptyAndPreservesOfflineAndStaleStates() async throws {
        try await withLiveRecordingFixture { store, fixture, transport in
            let item = try #require(store.projection.waiting.first)
            guard case .stop(let stop) = item else {
                Issue.record("Expected a waiting checkpoint")
                return
            }
            let localMachine = try #require(store.localMachineId)
            #expect(stop.machine == localMachine)

            let window = makeOffscreenWindow(width: 720, height: 320)
            defer { window.contentView = nil; window.close() }
            window.contentView = NSHostingView(rootView: WorkCheckpointDock(
                store: store, stop: stop, focusRequest: nil, steer: {}
            ))
            _ = window.measureFrame {}

            let runPosition = try #require(
                store.projection.states[stop.work]?.first {
                    $0.machine == stop.machine && $0.value.primaryRun?.id == stop.checkpoint.runId
                }?.value.primaryRun.map { WorkTreeProjection.RunPosition(machine: stop.machine, status: $0) }
            )
            try await awaitWorkChange { store.runReading(at: runPosition)?.value != nil }
            #expect(await fixture.runReadCount == 1)

            // Hold the reply in `.sending` and verify WorkRunRead does not re-issue `readRun`.
            await transport.setReplyDelay(.milliseconds(60))
            let answerTask = Task { await store.answerCheckpoint("hold", at: stop) }
            try await awaitWorkChange { store.checkpointReply(for: stop)?.state == .sending("hold") }
            _ = window.measureFrame {}
            #expect(await fixture.runReadCount == 1)
            await answerTask.value
            await transport.setReplyDelay(nil)

            // Verify stale checkpoint copy when no longer waiting and no reply is stored.
            let stale = WaitingStop(
                machine: stop.machine,
                work: stop.work,
                checkpoint: try makeCheckpoint(runStepId: "step_stale", generation: 99)
            )
            let staleDock = WorkCheckpointDock(store: store, stop: stale, focusRequest: nil, steer: {})
            #expect(try staleDock.inspect().find(text: "This checkpoint is no longer waiting.").string()
                    == "This checkpoint is no longer waiting.")

            // Verify offline Machine labels options with "Hold answer · …".
            let offlineStop = WaitingStop(
                machine: "offline-machine",
                work: stop.work,
                checkpoint: try makeCheckpoint(runStepId: "step_offline", generation: 7)
            )
            let offlineDock = WorkCheckpointDock(store: store, stop: offlineStop, focusRequest: nil, steer: {})
            #expect(try offlineDock.inspect().find(text: "Hold answer · Continue").string() == "Hold answer · Continue")
        }
    }

    @Test func workComposerStabilizesHasDraftAndBusyObservationFlags() async throws {
        try await withLiveRecordingFixture { store, _, _ in
            let work = try #require(store.projection.waiting.first?.work)
            let area = try #require(store.projection.ancestors(of: work).first)
            let target = WorkSteerTarget(.work(workId: area.id), title: area.title, machine: nil)
            let composer = WorkComposer()

            let hasDraftChanges = OSAllocatedUnfairLock(initialState: 0)
            @MainActor func observeHasDraft() {
                withObservationTracking {
                    _ = composer.hasDraft
                } onChange: {
                    hasDraftChanges.withLock { $0 += 1 }
                }
            }

            observeHasDraft()
            composer.edit("A", to: target)
            #expect(composer.hasDraft)
            #expect(hasDraftChanges.withLock { $0 } == 1)

            observeHasDraft()
            composer.edit("AB", to: target)
            composer.edit("ABC", to: target)
            #expect(composer.hasDraft)
            #expect(hasDraftChanges.withLock { $0 } == 1)

            composer.edit("", to: target)
            #expect(!composer.hasDraft)
            #expect(hasDraftChanges.withLock { $0 } == 2)

            // Busy should flip on .sending and .saved, and stay quiet across .saved -> .steer updates.
            let busyChangesDuringSubmit = OSAllocatedUnfairLock(initialState: 0)
            withObservationTracking {
                _ = composer.busy
            } onChange: {
                busyChangesDuringSubmit.withLock { $0 += 1 }
            }
            composer.edit("Track this steer", to: target)
            await composer.submit(to: store)
            let steerID = try #require(composer.steerID)
            #expect(!composer.busy)
            #expect(busyChangesDuringSubmit.withLock { $0 } == 1)

            let busyChangesDuringTrack = OSAllocatedUnfairLock(initialState: 0)
            withObservationTracking {
                _ = composer.busy
            } onChange: {
                busyChangesDuringTrack.withLock { $0 += 1 }
            }
            let observer = Task { await composer.trackSteer(steerID, from: store) }
            defer { observer.cancel() }
            try await awaitWorkChange { composer.steer != nil }
            #expect(!composer.busy)
            #expect(busyChangesDuringTrack.withLock { $0 } == 0)
        }
    }

    @Test func sessionSteerFiresZeroPreviewRPCsWhileWorkSteerPreviewsAndClearsOnSwitch() async throws {
        try await withLiveRecordingFixture { store, _, transport in
            let work = try #require(store.projection.waiting.first?.work)
            let area = try #require(store.projection.ancestors(of: work).first)
            let session = try #require(store.projection.liveSessions(for: .work(work)).first)
            let sessionSelection = ViewAddress.Place.session(machineId: session.machine, id: session.id)
            let workSelection = ViewAddress.Place.work(area.id)

            await transport.setPreviewDelay(.milliseconds(50))
            await transport.setSendDelay(.milliseconds(50))

            let window = makeOffscreenWindow(width: 720, height: 260)
            defer { window.contentView = nil; window.close() }
            let host = NSHostingView(rootView: WorkSessionComposerView(store: store, selection: sessionSelection))
            window.contentView = host
            _ = window.measureFrame {}

            let composer = store.composer(for: sessionSelection)
            let target = WorkSteerTarget(.session(sessionId: session.id), title: "Session", machine: session.machine)
            composer.edit("Check the diff", to: target)
            _ = window.measureFrame {}

            let submitTask = Task { await composer.submit(to: store) }
            try await awaitWorkChange { composer.busy }
            _ = window.measureFrame {}
            // Draft remains intact until the receipt arrives.
            #expect(composer.draft == "Check the diff")
            await submitTask.value
            try await awaitWorkChange { !composer.busy }
            #expect(composer.draft.isEmpty)
            #expect(composer.steerID?.isEmpty == false)

            // Wait past the simulated 50 ms RTT window to confirm zero .session previewSteer RPCs fired.
            try await Task.sleep(for: .milliseconds(80))
            #expect(await transport.previewCalls.isEmpty)

            // Switching to a .work target fires previewSteer for that work.
            host.rootView = WorkSessionComposerView(store: store, selection: workSelection)
            _ = window.measureFrame {}
            let deadline = ContinuousClock.now + .seconds(5)
            while await !transport.previewCalls.contains(where: { $0.target == .work(workId: area.id) }) {
                try #require(ContinuousClock.now < deadline, "Expected work previewSteer RPC")
                try await Task.sleep(for: .milliseconds(10))
            }
            let countAfterWork = await transport.previewCalls.count
            #expect(countAfterWork >= 1)

            // Switching back to .session fires zero additional previewSteer calls.
            host.rootView = WorkSessionComposerView(store: store, selection: sessionSelection)
            _ = window.measureFrame {}
            try await Task.sleep(for: .milliseconds(80))
            #expect(await transport.previewCalls.count == countAfterWork)

            // Visiting an idle .work target with zero reachable sessions also fires zero previewSteer calls.
            let idleWork = try #require(store.projection.catalog.first {
                store.projection.steerReach(for: $0.id).sessions.isEmpty
            }?.id)
            host.rootView = WorkSessionComposerView(store: store, selection: .work(idleWork))
            _ = window.measureFrame {}
            try await Task.sleep(for: .milliseconds(80))
            #expect(await transport.previewCalls.count == countAfterWork)
        }
    }

    @Test func unconfirmedSteerClearsMatchingDraftAndPreservesNewerDrop() async throws {
        try await withLiveRecordingFixture { store, _, transport in
            let work = try #require(store.projection.waiting.first?.work)
            let area = try #require(store.projection.ancestors(of: work).first)
            let target = WorkSteerTarget(.work(workId: area.id), title: area.title, machine: nil)
            let composer = WorkComposer()
            composer.edit("First note", to: target)

            await transport.setSendDelay(.milliseconds(50))
            await transport.setFailNextSendWithUnconfirmed(true)

            let submit = Task { await composer.submit(to: store) }
            try await awaitWorkChange { composer.busy }
            // Stage a newer drop while the first send is in flight.
            try composer.stage("Follow-up drop", to: target, session: nil, write: nil)
            await submit.value

            guard case .unconfirmed(let text) = composer.receipt else {
                Issue.record("Expected unconfirmed receipt")
                return
            }
            #expect(text == "First note")
            #expect(composer.draft == "Follow-up drop")
            #expect(composer.draftTarget == target)
            #expect(!composer.busy)
        }
    }

    private func cardView(receipt: String?, allowsAnswer: Bool, density: InterfaceDensity, width: CGFloat) -> some View {
        CheckpointCard(question: "Land the checked head?", detail: "review · desktop", answer: .init(
            options: ["Continue", "Hold"],
            receipt: receipt,
            allowsAnswer: allowsAnswer,
            select: { _ in },
            steer: {}
        ))
        .environment(\.interfaceDensity, density)
        .frame(width: width, alignment: .leading)
    }

    private func makeOffscreenWindow(width: CGFloat, height: CGFloat) -> NSWindow {
        _ = NSApplication.shared
        let window = NSWindow(
            contentRect: CGRect(x: 0, y: 0, width: width, height: height),
            styleMask: [.titled, .resizable],
            backing: .buffered,
            defer: false
        )
        window.isReleasedWhenClosed = false
        return window
    }

    private func makeCheckpoint(runStepId: String, generation: UInt64) throws -> Checkpoint {
        let data = try loadFixtureData("contract_machine_state.json")
        let state = try JSONDecoder().decode(MachineState.self, from: data)
        let first = try #require(state.works.first?.checkpoints.first)
        var fields = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(first)) as? [String: Any])
        fields["run_step_id"] = runStepId
        fields["generation"] = generation
        fields["addressee"] = ["kind": "person"]
        fields["options"] = [
            ["value": "continue", "label": "Continue"],
            ["value": "hold", "label": "Hold"],
        ]
        return try JSONDecoder().decode(Checkpoint.self, from: JSONSerialization.data(withJSONObject: fields))
    }

    private func withLiveRecordingFixture(
        _ test: (WorkStore, WorkFixtureTransport, RecordingWorkTransport) async throws -> Void
    ) async throws {
        let fixture = try WorkFixtureTransport()
        let transport = RecordingWorkTransport(base: fixture)
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        try seedWorkCache(await fixture.snapshot(), in: directory)
        let store = WorkStore(transport: transport, directory: directory)
        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitWorkChange {
                store.machines.count == 2 && store.machines.keys.allSatisfy { store.isLive($0) }
            }
            try await test(store, fixture, transport)
        }
    }
}

private actor RecordingWorkTransport: WorkTransport {
    struct PreviewCall: Equatable, Sendable {
        let target: SteerTarget
        let machine: String?
    }

    let base: WorkFixtureTransport
    private(set) var previewCalls: [PreviewCall] = []
    private var previewDelay: Duration?
    private var sendDelay: Duration?
    private var replyDelay: Duration?
    private var failNextSendWithUnconfirmed = false

    init(base: WorkFixtureTransport) {
        self.base = base
    }

    func setPreviewDelay(_ delay: Duration?) { previewDelay = delay }
    func setSendDelay(_ delay: Duration?) { sendDelay = delay }
    func setReplyDelay(_ delay: Duration?) { replyDelay = delay }
    func setFailNextSendWithUnconfirmed(_ fail: Bool) { failNextSendWithUnconfirmed = fail }

    func observeWorkTree(includeEnded: Bool) async -> AsyncThrowingStream<Reading<WorkList>, any Error> {
        await base.observeWorkTree(includeEnded: includeEnded)
    }
    func observeFleet() async -> AsyncThrowingStream<Reading<[MachineReading<MachineState>]>, any Error> {
        await base.observeFleet()
    }
    func localMachine() async throws -> String { await base.localMachine() }
    func attendWork(_ work: WorkId, attended: Bool, requestID: String) async throws -> AttendReceipt {
        try await base.attendWork(work, attended: attended, requestID: requestID)
    }
    func pauseWork(_ work: WorkId, run: RunId) async throws { try await base.pauseWork(work, run: run) }
    func completeWork(_ work: WorkId) async throws { try await base.completeWork(work) }
    func reopenWork(_ work: WorkId) async throws { try await base.reopenWork(work) }
    func stageSessionDraft(session: String, work: WorkId, machine: String, seat: ContinuitySeat, text: String) async throws {
        try await base.stageSessionDraft(session: session, work: work, machine: machine, seat: seat, text: text)
    }
    func workDetail(_ work: WorkId) async throws -> WorkDetail { try await base.workDetail(work) }
    func workProof(_ work: WorkId) async throws -> WorkProof { try await base.workProof(work) }
    func routing(for work: WorkId) async throws -> [ConfigExplain] { try await base.routing(for: work) }
    func usage(for work: WorkId) async throws -> UsageReport? { try await base.usage(for: work) }
    func repositoryUsage(asOf: UnixSeconds) async throws -> RepositoryUsageSeries {
        try await base.repositoryUsage(asOf: asOf)
    }
    func portfolio() async throws -> Portfolio {
        try await base.portfolio()
    }
    func changePortfolio(_ change: PortfolioChange, requestID: String) async throws -> Portfolio {
        try await base.changePortfolio(change, requestID: requestID)
    }
    func continueRun(_ work: WorkId, on machine: String?) async throws {
        await base.continueRun(work, on: machine)
    }
    func harnessCatalog(refresh: Bool) async throws -> HarnessCatalog {
        try await base.harnessCatalog(refresh: refresh)
    }
    func trackerStatus(at directory: String) async throws -> RepoTrackerStatus {
        try await base.trackerStatus(at: directory)
    }
    func setting(_ key: String, in work: WorkId) async throws -> ConfigExplain {
        try await base.setting(key, in: work)
    }
    func setSetting(_ value: String?, for key: String, in work: WorkId) async throws -> ConfigExplain {
        try await base.setSetting(value, for: key, in: work)
    }
    func perform(_ action: WorkspaceAction, workspace: WorkspaceId, on machine: String) async throws -> Workspace {
        try await base.perform(action, workspace: workspace, on: machine)
    }
    func observeFiles(_ workspace: WorkspaceId, on machine: String) async -> AsyncThrowingStream<Reading<TaskFilesRevision>, any Error> {
        await base.observeFiles(workspace, on: machine)
    }
    func run(_ id: RunId, on machine: String) async throws -> Run { try await base.run(id, on: machine) }
    func bindSession(_ id: String, on machine: String, to work: WorkId) async throws {
        try await base.bindSession(id, on: machine, to: work)
    }
    func checkpointOutcome(_ stop: WaitingStop) async throws -> CheckpointOutcome {
        try await base.checkpointOutcome(stop)
    }
    func reply(_ value: String, to target: WaitingStop, requestID: String) async throws -> CheckpointReplyResult {
        if let replyDelay { try await Task.sleep(for: replyDelay) }
        return try await base.reply(value, to: target, requestID: requestID)
    }
    func previewSteer(_ target: SteerTarget, on machine: String?) async throws -> SteerReaders? {
        previewCalls.append(.init(target: target, machine: machine))
        if let previewDelay { try await Task.sleep(for: previewDelay) }
        return try await base.previewSteer(target, on: machine)
    }
    func sendSteer(_ body: String, to target: SteerTarget, task: WorkId?, on machine: String?,
                   delivery: SteerDeliveryMode, requestID: String) async throws -> SteerReceipt {
        if let sendDelay { try await Task.sleep(for: sendDelay) }
        if failNextSendWithUnconfirmed {
            failNextSendWithUnconfirmed = false
            throw ServerError(code: "outcome_unknown", message: "The Machine did not confirm your steer", data: .null)
        }
        return try await base.sendSteer(body, to: target, task: task, on: machine, delivery: delivery, requestID: requestID)
    }
    func observeSteer(_ id: String, on machine: String?) async -> AsyncThrowingStream<Steer, any Error> {
        await base.observeSteer(id, on: machine)
    }
    func retractSteer(_ id: String, on machine: String?, requestID: String) async throws -> SteerRetraction {
        try await base.retractSteer(id, on: machine, requestID: requestID)
    }
    func observeSession(_ id: String, on machine: String) async -> AsyncThrowingStream<Session, any Error> {
        await base.observeSession(id, on: machine)
    }
    func attachment(for session: String, on machine: String) async throws -> WorkTerminalAttachment? {
        try await base.attachment(for: session, on: machine)
    }
    func shellAttachment(_ id: String, in workspace: WorkspaceId, on machine: String, create: Bool) async throws -> WorkTerminalAttachment {
        await base.shellAttachment(id, in: workspace, on: machine, create: create)
    }
    func closeShell(_ id: String, in workspace: WorkspaceId, on machine: String) async throws {
        try await base.closeShell(id, in: workspace, on: machine)
    }
    func openViewer(_ viewer: WorkTerminalViewer, session: String, on machine: String) async throws {
        try await base.openViewer(viewer, session: session, on: machine)
    }
}
#endif
