import Foundation
import SwiftUI
import ViewInspector
import Testing
@testable import Loopflow

/// What a Task offers, for the Mac's Workflow bar and the phone's menu alike.
@Suite("Task actions")
struct TaskActionsTests {
    /// The shared fixture's first row: a moving Task with auto on that Rust would run.
    private func row(lifecycle: String = "idle", auto: Bool = false, refusal: String? = nil, pausing: Bool = false, held: Bool = false) throws -> RoadmapTask {
        let root = try #require(JSONSerialization.jsonObject(with: loadFixtureData("roadmap_snapshot.json")) as? [String: Any])
        var row = try #require(((root["tasks"] as? [String: Any])?["items"] as? [[String: Any]])?.first)
        row["lifecycle"] = lifecycle
        row["selection_states"] = (held ? ["working", "idle"] : [lifecycle == "abandoned" ? "done" : lifecycle]) + (auto ? ["auto"] : [])
        row["run_control"] = ["held": held, "pausing": pausing, "unavailable": refusal.map { $0 as Any } ?? NSNull()]
        return try JSONDecoder().decode(RoadmapTask.self, from: JSONSerialization.data(withJSONObject: row))
    }

    private func work(_ control: WorkflowControl?, breakpoint: (index: Int, blocker: String?)? = nil) throws -> TaskOverview {
        var wire = try #require(JSONSerialization.jsonObject(with: loadFixtureData("task_work.json")) as? [String: Any])
        if let control {
            var graph = try #require(wire["graph"] as? [String: Any])
            graph["control"] = ["action": control.action.rawValue, "label": control.label]
            if let breakpoint {
                let steps = try #require(graph["steps"] as? [[String: Any]])
                let step = try #require(steps[breakpoint.index]["name"] as? String)
                let position = TaskGraph.Position.breakpoint(step: step, arrival: "arr_1", blocker: breakpoint.blocker)
                graph["position"] = try JSONSerialization.jsonObject(with: JSONEncoder().encode(position))
                graph["current_step"] = breakpoint.index
            }
            wire["graph"] = graph
        } else {
            wire["graph"] = NSNull()
        }
        return try JSONDecoder().decode(TaskOverview.self, from: JSONSerialization.data(withJSONObject: wire))
    }

    @MainActor @Test func playRunsOrContinuesTheHeldTask() throws {
        for (action, label, index) in [(WorkflowControl.Action.run, "Run: implement", nil),
                                       (.continue, "Continue", 3)] {
            let row = try row(held: true)
            let work = try work(.init(action: action, label: label), breakpoint: index.map { ($0, nil) })
            let actions = TaskActions(work: work, row: row, execution: nil)
            var arrivals: [String?] = []
            let bar = TaskWorkflowControls(task: row, actions: actions, pending: nil,
                run: { step in
                    #expect(step == nil)
                    arrivals.append(actions.breakpointArrival)
                }, pause: { Issue.record("Play must use the run action") },
                interrupt: {}, toggleAuto: {}, complete: {}) { EmptyView() }
            let primary = try bar.inspect().find(viewWithAccessibilityIdentifier: "task-workflow-primary")
            #expect(!primary.isDisabled())
            try primary.button().tap()
            #expect(arrivals == [index.map { _ in "arr_1" }])
        }
    }

