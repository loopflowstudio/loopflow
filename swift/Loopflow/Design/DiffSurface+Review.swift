import LoopflowDesign

public extension ReviewFile {
    var rows: [DiffSurface.Row] {
        blocks.flatMap { block -> [DiffSurface.Row] in
            if case .hunk(let header) = block {
                return [.init(old: nil, new: nil, text: header)]
            }
            return block.lines.map { line in
                if let cut = line.cut {
                    return .init(old: line.old, new: line.new, text: cut.shown + " …")
                }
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
    private let source: ReviewSelection.Source
    let number: Int

    public init?(_ row: DiffSurface.Row, path: String, oldPath: String?, before: String, after: String?) {
        if let new = row.new {
            guard let after else { return nil }
            number = new
            self.path = path
            source = .diff(side: .new, revision: after)
        } else if let old = row.old {
            number = old
            self.path = oldPath ?? path
            source = .diff(side: .old, revision: before)
        } else {
            return nil
        }
    }

    func matches(_ range: ReviewSelection) -> Bool {
        range.path == path && range.source == source
    }

    func ends(_ range: ReviewSelection) -> Bool {
        matches(range) && range.last == number
    }

    public func isCovered(by ranges: [ReviewSelection]) -> Bool {
        ranges.contains { matches($0) && ($0.first...$0.last).contains(number) }
    }

    @MainActor public func select(in comments: ReviewComments, extend: Bool) {
        comments.select(path: path, source: source, line: number, extend: extend)
    }
}
