import Foundation

/// A Place is a history stop. A target changes what is shown inside that stop.
public struct ViewAddress: Codable, Hashable, Sendable {
    public let place: Place
    public let target: Target?

    public init(place: Place, target: Target? = nil) {
        self.place = place
        self.target = target
    }

    public enum Place: Codable, Hashable, Sendable {
        case portfolio
        case work(WorkId)
        case workspace(machineId: String, id: WorkspaceId)
        case session(machineId: String, id: String)

        public var selection: Self? { self == .portfolio ? nil : self }

        private enum Key: String, CodingKey { case portfolio, allWork, work, workspace, session, ready, page }
        private enum Field: String, CodingKey { case _0, machineId, id }

        public init(from decoder: Decoder) throws {
            if let legacy = try? decoder.singleValueContainer().decode(String.self), ["ready", "allWork"].contains(legacy) {
                self = .portfolio
                return
            }
            let fields = try decoder.container(keyedBy: Key.self)
            guard fields.allKeys.count == 1, let kind = fields.allKeys.first else {
                throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "Unknown Place"))
            }
            func value() throws -> KeyedDecodingContainer<Field> {
                try fields.nestedContainer(keyedBy: Field.self, forKey: kind)
            }
            switch kind {
            case .page: self = try value().decode(Self.self, forKey: ._0)
            case .work: self = .work(try value().decode(WorkId.self, forKey: ._0))
            case .workspace:
                let payload = try value()
                self = .workspace(machineId: try payload.decode(String.self, forKey: .machineId),
                                  id: try payload.decode(WorkspaceId.self, forKey: .id))
            case .session:
                let payload = try value()
                self = .session(machineId: try payload.decode(String.self, forKey: .machineId),
                                id: try payload.decode(String.self, forKey: .id))
            case .portfolio, .allWork, .ready: self = .portfolio
            }
        }
    }

    public struct Turn: Codable, Hashable, Sendable {
        public let before: String
        public let after: String

        public init(before: String, after: String) {
            self.before = before
            self.after = after
        }
    }

    public enum Target: Codable, Hashable, Sendable {
        case brief
        case workflow(machineId: String? = nil)
        case changes(machineId: String? = nil, turn: Turn? = nil)
        case pages
        case page(machineId: String, workspace: WorkspaceId?, path: String)
        case files
        case file(machineId: String, workspace: WorkspaceId, path: String, line: Int?, revision: String?)
    }
}

/// The Workspace ID is local to its Machine.
public struct WorkspaceAddress: Hashable, Codable, Sendable {
    public let workspace: WorkspaceId
    public let machine: String

    public init(workspace: WorkspaceId, machine: String) {
        self.workspace = workspace
        self.machine = machine
    }

    public var place: ViewAddress.Place { .workspace(machineId: machine, id: workspace) }
}