    @MainActor @Test func theTrackGrowsTheCurrentStepIntoTheChipAndJumpsFromTheOthers() throws {
        // The fixture runs implement inside build, the third of four steps.
        let work = try work(.init(action: .pause, label: "build · implement"))
        let row = try row(lifecycle: "moving")
        let actions = TaskActions(work: work, row: row, execution: nil)
        #expect(actions.track.map(\.name) == ["plan", "review-design", "build", "demo"] && actions.chip == 2)
        #expect(actions.steps == ["start", "plan", "review-design", "build"])
        var jumped: [String?] = []
        let bar = try TaskWorkflowControls(task: row, actions: actions, pending: nil, run: { jumped.append($0) },
            pause: { }, interrupt: {}, toggleAuto: {}, complete: {}) { EmptyView() }.inspect()
        _ = try bar.find(text: "build · implement")
        #expect(throws: (any Error).self) { try bar.find(viewWithAccessibilityIdentifier: "task-workflow-step-2") }
        // A running step holds the other steps until it stops.
        #expect(try bar.find(viewWithAccessibilityIdentifier: "task-workflow-step-0").isDisabled())

        let stopped = TaskActions(work: try self.work(.init(action: .run, label: "Run: implement")), row: try self.row(), execution: nil)
        let idle = try TaskWorkflowControls(task: row, actions: stopped, pending: nil, run: { jumped.append($0) },
            pause: { }, interrupt: {}, toggleAuto: {}, complete: {}) { EmptyView() }.inspect()
        let stage = try idle.find(viewWithAccessibilityIdentifier: "task-workflow-step-1")
        _ = try stage.find(text: "review-design")
        try stage.button().tap()
        #expect(jumped == ["review-design"])
        let marker = try idle.find(viewWithAccessibilityIdentifier: "task-workflow-step-3")
        #expect(try marker.find(ViewType.Image.self).actualImage().name() == "person.fill")
        #expect(throws: (any Error).self) { try marker.button() }
        #expect(throws: (any Error).self) { try idle.find(viewWithAccessibilityIdentifier: "task-workflow-move-demo") }
    }

