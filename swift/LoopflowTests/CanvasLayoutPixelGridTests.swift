#if os(macOS)
import CoreGraphics
import LoopflowDesign
import Testing

struct CanvasLayoutPixelGridTests {
    @Test(arguments: InterfaceDensity.allCases, [nil, 0.38, 0.5, 0.618, 0.83] as [Double?])
    func dockAndSessionsTileEveryWidth(density: InterfaceDensity, ratio: Double?) throws {
        for width in 840...2600 {
            let bounds = CGRect(x: 0, y: 0, width: width, height: 733)
            let layout = CanvasLayout(size: bounds.size, density: density, focused: .conversation,
                                      zoomed: false, sessionCount: 2, primarySplitRatio: ratio,
                                      sessionSplitRatio: 0.437, shellHeightRatio: 0.35)
            let tiles = Array(layout.frames.values) + layout.dividers.values.map(\.frame)
            try #require(tiles.allSatisfy { $0 == $0.integral && bounds.contains($0) }, "\(tiles)")
            try #require(layout.dividers.allSatisfy { seam, divider in
                (seam == .shell ? divider.frame.height : divider.frame.width) == Spacing.gutter
            })
            for (i, tile) in tiles.enumerated() {
                try #require(tiles.prefix(i).allSatisfy { tile.intersection($0).isEmpty })
            }
            try #require(tiles.reduce(0) { $0 + $1.width * $1.height } == bounds.width * bounds.height)
        }
    }

    @Test func fractionalOuterEdgesStayWithTheTrailingPane() {
        let size = CGSize(width: 901.5, height: 701.5)
        let layout = CanvasLayout(size: size, density: .compact, focused: .conversation,
                                  zoomed: false, sessionCount: 1, primarySplitRatio: 0.5,
                                  sessionSplitRatio: 0.5, shellHeightRatio: 0.5)
        #expect(layout.frames[.conversation]?.size == CGSize(width: 448, height: 348))
        #expect(layout.frames[.companion]?.maxX == size.width)
        #expect(layout.frames[.shell]?.maxY == size.height)
    }
}
#endif
