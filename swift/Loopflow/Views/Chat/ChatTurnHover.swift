import Observation
import SwiftUI

/// One pointer envelope per turn, split across the flat lazy scroll targets.
/// Only the action slots read this state. Crossing items in the same turn does
/// not publish a new turn, and scrolling needs a fresh pointer motion to rearm.
@MainActor
@Observable
final class ChatTurnHover {
    private(set) var turn: ChatItemKey?
    @ObservationIgnored private var row: ChatTimelineProjection.Row.ID?
    @ObservationIgnored private var scrolling = false
    @ObservationIgnored private var awaitsMotion = false

    func scrolling(_ active: Bool) {
        scrolling = active
        if active { dismiss() }
    }

    func dismiss() {
        awaitsMotion = true
        row = nil
        if turn != nil { turn = nil }
    }

    func enter(_ row: ChatTimelineProjection.Row.ID, turn: ChatItemKey, moved: Bool) {
        guard !scrolling, moved || !awaitsMotion else { return }
        awaitsMotion = false
        self.row = row
        if self.turn != turn { self.turn = turn }
    }

    func exit(_ row: ChatTimelineProjection.Row.ID) {
        guard self.row == row else { return }
        self.row = nil
        Task { @MainActor in
            // An adjacent region may report its entry immediately after exit.
            if self.row == nil && turn != nil { turn = nil }
        }
    }
}
