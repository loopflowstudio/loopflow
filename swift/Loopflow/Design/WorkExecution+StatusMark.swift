import LoopflowDesign

public extension WorkExecution {
    var statusMark: StatusDot.Mark {
        switch status {
        case .waiting: .filled(.warning)
        case .working: .hollow
        case .stopped: failed ? .filled(.failure) : .muted
        case .idle: .none
        }
    }
}

public extension QueuedCompletion {
    var tone: WorkTone? { status == .failed ? .warning : nil }
    var fact: MetaLine.Fact { .init(word, tone: tone, priority: 1) }
}
