import LoopflowDesign
import SwiftUI

public extension InlineCallout where Actions == EmptyView {
    static var diffTruncation: Self {
        Self("The rest of this diff is too long to show.", tone: .stopped)
    }
}

public extension ReviewFile {
    var rows: [DiffSurface.Row] {
        blocks.flatMap { block -> [DiffSurface.Row] in
            if case .hunk(let header) = block {
                return [.init(old: nil, new: nil, text: header)]
            }
            return block.lines.map { line in
                if let segments = line.segments {
                    return .init(old: line.old, new: line.new, spans: segments.map { ($0.text, $0.changed) })
                }
                return .init(old: line.old, new: line.new, text: line.text)
            }
        }
    }
}

public struct DiffLineAnchor {
    private let path: String
    private let side: ReviewSelection.Side
    private let revision: String
    let number: Int

    public init?(_ row: DiffSurface.Row, path: String, oldPath: String?, before: String, after: String?) {
        if let new = row.new {
            guard let after else { return nil }
            number = new
            self.path = path
            side = .new
            revision = after
        } else if let old = row.old {
            number = old
            self.path = oldPath ?? path
            side = .old
            revision = before
        } else {
            return nil
        }
    }

    func matches(_ range: ReviewSelection) -> Bool {
        range.matches(path: path, side: side, revision: revision)
    }

    func ends(_ range: ReviewSelection) -> Bool {
        matches(range) && range.last == number
    }

    public func isCovered(by ranges: [ReviewSelection]) -> Bool {
        ranges.contains { matches($0) && ($0.first...$0.last).contains(number) }
    }

    @MainActor public func select(in comments: ReviewComments, extend: Bool) {
        comments.select(path: path, side: side, revision: revision, line: number, extend: extend)
    }
}
