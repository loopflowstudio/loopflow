import SwiftUI
import XCTest
import UIKit
@testable import Loopflow

extension WorkActionsTests {
    func testLivePlainNotice() async throws {
        let center = NoticeCenter()
        let notice = Notice("Rewrite the pairing handshake so a second Mac reconnects cleanly couldn't be completed: There are open children.")
        center.post(notice)
        let posted = center.posted
        try await capture(NoticeView(center: center).padding(.horizontal, 12), name: "live") { window in
            let press = NoticeTouchHoldRecognizer()
            window.addGestureRecognizer(press)
            let point = window.convert(CGPoint(x: window.bounds.midX, y: window.bounds.maxY - window.safeAreaInsets.bottom - 60), to: window.screen.coordinateSpace)
            let start = ContinuousClock.now
            print("BEGIN-NOTICE-TOUCH", Int(point.x), Int(point.y))
            try await Self.until { press.state == .began || press.state == .changed }
            print("NOTICE-RESULT press", press.location(in: window), start.duration(to: .now), center.event != nil)
            try await Task.sleep(for: .seconds(6.25))
            print("NOTICE-RESULT held", center.event != nil, center.posted, press.state.rawValue)
            XCTAssertEqual(center.event?.id, notice.id)
            XCTAssertEqual(center.posted, posted)
            try await Self.until { center.posted == posted + 1 }
            let released = ContinuousClock.now
            try await Task.sleep(for: .seconds(5.5))
            XCTAssertEqual(center.event?.id, notice.id)
            try await Self.until { center.event == nil }
            print("NOTICE-RESULT expired after release", released.duration(to: .now))
        }
    }
}
