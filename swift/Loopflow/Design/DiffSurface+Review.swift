import LoopflowDesign

public extension DiffSurface.Row {
    init(_ line: ReviewLine, segments: [ReviewSegment]?) {
        if let cut = line.cut {
            self.init(old: line.old, new: line.new, text: cut.shown + " …")
        } else if let segments {
            self.init(old: line.old, new: line.new, spans: segments.map { Span($0.text, changed: $0.changed) })
        } else {
            self.init(old: line.old, new: line.new, text: line.text)
        }
    }
}
