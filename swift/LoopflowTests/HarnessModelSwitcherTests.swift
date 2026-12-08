import Foundation
import SwiftUI
import Testing
import ViewInspector
@testable import Loopflow

@MainActor
struct HarnessModelSwitcherTests {
    @Test func aLiveChoiceSendsWithoutConfirmation() throws {
        let (picker, writes) = try setup(harness: "pi", model: "anthropic/opus", capability: .liveModelSwitch)
        let canvas = try picker.inspect()
        _ = try canvas.find(text: "live · same process")
        _ = try canvas.find(text: "current")
        _ = try canvas.find(text: "Not installed")
        picker.handle(.downArrow)
        picker.handle(.return)
        #expect(writes.agents == ["pi:anthropic/sonnet"])
        #expect(writes.confirmations == [false])
    }

    @Test(arguments: [false, true])
    func restartConfirmationKeepsTheMenuOpenOnFirstEscape(crossHarness: Bool) throws {
        let (picker, writes) = try crossHarness
            ? setup(harness: "claude", model: "opus", capability: .restartRequired, busy: true)
            : setup(harness: "pi", model: "anthropic/opus", capability: .restartRequired)
        let canvas = try picker.inspect()
        _ = try canvas.find(text: "model change restarts")
        _ = try canvas.find(text: "restarts process")
        if crossHarness { picker.handle(.downArrow) }
        picker.handle(.downArrow)
        picker.handle(.return)
        let confirming = try picker.inspect()
        _ = try confirming.find(text: crossHarness ? "Switches when this turn ends · keeps transcript & draft"
                                                   : "Restarts process · keeps transcript & draft")
        #expect(writes.agents.isEmpty)
        picker.handle(.escape)
        #expect(writes.closed == 0)
        #expect(picker.selection.confirming == nil)
        picker.handle(.return)
        picker.handle(.return)
        #expect(writes.agents == [crossHarness ? "pi:anthropic/opus" : "pi:anthropic/sonnet"])
        #expect(writes.confirmations == [true])
        picker.handle(.escape)
        picker.handle(.escape)
        #expect(writes.closed == 1)
    }

    @Test func stoppedSessionPicksAcrossHarnessesAndKeepsDiscoveryErrorsVisible() throws {
        let (picker, writes) = try setup(harness: "claude", model: "opus", capability: nil)
        let canvas = try picker.inspect()
        _ = try canvas.find(text: "Applies at next start")
        _ = try canvas.find(text: "Timed out listing models")
        try canvas.find(button: "Retry").tap()
        #expect(writes.retries == 1)
        #expect(throws: InspectionError.self) { try canvas.find(text: "restarts process") }
        picker.handle(.downArrow)
        picker.handle(.downArrow)
        picker.handle(.return)
        #expect(writes.agents == ["pi:anthropic/opus"])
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

    private func setup(harness: String, model: String, capability: ModelSwitchCapability?, busy: Bool = false)
        throws -> (HarnessModelPicker, Writes) {
        let writes = Writes()
        let session = TranscriptSession(interactive: true, title: "", skill: nil, endedAt: nil,
                                        harness: harness, model: model, modelSwitch: capability)
        return (HarnessModelPicker(session: session, busy: busy, catalog: .available(try catalog()), loading: false,
                                   selection: HarnessModelSelection(), close: { writes.closed += 1 },
                                   retry: { writes.retries += 1 }, pick: { choice, confirmed in
                                       writes.agents.append(choice.id)
                                       writes.confirmations.append(confirmed)
                                   }), writes)
    }

    private func catalog() throws -> HarnessCatalog {
        try JSONDecoder().decode(HarnessCatalog.self, from: Data("""
            {"observed_at":\(Int(Date.now.timeIntervalSince1970)), "harnesses":[
              {"harness":"claude","label":"Claude","installed":true,
               "models":[{"id":"opus","label":"Opus"},{"id":"sonnet","label":"Sonnet"}],"models_error":null},
              {"harness":"pi","label":"Pi","installed":true,"model_switch":"live_model_switch",
               "models":[{"id":"anthropic/opus","label":"anthropic/opus","monospace":true},
                         {"id":"anthropic/sonnet","label":"anthropic/sonnet","monospace":true}],"models_error":null},
              {"harness":"agy","label":"Antigravity","installed":true,"models_error":"Timed out listing models"},
              {"harness":"codex","label":"Codex","installed":false,"models_error":null}
            ]}
            """.utf8))
    }
}