    @MainActor @Test func aReadyBreakpointAccentsPlayAndTheChipUntilHeld() throws {
        let palette = LoopflowPalette.light
        let work = try work(.init(action: .continue, label: "Continue"), breakpoint: (3, nil))
        for held in [false, true] {
            let row = try row(lifecycle: held ? "idle" : "active", held: held)
            let bar = try TaskWorkflowControls(task: row, actions: TaskActions(work: work, row: row, execution: nil),
                pending: nil, run: { _ in }, pause: {}, interrupt: {}, toggleAuto: {}, complete: {}) { EmptyView() }.inspect()
            let play = try bar.find(viewWithAccessibilityIdentifier: "task-workflow-primary").find(ViewType.Image.self)
            #expect(try play.actualImage().name() == "play.fill")
            #expect(try play.foregroundStyleShapeStyle(Color.self) == (held ? palette.text : palette.accentText))
            #expect(try play.background().shape(0).fillShapeStyle(Color.self)
                == (held ? palette.text.opacity(0.08) : palette.accent))
            let chip = try bar.find(viewWithAccessibilityIdentifier: "task-workflow-move").menu().labelView().hStack()
            #expect(try chip.foregroundStyleShapeStyle(Color.self) == (held ? palette.textSecondary : palette.accentInk))
            #expect(try chip.background().shape(0).fillShapeStyle(Color.self)
                == (held ? palette.surfaceMuted : palette.accentInk.opacity(0.12)))
            if !held {
                _ = try chip.find(ViewType.Image.self) { try $0.actualImage().name() == "person.fill" }
            }
        }
    }

    @MainActor @Test func autoUsesGreenRunningControlsAndOutlinesUpcomingMarkers() throws {
        let palette = LoopflowPalette.light
        let work = try work(.init(action: .pause, label: "build · implement"))
        for auto in [false, true] {
            let row = try row(lifecycle: "moving", auto: auto)
            let bar = try TaskWorkflowControls(task: row, actions: TaskActions(work: work, row: row, execution: nil),
                pending: nil, run: { _ in }, pause: {}, interrupt: {}, toggleAuto: {}, complete: {}) { EmptyView() }.inspect()
            let pause = try bar.find(viewWithAccessibilityIdentifier: "task-workflow-primary").find(ViewType.Image.self)
            #expect(try pause.actualImage().name() == "pause.fill")
            #expect(try pause.background().shape(0).fillShapeStyle(Color.self) == (auto ? palette.success : palette.working))
            let earlier = try bar.find(viewWithAccessibilityIdentifier: "task-workflow-step-1")
            #expect(try earlier.find(ViewType.Image.self).actualImage().name() == "person.fill")
            let upcoming = try bar.find(viewWithAccessibilityIdentifier: "task-workflow-step-3")
            #expect(try upcoming.find(ViewType.Image.self).actualImage().name() == (auto ? "person" : "person.fill"))
        }
    }

    @MainActor @Test func aPendingPauseShowsTheHeldGlyph() throws {
        let row = try row(lifecycle: "moving")
        let actions = TaskActions(work: try work(.init(action: .pause, label: "build · implement")), row: row, execution: nil)
        let bar = try TaskWorkflowControls(task: row, actions: actions, pending: PendingChanges.pausing, run: { _ in },
            pause: { }, interrupt: {}, toggleAuto: {}, complete: {}) { EmptyView() }.inspect()
        let primary = try bar.find(viewWithAccessibilityIdentifier: "task-workflow-primary")
        #expect(try primary.find(ViewType.Image.self).actualImage().name() == "pause.fill")
        _ = try bar.find(text: PendingChanges.pausing)
    }

    @Test func aMergedPRKeepsTheStoppedVerifyActionBesideComplete() throws {
        let rows = try JSONDecoder().decode([String: RoadmapTask].self, from: loadFixtureData("task_delivery_rows.json"))
        let row = try #require(rows["pending"])
        let verify = WorkflowControl(action: .run, label: "Run: verify")
        let actions = TaskActions(work: try work(verify), row: row, execution: nil)
        #expect(actions.completeReady && actions.control == verify && actions.primaryRefusal == nil)
    }

    @MainActor @Test func waitingAtLandLeavesAutoAndStartFromAvailable() throws {
        let work = try JSONDecoder().decode(TaskOverview.self, from: loadFixtureData("task_overview.json"))
        let row = try row()
        let bar = TaskWorkflowControls(task: row, actions: TaskActions(work: work, row: row, execution: nil), pending: nil,
            run: { _ in }, pause: { }, interrupt: {}, toggleAuto: {}, complete: {}) { EmptyView() }
        let view = try bar.inspect()
        _ = try view.find(text: "Waiting: land")
        #expect(try view.find(viewWithAccessibilityIdentifier: "task-workflow-primary").isDisabled())
        #expect(try !view.find(viewWithAccessibilityIdentifier: "task-workflow-move-start").isDisabled())
        #expect(try !view.find(viewWithAccessibilityIdentifier: "task-auto").isDisabled())
    }

    @MainActor @Test func pausingDrawsADisabledPauseGlyphAndHidesStopMenuItems() throws {
        // Even before roadmap.runControl.pausing catches up, WorkflowAction.pausing disables primary directly.
        let row = try row(held: true)
        let actions = TaskActions(work: try work(.init(action: .pausing, label: "Pausing: build · implement")),
                                  row: row, execution: nil)
        #expect(actions.control?.action == .pausing)
        let bar = try TaskWorkflowControls(task: row, actions: actions, pending: nil, run: { _ in },
            pause: { Issue.record("Pausing must not trigger pause") },
            interrupt: {}, toggleAuto: {}, complete: {}) { EmptyView() }.inspect()
        let primary = try bar.find(viewWithAccessibilityIdentifier: "task-workflow-primary")
        #expect(try primary.find(ViewType.Image.self).actualImage().name() == "pause.fill")
        #expect(try primary.isDisabled())
        _ = try bar.find(text: "Pausing: build · implement")
        #expect(try bar.find(viewWithAccessibilityIdentifier: "task-workflow-step-0").isDisabled())
        let menu = try bar.find(viewWithAccessibilityIdentifier: "task-workflow-move")
        #expect(throws: (any Error).self) { try menu.find(button: "Interrupt step") }
        #expect(throws: (any Error).self) { try menu.find(button: "Pause") }
    }

    @Test func cleanupBlocksRunAndAnArmedSwitchCanStillTurnOff() throws {
        let actions = TaskActions(work: try work(.init(action: .pausing, label: "Pausing: deliver · land")),
                                  row: try row(auto: true, refusal: "land is finishing", pausing: true, held: true), execution: nil)
        #expect(actions.primaryRefusal == "land is finishing")
        #expect(actions.auto == .on && actions.autoRefusal == nil)
    }

    @Test func defaultGraphSuppliesItsFirstStepBeforeTheTaskTakesItUp() throws {
        let catalog = try JSONDecoder().decode([GraphCatalogEntry].self, from: loadFixtureData("graph_catalog.json"))
        let unstarted = try row(lifecycle: "unstarted")
        let actions = TaskActions(work: try work(nil), row: unstarted, execution: nil, outline: catalog[0].workflow)
        #expect(actions.steps == ["start", "design", "pursue", "xor-route", "queue"])
        #expect(actions.control?.label == "Run: design")
        #expect(!actions.canPause)
        let held = TaskActions(work: try work(nil), row: try row(held: true), execution: nil, outline: catalog[0].workflow)
        #expect(held.control == WorkflowControl(action: .run, label: "Run: design"))
        #expect(TaskActions(work: nil, row: unstarted, execution: nil).control == nil)
    }

    @Test func aRunRefusalStillAllowsTurningAutoOff() throws {
        let work = try work(.init(action: .run, label: "Run: gate"))
        let off = TaskActions(work: work, row: try row(refusal: "checkout missing"), execution: nil)
        #expect(off.primaryRefusal == "checkout missing" && off.autoRefusal == "checkout missing")
        let on = TaskActions(work: work, row: try row(auto: true, refusal: "checkout missing"), execution: nil)
        #expect(on.autoRefusal == nil)
    }

    @Test("The Task reading's auto mark outranks the state its row carries")
    func readingsMark() throws {
        // The fixture's execution has auto off, set by a person.
        let execution = try JSONDecoder().decode(TaskExecution.self, from: loadFixtureData("task_checkout.json"))
        #expect(TaskActions(work: try work(nil), row: try row(auto: true), execution: execution).auto == .off)
    }

    @MainActor @Test func aBlockedBreakpointInAComposedStageShowsTheReasonOnce() throws {
        let row = try row(lifecycle: "active")
        let blocker = "Choose a layout"
        let work = try work(.init(action: .wait, label: "Blocked: review-design"), breakpoint: (1, blocker))
        let actions = TaskActions(work: work, row: row, execution: nil)
        let bar = try TaskWorkflowControls(task: row, actions: actions, pending: nil,
            run: { _ in }, pause: { }, interrupt: {}, toggleAuto: {}, complete: {}) { EmptyView() }.inspect()
        let track = try bar.find(viewWithAccessibilityIdentifier: "task-workflow-track")
        _ = try track.find(text: "Blocked: review-design")
        _ = try bar.find(text: blocker)
        #expect(throws: (any Error).self) { try track.find(text: blocker) }
        #expect(throws: (any Error).self) { try bar.find(viewWithAccessibilityIdentifier: "task-workflow-primary") }
    }

    @MainActor @Test func aHeldBlockedBreakpointStillShowsTheBlocker() throws {
        let row = try row(held: true)
        let work = try work(.init(action: .wait, label: "Blocked: demo"), breakpoint: (3, "Choose a layout"))
        let actions = TaskActions(work: work, row: row, execution: nil)
        #expect(actions.breakpointArrival == "arr_1")
        let bar = try TaskWorkflowControls(task: row, actions: actions, pending: nil,
            run: { _ in }, pause: {}, interrupt: {}, toggleAuto: {}, complete: {}) { EmptyView() }.inspect()
        _ = try bar.find(text: "Choose a layout")
        #expect(throws: (any Error).self) { try bar.find(viewWithAccessibilityIdentifier: "task-workflow-primary") }
    }
}
