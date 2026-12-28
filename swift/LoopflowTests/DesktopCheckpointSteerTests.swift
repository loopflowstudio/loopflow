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
        try await withLiveFixture { workWindow, fixture in
            let item = try #require(workWindow.store.projection.waiting.first)
            guard case .stop(let stop) = item else {
                Issue.record("Expected a waiting checkpoint")
                return
            }
            let localMachine = try #require(workWindow.store.localMachineId)
            #expect(stop.machine == localMachine)

            let window = makeOffscreenWindow(width: 720, height: 320)
            defer { window.contentView = nil; window.close() }
            window.contentView = NSHostingView(rootView: WorkCheckpointDock(
                store: workWindow.store, notices: workWindow.notices, stop: stop, focusRequest: nil, steer: {}
            ))
            _ = window.measureFrame {}

            let runPosition = try #require(
                workWindow.store.projection.states[stop.work]?.first {
                    $0.machine == stop.machine && $0.value.primaryRun?.id == stop.checkpoint.runId
                }?.value.primaryRun.map { WorkTreeProjection.RunPosition(machine: stop.machine, status: $0) }
            )
            try await awaitWorkChange { workWindow.store.runReading(at: runPosition)?.value != nil }
            #expect(await fixture.runReadCount == 1)

            await fixture.beforeCheckpointReply {
                #expect(workWindow.store.checkpointReply(for: stop)?.state == .sending("hold"))
                _ = window.measureFrame {}
                #expect(await fixture.runReadCount == 1)
            }
            await workWindow.store.answerCheckpoint("hold", at: stop, notices: workWindow.notices)
            #expect(await fixture.checkpointWrites == [stop.answerRequest("hold")])

            // Verify stale checkpoint copy when no longer waiting and no reply is stored.
            let stale = WaitingStop(
                machine: stop.machine,
                work: stop.work,
                checkpoint: try makeCheckpoint(runStepId: "step_stale", generation: 99)
            )
            let staleDock = WorkCheckpointDock(store: workWindow.store, notices: workWindow.notices, stop: stale, focusRequest: nil, steer: {})
            #expect(try staleDock.inspect().find(text: "This checkpoint is no longer waiting.").string()
                    == "This checkpoint is no longer waiting.")

            // Verify offline Machine labels options with "Hold answer · …".
            let offlineStop = WaitingStop(
                machine: "offline-machine",
                work: stop.work,
                checkpoint: try makeCheckpoint(runStepId: "step_offline", generation: 7)
            )
            let offlineDock = WorkCheckpointDock(store: workWindow.store, notices: workWindow.notices, stop: offlineStop, focusRequest: nil, steer: {})
            #expect(try offlineDock.inspect().find(text: "Hold answer · Continue").string() == "Hold answer · Continue")
        }
    }

    private func lineNote() -> ReviewComment {
        let range = ReviewSelection(path: "main.swift", side: .new, revision: "head", first: 2, last: 2)
        return ReviewComment(selection: range, text: "Check the retry", anchor: ["retry()"])
    }

    @Test(.timeLimit(.minutes(1)))
    func steerButtonSendsNotesAloneAndTakeBackClearsOnlyItsDelivery() async throws {
        try await withLiveFixture { window, transport in
            let projection = window.store.projection
            let area = try #require(projection.catalog.first { $0.work.shortName == "delivery" }?.id)
            let selection = ViewAddress.Place.work(area)
            #expect(projection.chatSessions(for: selection).isEmpty)
            let composer = window.composer(for: selection)
            let field = WorkSessionComposerView(window: window, selection: selection)
            let comments = window.deck.reviewQueues[area]
            comments.items = [lineNote()]
            comments.insert(route: .terminal) { _ in true }
            let note = lineNote()
            comments.items = [note]
            comments.syncPage(path: "plan", buildID: "1", state: .null, items: ["Keep both"])
            let body = ReviewComment.message(comments.items)
            let count = "2 notes go with your next message"
            _ = try field.inspect().find(text: count)
            #expect(!composer.hasDraft)
            await transport.beforeSteerReply {
                #expect(comments.items.isEmpty)
                #expect(comments.sent.map(\.route) == [.terminal])
                try await window.stageDrop(.text("Next draft"), onto: area)
            }
            let send = try field.inspect().find(ViewType.Button.self, where: {
                (try? $0.accessibilityLabel().string()) == "Steer"
            })
            try send.tap()
            try await awaitWorkChange { composer.steerID != nil }
            #expect(composer.draft == "Next draft")
            #expect((try? field.inspect().find(text: count)) == nil)
            #expect(comments.sent.last?.note == note)
            let id = try #require(composer.steerID)
            let observer = Task { await composer.trackSteer(id, from: window) }
            defer { observer.cancel() }
            try await awaitWorkChange { composer.steer != nil }
            #expect(composer.steer?.body == body)
            await composer.retract(through: window)
            try await awaitWorkChange { composer.steer?.retractedAt != nil }
            #expect(comments.sent.map(\.route) == [.terminal])
            #expect(comments.items.isEmpty)
        }
    }

    @Test func idleSteerCountsNotesWithoutEnablingSendOrShowingThemInTheReceiptSlot() async throws {
        try await withLiveFixture { window, _ in
            let projection = window.store.projection
            let idle = try #require(projection.catalog.first { projection.steerReach(for: $0.id).sessions.isEmpty }?.id)
            window.deck.reviewQueues[idle].items = [lineNote()]
            let field = WorkSessionComposerView(window: window, selection: .work(idle))
            let count = "1 note goes with your next message"
            _ = try field.inspect().find(text: count)
            let send = try field.inspect().find(ViewType.Button.self, where: {
                (try? $0.accessibilityLabel().string()) == "Steer"
            })
            #expect(send.isDisabled())
            let footer = WorkSessionComposerView(window: window, selection: .work(idle), showsField: false)
            #expect((try? footer.inspect().find(text: count)) == nil)
        }
    }

    @Test func steerValidatesImagesAndCombinedByteLimitBeforeDraining() async throws {
        try await withLiveFixture { window, _ in
            let work = try #require(window.store.projection.waiting.first?.work)
            let target = WorkSteerTarget(.work(workId: work), title: "Review", machine: nil)
            let composer = window.composer(for: .work(work))
            let comments = window.deck.reviewQueues[work]
            let note = lineNote()
            comments.items = [note]
            comments.syncPage(path: "plan", buildID: "1", state: .null, items: ["#1"],
                              composites: [.init(name: "marked.png", data: Data([1]))])
            composer.edit("Check", to: target)
            let pending = comments.items
            await composer.submit(to: window, target: target, including: comments)
            #expect(window.notices.current?.text == "Marked images need a Session checkout.")
            #expect(comments.items == pending && comments.hasComposites)
            #expect(composer.draft == "Check" && composer.receipt == nil)

            comments.syncPage(path: "plan", buildID: "1", state: .null, items: [])
            let text = String(repeating: "é", count: WorkDrop.textLimit / 2)
            composer.edit(text, to: target)
            await composer.submit(to: window, target: target, including: comments)
            #expect(window.notices.current?.text == WorkDrop.Failure.tooLarge.localizedDescription)
            #expect(composer.draft == text && composer.receipt == nil)
            #expect(comments.items == [note] && comments.deliveries.isEmpty)
        }
    }

    @Test(arguments: ["unavailable", "outcome_unknown"])
    func failedSteerPreservesTheNextDropAndOnlyRestoresRefusedNotes(_ code: String) async throws {
        try await withLiveFixture { window, transport in
            let work = try #require(window.store.projection.waiting.first?.work)
            let target = WorkSteerTarget(.work(workId: work), title: "Review", machine: nil)
            let composer = window.composer(for: .work(work))
            let comments = window.deck.reviewQueues[work]
            comments.items = [lineNote()]
            composer.edit("Check", to: target)
            let body = "Check\n\n" + ReviewComment.message(comments.items)
            await transport.beforeSteerReply {
                try composer.stage("Next", to: target)
                throw ServerError(code: code, message: "Unavailable", data: .null)
            }
            await composer.submit(to: window, target: target, delivery: .afterTurn, including: comments)
            #expect(comments.items.isEmpty && comments.deliveries.isEmpty)
            #expect(composer.draftTarget == target)
            if code == "unavailable" {
                #expect(composer.draft == body + "\n\nNext")
                #expect(composer.receipt == nil)
            } else {
                guard case .unconfirmed(let text) = composer.receipt else {
                    Issue.record("Expected an unconfirmed Steer")
                    return
                }
                #expect(text == body)
                #expect(composer.draft == "Next")
            }
        }
    }

    @Test func workComposerStabilizesHasDraftAndBusyObservationFlags() async throws {
        try await withLiveFixture { workWindow, _ in
            let work = try #require(workWindow.store.projection.waiting.first?.work)
            let area = try #require(workWindow.store.projection.ancestors(of: work).first)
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
            await composer.submit(to: workWindow, target: target)
            let steerID = try #require(composer.steerID)
            #expect(!composer.busy)
            #expect(busyChangesDuringSubmit.withLock { $0 } == 1)

            let busyChangesDuringTrack = OSAllocatedUnfairLock(initialState: 0)
            withObservationTracking {
                _ = composer.busy
            } onChange: {
                busyChangesDuringTrack.withLock { $0 += 1 }
            }
            let observer = Task { await composer.trackSteer(steerID, from: workWindow) }
            defer { observer.cancel() }
            try await awaitWorkChange { composer.steer != nil }
            #expect(!composer.busy)
            #expect(busyChangesDuringTrack.withLock { $0 } == 0)
        }
    }

    @Test func sessionSteerFiresZeroPreviewRPCsWhileWorkSteerPreviewsAndClearsOnSwitch() async throws {
        try await withLiveFixture { workWindow, transport in
            let work = try #require(workWindow.store.projection.waiting.first?.work)
            let area = try #require(workWindow.store.projection.ancestors(of: work).first)
            let session = try #require(workWindow.store.projection.liveSessions(for: .work(work)).first)
            let sessionSelection = ViewAddress.Place.session(machineId: session.machine, id: session.id)
            let workSelection = ViewAddress.Place.work(area.id)

            let window = makeOffscreenWindow(width: 720, height: 260)
            defer { window.contentView = nil; window.close() }
            let host = NSHostingView(rootView: WorkSessionComposerView(window: workWindow, selection: sessionSelection))
            window.contentView = host
            _ = window.measureFrame {}

            let composer = workWindow.composer(for: sessionSelection)
            let target = WorkSteerTarget(.session(sessionId: session.id), title: "Session", machine: session.machine)
            composer.edit("Check the diff", to: target)
            _ = window.measureFrame {}

            await transport.beforeSteerReply {
                #expect(composer.busy)
                _ = window.measureFrame {}
                #expect(composer.draft == "Check the diff")
            }
            await composer.submit(to: workWindow, target: target)
            #expect(!composer.busy)
            #expect(composer.draft.isEmpty)
            #expect(composer.steerID?.isEmpty == false)

            try await Task.sleep(for: .milliseconds(80))
            #expect(await transport.previewCalls.isEmpty)

            // Switching to a .work target fires previewSteer for that work.
            host.rootView = WorkSessionComposerView(window: workWindow, selection: workSelection)
            _ = window.measureFrame {}
            let deadline = ContinuousClock.now + .seconds(5)
            while await !transport.previewCalls.contains(.work(workId: area.id)) {
                try #require(ContinuousClock.now < deadline, "Expected work previewSteer RPC")
                try await Task.sleep(for: .milliseconds(10))
            }
            let countAfterWork = await transport.previewCalls.count
            #expect(countAfterWork >= 1)

            // Switching back to .session fires zero additional previewSteer calls.
            host.rootView = WorkSessionComposerView(window: workWindow, selection: sessionSelection)
            _ = window.measureFrame {}
            try await Task.sleep(for: .milliseconds(80))
            #expect(await transport.previewCalls.count == countAfterWork)

            // Visiting an idle .work target with zero reachable sessions also fires zero previewSteer calls.
            let idleWork = try #require(workWindow.store.projection.catalog.first {
                workWindow.store.projection.steerReach(for: $0.id).sessions.isEmpty
            }?.id)
            host.rootView = WorkSessionComposerView(window: workWindow, selection: .work(idleWork))
            _ = window.measureFrame {}
            try await Task.sleep(for: .milliseconds(80))
            #expect(await transport.previewCalls.count == countAfterWork)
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
}
#endif
