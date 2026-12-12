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
