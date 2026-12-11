#if os(macOS)
import Foundation
import SwiftUI
import Testing
import ViewInspector
import os
@testable import Loopflow
@testable import LoopflowMac

@Suite("Empty and failed states", .serialized)
@MainActor
struct EmptyStateTests {
    @Test("A dashboard tile with nothing to press keeps its title on one line")
    func compactStateWithoutActionsKeepsItsTitle() throws {
        let title = try EmptyState(title: "Work unavailable").environment(\.compactPanes, true)
            .inspect().find(text: "Work unavailable")
        #expect(try title.lineLimit() == 1)
        // With a button the slot may drop the title, so the button is what must be there.
        let pressed = try EmptyState(title: "Not started") { Button("Start") {} }.environment(\.compactPanes, true).inspect()
        _ = try pressed.find(button: "Start")
    }

}
#endif
