#if os(macOS)
import LoopflowDesign
import SwiftUI
import Testing
import ViewInspector
import os
@testable import Loopflow
@testable import LoopflowMac

@Suite("Empty and failed states", .serialized)
@MainActor
struct StateViewTests {
    @Test(arguments: [false, true])
    func failedReadSeparatesGuidanceFromDiagnosticsAndRetries(hasContent: Bool) throws {
        let bytes = "rpc: EOF\n  /tmp/worker.sock"
        let guidance = "Check the connection."
        let failure = FailureText(RegistryQueryError(sentence: guidance, machine: bytes))
        let reading = Reading<String>.unavailable(lastGood: hasContent ? "Last good" : nil, reason: failure)
        var attempts = 0
        let view = try ReadingView(reading, loading: "Loading", unavailable: "Read failed",
                                   retry: { attempts += 1 }) { Text($0) }.inspect()
        if hasContent { _ = try view.find(text: "Last good") }
        #expect(try view.find(text: guidance).attributes().font() == (hasContent ? Typography.meta : Typography.text))
        #expect(try view.find(text: bytes).attributes().font() == Typography.mono)
        try view.find(button: "Retry").tap()
        #expect(attempts == 1)
    }

    @Test("A dashboard tile with nothing to press keeps its title on one line")
    func compactStateWithoutActionsKeepsItsTitle() throws {
        let title = try StateView("Work unavailable", compact: true)
            .inspect().find(text: "Work unavailable")
        #expect(try title.lineLimit() == 1)
        // With a button the slot may drop the title, so the button is what must be there.
        let pressed = try StateView("Not started", compact: true) { Button("Start") {} }.inspect()
        _ = try pressed.find(button: "Start")
    }

}
#endif
