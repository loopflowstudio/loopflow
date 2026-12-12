#if os(macOS)
import Foundation
@testable import LoopflowDesign
import Testing
@testable import Loopflow
@testable import LoopflowMac

@Suite("Pane resizing")
@MainActor
struct PaneResizeTests {
    @Test("Drag snaps near either golden proportion and moves freely elsewhere")
    func goldenSnapping() {
        let sizing = SplitSizing(extent: 1000, firstMinimum: 240, secondMinimum: 240)
        #expect(sizing.snapTarget(for: 0.625) == SplitSizing.goldenRatio)
        #expect(sizing.snapTarget(for: 0.375) == 1 - SplitSizing.goldenRatio)
        #expect(sizing.snapTarget(for: 0.65) == nil)
        #expect(sizing.snapTarget(for: 0.5) == nil)
    }

    @Test("Both sides keep their minimum size; snapping cannot override it")
    func boundedResizing() {
        let sizing = SplitSizing(extent: 1000, firstMinimum: 400, secondMinimum: 300)
        #expect(abs(sizing.constrain(-1) * 1000 - 3 - 400) < 0.001)
        #expect(abs((1 - sizing.constrain(2)) * 1000 - 3 - 300) < 0.001)
        #expect(sizing.snapTarget(for: sizing.constrain(0.382)) == nil)
        #expect(sizing.constrain(0.382) > 0.382)
    }

    @Test("Nested panes contribute minimum size and small windows shrink both sides to fit")
    func nestedAndSmallLayouts() {
        let leaf = LayoutNode.leaf("pane")
        let columns = LayoutNode.split(.vertical, first: leaf, second: leaf, ratio: 0.618)
        let rows = LayoutNode.split(.horizontal, first: columns, second: leaf, ratio: 0.618)
        #expect(rows.minimumPaneSize == CGSize(width: 486, height: 286))
        let sizing = SplitSizing(extent: 300, firstMinimum: columns.minimumPaneSize.width, secondMinimum: 240)
        let left = sizing.constrain(0.1), right = sizing.constrain(0.9)
        #expect(abs(left - right) < 0.001)
        let first = 300 * left - sizing.divider / 2
        let second = 300 * (1 - left) - sizing.divider / 2
        #expect(first > 0 && second > 0)
        #expect(abs(first + second + sizing.divider - 300) < 0.001)
        #expect(abs(first / second - 486.0 / 240.0) < 0.001)
        #expect(SplitSizing(extent: 0, firstMinimum: 240, secondMinimum: 240).constrain(0.618) == 0.5)
    }
}
#endif
