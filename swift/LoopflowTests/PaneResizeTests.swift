#if os(macOS)
@testable import LoopflowDesign
import Testing

@Suite("Pane resizing")
@MainActor
struct PaneResizeTests {
    @Test("Drag snaps near either golden proportion and moves freely elsewhere")
    func goldenSnapping() {
        let sizing = SplitSizing(extent: 1000)
        #expect(sizing.snapTarget(for: 0.625) == SplitSizing.goldenRatio)
        #expect(sizing.snapTarget(for: 0.375) == 1 - SplitSizing.goldenRatio)
        #expect(sizing.snapTarget(for: 0.65) == nil)
        #expect(sizing.snapTarget(for: 0.5) == nil)
    }

    @Test("Both sides keep their minimum size; snapping cannot override it")
    func boundedResizing() {
        let sizing = SplitSizing(extent: 600)
        #expect(abs(sizing.leadingWidth(at: sizing.constrain(-1)) - 240) < 0.001)
        #expect(abs(sizing.leadingWidth(at: sizing.constrain(2)) - 354) < 0.001)
        #expect(sizing.snapTarget(for: sizing.constrain(0.382)) == nil)
    }

    @Test func narrowWindowShrinksBothPanesEqually() {
        let sizing = SplitSizing(extent: 300)
        #expect(sizing.constrain(0.1) == 0.5 && sizing.constrain(0.9) == 0.5)
        #expect(2 * sizing.leadingWidth(at: 0.5) + sizing.divider == 300)
        #expect(SplitSizing(extent: 0).constrain(0.618) == 0.5)
    }
}
#endif
