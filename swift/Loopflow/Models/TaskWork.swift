import Foundation

extension Collection where Element == TaskSession {
    /// Task inventory is in creation order. Show newest active Sessions first,
    /// then ended Sessions by their recorded completion.
    public func headlessSessions(forMenu: Bool = false) -> [TaskSession] {
        let headless = reversed().filter { !$0.interactive }
        let active = headless.filter { $0.completedAt == nil }
        let ended = headless.compactMap { session in session.completedAt.map { (session, $0) } }
            .sorted { $0.1 > $1.1 }
        return active + ended.prefix(forMenu ? 5 : ended.count).map(\.0)
    }
}

/// The primary workflow button, read with the saved Graph cursor.
public struct WorkflowControl: Codable, Sendable, Hashable {
    public enum Action: String, Codable, Sendable {
        case run, `continue`, pause, pausing, wait, done
    }

    public let action: Action
    public let label: String
}

/// The graph a Task took up and where the Task stands on it. A breakpoint is
/// where a person takes part in the Task conversation. `start` and `end` are implicit.
public struct TaskGraph: Codable, Sendable, Equatable {
    /// `at` waits at `start`, `end`, a landing wait, or a legacy unconverted stop.
    /// `breakpoint` is parked at a Graph breakpoint for a specific arrival.
    /// `run` is a `lf task run` carrying the Task on from `step`, running `at`; one no
    /// longer running stopped, and the next `lf task run` starts it again at `at`.
    public enum Position: Codable, Sendable, Equatable {
        case at(step: String)
        case breakpoint(step: String, arrival: String, blocker: String?)
        case run(step: String, at: String, lfProcessId: String, running: Bool)

        enum CodingKeys: String, CodingKey {
            case kind, step, at, running, arrival, blocker
            case lfProcessId = "lf_process_id"
        }

        public init(from decoder: Decoder) throws {
            let container = try decoder.container(keyedBy: CodingKeys.self)
            switch try container.decode(String.self, forKey: .kind) {
            case "at":
                self = .at(step: try container.decode(String.self, forKey: .step))
            case "breakpoint":
                self = .breakpoint(step: try container.decode(String.self, forKey: .step),
                                   arrival: try container.decode(String.self, forKey: .arrival),
                                   blocker: try container.decode(String?.self, forKey: .blocker))
            case "run":
                self = .run(
                    step: try container.decode(String.self, forKey: .step),
                    at: try container.decode(String.self, forKey: .at),
                    lfProcessId: try container.decode(String.self, forKey: .lfProcessId),
                    running: try container.decode(Bool.self, forKey: .running))
            case let kind:
                throw DecodingError.dataCorruptedError(
                    forKey: .kind, in: container, debugDescription: "unknown graph position \(kind)")
            }
        }

        public func encode(to encoder: Encoder) throws {
            var container = encoder.container(keyedBy: CodingKeys.self)
            switch self {
            case .at(let step):
                try container.encode("at", forKey: .kind)
                try container.encode(step, forKey: .step)
            case .breakpoint(let step, let arrival, let blocker):
                try container.encode("breakpoint", forKey: .kind)
                try container.encode(step, forKey: .step)
                try container.encode(arrival, forKey: .arrival)
                try container.encode(blocker, forKey: .blocker)
            case .run(let step, let at, let lfProcessId, let running):
                try container.encode("run", forKey: .kind)
                try container.encode(step, forKey: .step)
                try container.encode(at, forKey: .at)
                try container.encode(lfProcessId, forKey: .lfProcessId)
                try container.encode(running, forKey: .running)
            }
        }

        /// Where the Task waits, or the step its run left.
        public var step: String {
            switch self {
            case .at(let step), .breakpoint(let step, _, _), .run(let step, _, _, _): step
            }
        }
    }

    /// One top-level step of the Graph, as the workflow line shows it.
    public struct Step: Codable, Sendable, Hashable {
        public enum Kind: String, Codable, Sendable, Hashable {
            case stage
            case stageWithBreakpoint = "stage_with_breakpoint"
            case breakpoint
        }

        public let name: String
        public let kind: Kind
    }

    public static let start = "start"
    public static let end = "end"

    public let name: String
    public let control: WorkflowControl
    /// Every breakpoint in order, including composed Graphs and XOR paths.
    public let breakpoints: [String]
    public let position: Position
    /// The Graph's top-level steps in order.
    public let steps: [Step]
    /// The index in `steps` of the step the Task stands in; `nil` at `start` and `end`.
    public let currentStep: Int?
    /// Where the Task stands, in Rust's words: "build is running implement.
    /// You are next needed at after-ship-review."
    public let sentence: String

    enum CodingKeys: String, CodingKey {
        case name, control, breakpoints, position, steps, sentence
        case currentStep = "current_step"
    }
}

extension TaskGraph {
    // In an extension so the memberwise initializer stays.
    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.init(
            name: try container.decode(String.self, forKey: .name),
            control: try container.decode(WorkflowControl.self, forKey: .control),
            breakpoints: try container.decode([String].self, forKey: .breakpoints),
            position: try container.decode(Position.self, forKey: .position),
            steps: try container.decode([Step].self, forKey: .steps),
            currentStep: try container.decode(Int?.self, forKey: .currentStep),
            sentence: try container.decode(String.self, forKey: .sentence))
    }
}

public struct TaskSession: Codable, Sendable, Hashable, Identifiable {
    public let id: String
    public let title: String
    public let interactive: Bool
    /// Graph process of the Graph whose step opened the current input.
    public let graphLfProcessId: String?
    public let completedAt: Int64?

    public var transcriptSession: TranscriptSession {
        TranscriptSession(interactive: interactive, title: title, skill: nil, endedAt: completedAt.map(UnixSeconds.init(rawValue:)),
            harness: nil, model: nil, modelSwitch: nil)
    }

    enum CodingKeys: String, CodingKey {
        case id, title, interactive
        case graphLfProcessId = "graph_lf_process_id"
        case completedAt = "completed_at"
    }
}

extension TaskSession {
    /// An unfinished Session as `session.ls` lists it.
    public init(_ record: SessionRecord) {
        self.init(id: record.id, title: record.title, interactive: record.interactive,
                  graphLfProcessId: nil, completedAt: nil)
    }

    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        id = StructuredIdentity.session(try values.decode(String.self, forKey: .id))
        title = try values.decode(String.self, forKey: .title)
        interactive = try values.decode(Bool.self, forKey: .interactive)
        graphLfProcessId = (try values.decodeIfPresent(String.self, forKey: .graphLfProcessId)).map { StructuredIdentity.uuid($0) }
        completedAt = try values.decodeIfPresent(Int64.self, forKey: .completedAt)
    }
}
