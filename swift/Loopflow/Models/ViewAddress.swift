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

        public var machineId: String? {
            switch self {
            case .workspace(let machine, _), .session(let machine, _): machine
            case .portfolio, .work: nil
            }
        }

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
        case changes(checkout: WorkspaceAddress? = nil, turn: Turn? = nil)
        case review
        case landed(work: WorkId)
        case retainedPage(machineId: String, work: WorkId, path: String)
        case page(machineId: String, workspace: WorkspaceId?, path: String, fragment: String? = nil)
        case files
        case file(machineId: String, workspace: WorkspaceId, path: String, line: Int?, revision: String?)

        public var withoutFragment: Self {
            guard case .page(let machine, let workspace, let path, _) = self else { return self }
            return .page(machineId: machine, workspace: workspace, path: path)
        }

        private enum Key: String, CodingKey {
            case brief, workflow, changes, pages, review, landed, retainedPage, page, files, file
        }
        private enum Field: String, CodingKey { case work, machineId, workspace, path, fragment, turn, line, revision }

        public func encode(to encoder: Encoder) throws {
            var fields = encoder.container(keyedBy: Key.self)
            func payload(_ kind: Key) -> KeyedEncodingContainer<Field> {
                fields.nestedContainer(keyedBy: Field.self, forKey: kind)
            }
            switch self {
            case .brief: _ = payload(.brief)
            case .files: _ = payload(.files)
            case .review: _ = payload(.review)
            case .workflow(let machine):
                var values = payload(.workflow)
                try values.encodeIfPresent(machine, forKey: .machineId)
            case .changes(let checkout, let turn):
                var values = payload(.changes)
                try values.encodeIfPresent(checkout?.machine, forKey: .machineId)
                try values.encodeIfPresent(checkout?.workspace, forKey: .workspace)
                try values.encodeIfPresent(turn, forKey: .turn)
            case .landed(let work):
                var values = payload(.landed)
                try values.encode(work, forKey: .work)
            case .retainedPage(let machine, let work, let path):
                var values = payload(.retainedPage)
                try values.encode(machine, forKey: .machineId)
                try values.encode(work, forKey: .work)
                try values.encode(path, forKey: .path)
            case .page(let machine, let workspace, let path, let fragment):
                var values = payload(.page)
                try values.encode(machine, forKey: .machineId)
                try values.encodeIfPresent(workspace, forKey: .workspace)
                try values.encode(path, forKey: .path)
                try values.encodeIfPresent(fragment, forKey: .fragment)
            case .file(let machine, let workspace, let path, let line, let revision):
                var values = payload(.file)
                try values.encode(machine, forKey: .machineId)
                try values.encode(workspace, forKey: .workspace)
                try values.encode(path, forKey: .path)
                try values.encodeIfPresent(line, forKey: .line)
                try values.encodeIfPresent(revision, forKey: .revision)
            }
        }

        public init(from decoder: Decoder) throws {
            let fields = try decoder.container(keyedBy: Key.self)
            guard fields.allKeys.count == 1, let kind = fields.allKeys.first else {
                throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "Unknown target"))
            }
            let payload = try fields.nestedContainer(keyedBy: Field.self, forKey: kind)
            switch kind {
            case .brief: self = .brief
            case .files: self = .files
            case .pages, .review: self = .review
            case .retainedPage:
                self = try .retainedPage(machineId: payload.decode(String.self, forKey: .machineId),
                                         work: payload.decode(WorkId.self, forKey: .work),
                                         path: payload.decode(String.self, forKey: .path))
            case .landed: self = .landed(work: try payload.decode(WorkId.self, forKey: .work))
            case .workflow: self = .workflow(machineId: try payload.decodeIfPresent(String.self, forKey: .machineId))
            case .changes:
                // Older visits recorded only a Machine. Resolve those like a fresh visit.
                let workspace = try payload.decodeIfPresent(WorkspaceId.self, forKey: .workspace)
                let checkout = try workspace.map {
                    WorkspaceAddress(workspace: $0, machine: try payload.decode(String.self, forKey: .machineId))
                }
                self = try .changes(checkout: checkout, turn: payload.decodeIfPresent(Turn.self, forKey: .turn))
            case .page:
                self = try .page(machineId: payload.decode(String.self, forKey: .machineId),
                                 workspace: payload.decodeIfPresent(WorkspaceId.self, forKey: .workspace),
                                 path: payload.decode(String.self, forKey: .path),
                                 fragment: payload.decodeIfPresent(String.self, forKey: .fragment))
            case .file:
                self = try .file(machineId: payload.decode(String.self, forKey: .machineId),
                                 workspace: payload.decode(WorkspaceId.self, forKey: .workspace),
                                 path: payload.decode(String.self, forKey: .path),
                                 line: payload.decodeIfPresent(Int.self, forKey: .line),
                                 revision: payload.decodeIfPresent(String.self, forKey: .revision))
            }
        }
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
