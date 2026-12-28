import AppKit
import Foundation
import SwiftUI
import Testing
import ViewInspector
@testable import Loopflow

@MainActor
struct HarnessModelSwitcherTests {
    @Test func triggerUsesTheRecordedNameBeforeAndAfterDiscovery() async throws {
        let machine = UUID().uuidString
        let catalog = try catalog()
        let agent = HarnessModel(harness: "codex", model: "gpt-6", harnessLabel: "Codex", label: "Codex · gpt-6")
        let session = TranscriptSession(interactive: true, title: "", skill: nil, endedAt: nil,
                                        agent: agent, modelSwitch: .restartRequired)
        let trigger = HarnessModelSwitcherView(model: SessionChatModel(), session: session,
            switcher: (machine, { _ in catalog }, { _, _ in throw CancellationError() }),
            connected: true, labelStyle: .full)
        func checkName() throws {
            let control = try trigger.inspect().find(viewWithAccessibilityIdentifier: "harness-model-switcher")
            _ = try control.find(text: "Codex")
            _ = try control.find(text: "gpt-6")
            #expect(try control.accessibilityValue().string() == "Codex · gpt-6")
        }
        try checkName()
        await HarnessCatalogStore.shared.load(machine) { _ in catalog }
        try checkName()
    }

    @Test func clearingTheModelFilterHighlightsTheFirstModel() async throws {
        let (picker, _) = try setup(.piOpus, capability: .liveModelSwitch, catalog: filterableHarnessCatalog())
        let (window, host) = CompanionFixture.mount(picker, width: 360, height: 520)
        defer { window.contentView = nil }
        window.layoutIfNeeded()
        let field = try #require(host.firstDescendant(ofType: NSTextField.self) { $0.isEditable })
        try #require(window.makeFirstResponder(field))
        let editor = try #require(field.currentEditor())
        editor.insertText("17")
        try await eventually { picker.selection.highlighted == "pi:model-17" }
        try await host.waitForAX("model-17")
        #expect(host.axElement("model-1") == nil)
        try await host.pressAX("Clear")
        try await host.waitForAX("model-1")
        #expect(picker.selection.highlighted == "pi:model-1")
        #expect(field.stringValue.isEmpty)
    }

    @Test func aLiveChoiceSendsWithoutConfirmation() throws {
        let (picker, writes) = try setup(.piOpus, capability: .liveModelSwitch)
        let canvas = try picker.inspect()
        _ = try canvas.find(text: "live · same process")
        _ = try canvas.find(text: "Not installed")
        picker.handle(.upArrow)
        picker.handle(.return)
        #expect(writes.agents == ["pi:openai/gpt-6"])
        #expect(writes.confirmations == [false])
    }

    @Test(arguments: [false, true])
    func restartConfirmationKeepsTheMenuOpenOnFirstEscape(crossHarness: Bool) throws {
        let (picker, writes) = try crossHarness
            ? setup(.claudeSonnet, capability: .restartRequired, busy: true)
            : setup(.piOpus, capability: .restartRequired)
        let canvas = try picker.inspect()
        _ = try canvas.find(text: "model change restarts")
        _ = try canvas.find(text: "restarts process")
        if crossHarness { _ = try canvas.find(text: "current") }
        picker.handle(crossHarness ? .downArrow : .upArrow)
        picker.handle(.return)
        let confirming = try picker.inspect()
        _ = try confirming.find(text: crossHarness ? "Switches when this turn ends · keeps transcript & draft"
                                                   : "Restarts process · keeps transcript & draft")
        _ = try confirming.find(text: crossHarness ? "Codex · gpt-6" : "Pi · openai/gpt-6")
        #expect(writes.agents.isEmpty)
        picker.handle(.escape)
        #expect(writes.closed == 0)
        #expect(picker.selection.confirming == nil)
        picker.handle(.return)
        picker.handle(.return)
        #expect(writes.agents == [crossHarness ? "codex:gpt-6" : "pi:openai/gpt-6"])
        #expect(writes.confirmations == [true])
        picker.handle(.escape)
        picker.handle(.escape)
        #expect(writes.closed == 1)
    }

    @Test func stoppedSessionPicksAcrossHarnessesAndKeepsDiscoveryErrorsVisible() throws {
        let (picker, writes) = try setup(.claudeOpus, capability: nil)
        let canvas = try picker.inspect()
        _ = try canvas.find(text: "Applies at next start")
        _ = try canvas.find(text: "Antigravity: model discovery timed out")
        try canvas.find(button: "Retry").tap()
        #expect(writes.retries == 1)
        #expect(throws: InspectionError.self) { try canvas.find(text: "restarts process") }
        picker.handle(.upArrow)
        picker.handle(.return)
        #expect(writes.agents == ["pi:openai/gpt-6"])
        #expect(writes.confirmations == [false])
    }

    @Test func catalogCacheKeepsMachineResultsAndRetriesTheFailedMachine() async throws {
        let cache = HarnessCatalogStore()
        let catalog = try catalog()
        var loads: [Bool] = []
        await cache.load("mac") { refresh in loads.append(refresh); return catalog }
        await cache.load("mac") { refresh in loads.append(refresh); return catalog }
        await cache.load("rental") { refresh in
            loads.append(refresh)
            throw RegistryQueryError("Machine unreachable")
        }
        #expect(loads == [false, false])
        #expect(cache.readings["mac"]?.current == catalog)
        #expect(cache.readings["rental"]?.failure == "Machine unreachable")
        await cache.load("rental", refresh: true) { refresh in loads.append(refresh); return catalog }
        #expect(loads == [false, false, true])
        #expect(cache.readings["rental"]?.current == catalog)
    }

    private final class Writes {
        var agents: [String] = []
        var confirmations: [Bool] = []
        var closed = 0
        var retries = 0
    }

    private func setup(_ agent: HarnessModel, capability: ModelSwitchCapability?, busy: Bool = false,
                       catalog: HarnessCatalog? = nil)
        throws -> (HarnessModelPicker, Writes) {
        let writes = Writes()
        let session = TranscriptSession(interactive: true, title: "", skill: nil, endedAt: nil,
                                        agent: agent, modelSwitch: capability)
        let catalog = try catalog ?? self.catalog()
        return (HarnessModelPicker(session: session, busy: busy, catalog: .available(catalog), loading: false,
                                   selection: HarnessModelSelection(), close: { writes.closed += 1 },
                                   retry: { writes.retries += 1 }, pick: { choice, confirmed in
                                       writes.agents.append(choice.id)
                                       writes.confirmations.append(confirmed)
                                   }), writes)
    }

    private func catalog() throws -> HarnessCatalog {
        try JSONDecoder().decode(HarnessCatalog.self, from: loadFixtureData("harness_models.json"))
    }
}
