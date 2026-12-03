import Foundation

/// Revision 11 of the server protocol: one connection per client, a negotiated
/// revision, requests multiplexed by id. Mirrors `rust/loopflow/src/server/wire.rs`;
/// carriers add no Work authority.
public enum ServerProtocol {
    public static let revision = 13
    /// Session attach and continue require Task and Machine selectors.
    public static let minRevision = 10
    /// The largest control-connection message; larger ones travel by ticket.
    public static let maxMessage = 1024 * 1024
    /// The largest message a ticketed connection carries.
    public static let maxBulk = 32 * 1024 * 1024
    /// The remote control connection; a ticketed connection opens the ticket path.
    public static let machinePath = "/v1/machine"
    public static let ticketPath = "/v1/ticket"
}

/// Who connected, for diagnostics; it grants nothing.
public struct ServerClientIdentity: Codable, Equatable, Sendable {
    public let kind: String
    public let platform: String
    public let name: String
    public let version: String

    public init(kind: String, platform: String, name: String, version: String) {
        self.kind = kind
        self.platform = platform
        self.name = name
        self.version = version
    }
}

public struct ServerHello: Encodable, Sendable {
    public let revision: Int
    public let minRevision: Int
    public let client: ServerClientIdentity

    public init(revision: Int, minRevision: Int, client: ServerClientIdentity) {
        self.revision = revision
        self.minRevision = minRevision
        self.client = client
    }

    private enum CodingKeys: String, CodingKey { case revision, client, minRevision = "min_revision" }
}

/// Each store domain's revision, by name: what a write advanced, or what a
/// reading was read at. Mirrors Rust's `Revisions`.
public struct Revisions: Codable, Equatable, Sendable {
    public var domains: [String: Int64]

    public init(_ domains: [String: Int64]) { self.domains = domains }

    public init(from decoder: Decoder) throws {
        domains = try decoder.singleValueContainer().decode([String: Int64].self)
    }

    public func encode(to encoder: Encoder) throws {
        var box = encoder.singleValueContainer()
        try box.encode(domains)
    }

    /// Whether a reading at `self` shows a write that advanced `answer`: it is
    /// at or past every domain the write moved.
    public func covers(_ answer: Revisions) -> Bool {
        answer.domains.allSatisfy { domain, revision in (domains[domain] ?? 0) >= revision }
    }
}

/// What a write answered: its result and the revisions it advanced.
public struct ServerAnswer: Sendable {
    public let result: RawJSON
    /// Nil for reads and server operations.
    public let revisions: Revisions?

    public init(result: RawJSON, revisions: Revisions?) {
        self.result = result
        self.revisions = revisions
    }
}

/// What a client branches on: the Rust `ErrorCode`'s wire names.
public enum ServerErrorCode: String, Sendable, Equatable {
    case incompatible, invalid, conflict, unavailable, busy
    case notFound = "not_found"
    case outcomeUnknown = "outcome_unknown"
}

/// A server `error`, typed so callers branch on `code` rather than its text.
/// `code` is nil for a code this client does not know yet.
public struct ServerError: LocalizedError, Sendable, Equatable {
    public let code: ServerErrorCode?
    public let message: String
    public let data: JSONValue
    /// Domains that advanced while the write ran, including concurrent writes.
    /// Nil when the Machine observed no advance.
    public let revisions: Revisions?

    public init(code: String, message: String, data: JSONValue, revisions: Revisions? = nil) {
        self.code = ServerErrorCode(rawValue: code)
        self.message = message
        self.data = data
        self.revisions = revisions
    }

    /// Only `outcome_unknown` means the effect may have happened: read state
    /// before retrying. Every other code means nothing changed.
    public var mayHaveHappened: Bool { code == .outcomeUnknown }

    public var errorDescription: String? {
        mayHaveHappened ? "\(message). It may have happened; refresh before retrying." : message
    }
}

extension ServerError {
    /// A Task with no checkout yet, wherever it runs: `not_found {reason: "not_started"}`.
    public var notStarted: Bool {
        guard code == .notFound, case .object(let fields) = data else { return false }
        return fields["reason"] == .string("not_started")
    }
}

/// One message from the client.
public enum ServerClientMessage: Encodable, Sendable {
    case hello(ServerHello)
    /// A pre-hello readiness probe; the server answers `status` and closes.
    case status
    /// `select` keeps only those dotted paths of a read's answer; nil keeps it whole.
    /// `requestID` names a write across connections: a repeat gets its first answer.
    case request(id: String, operation: ServerOperation, select: [String]?, requestID: String?)
    /// A read with a subscription: a null `response`, then readings until cancelled.
    /// `select` is as for a request; a change outside it sends no reading.
    case subscribe(id: String, operation: ServedRead, select: [String]?, resume: String?)
    /// Ask the live subscription `id` for a reading now; the next reading's
    /// `answers` carries `checkpoint`, changed or not.
    case checkpoint(id: String, checkpoint: UInt64)
    /// Forget a request's answer, or end a subscription.
    case cancel(id: String)
    /// A bridge's first and only message: the ticket `session.attach` issued.
    /// The server answers `bridged`, and the connection then speaks the owner protocol.
    case attach(ticket: String)

    private enum Keys: String, CodingKey {
        case type, id, operation, select, resume, sender, checkpoint, ticket, revision, client
        case minRevision = "min_revision", requestID = "request_id"
    }
    public func encode(to encoder: Encoder) throws {
        var box = encoder.container(keyedBy: Keys.self)
        switch self {
        case .hello(let hello):
            try box.encode("hello", forKey: .type)
            try box.encode(hello.revision, forKey: .revision)
            try box.encode(hello.minRevision, forKey: .minRevision)
            try box.encode(hello.client, forKey: .client)
        case .status: try box.encode("status", forKey: .type)
        case .request(let id, let operation, let select, let requestID):
            try box.encode("request", forKey: .type)
            try box.encode(id, forKey: .id)
            try box.encode(operation, forKey: .operation)
            try box.encode(select, forKey: .select)
            // Another Machine's `lf` names what it runs with; a client here never does.
            try box.encodeNil(forKey: .sender)
            try box.encode(requestID, forKey: .requestID)
        case .subscribe(let id, let operation, let select, let resume):
            try box.encode("subscribe", forKey: .type)
            try box.encode(id, forKey: .id)
            try box.encode(operation, forKey: .operation)
            try box.encode(select, forKey: .select)
            try box.encode(resume, forKey: .resume)
            try box.encodeNil(forKey: .sender)
        case .checkpoint(let id, let checkpoint):
            try box.encode("checkpoint", forKey: .type)
            try box.encode(id, forKey: .id)
            try box.encode(checkpoint, forKey: .checkpoint)
        case .cancel(let id):
            try box.encode("cancel", forKey: .type)
            try box.encode(id, forKey: .id)
        case .attach(let ticket):
            try box.encode("attach", forKey: .type)
            try box.encode(ticket, forKey: .ticket)
        }
    }
}

/// Mobile access as `lf server mobile --status` reports it; Desktop reads it
/// through that command, so no client sends `mobile.*` operations.
public struct MachineMobileConfiguration: Codable, Sendable {
    /// A device's Tailscale identity: its StableID and the user ID that owns it.
    public struct TailscaleIdentity: Codable, Sendable {
        public let node: String
        public let user: UInt64
    }
    public let enabled: Bool
    public let endpoint: String
    public let owner: TailscaleIdentity
}

/// What `lf server mobile --status` prints.
public struct MachineMobileStatus: Codable, Sendable {
    public let configuration: MachineMobileConfiguration?
    public let ready: Bool
    public let error: String?
}

/// What a request asks for, named by its `kind`: a dotted resource and verb.
/// A read or write encodes its own `kind` and fields.
public enum ServerOperation: Encodable, Sendable {
    case read(ServedRead)
    case measuredRead(ServedRead)
    case measuredWrite(ServedWrite)
    case measuredSubmission(JSONValue)
    case command(ServedWrite)
    case config(ConfigOperation)
    /// The unchanged payload of a submitted creation; never arbitrary command replay.
    case submittedCreation(JSONValue)
    /// A ticket for the Session's held terminal, answered `{ticket, terminal_id,
    /// expires_in_ms}`. Naming the Task attaches wherever it runs.
    case sessionAttach(session: String, task: String?)
    case requestUpload(bytes: Int)
    /// Start `argv` in a terminal held beside the server, answered `{terminal_id}`.
    /// Repeating `request` answers the same terminal and starts nothing. `placement` is the
    /// pane (`LF_TERMINAL_ID`) the child continues.
    case sessionStart(session: String?, request: String, argv: [String], cwd: String, env: [(String, String)], rows: Int, cols: Int, placement: String?)
    /// Continue an existing Session in a held terminal the server starts with its own
    /// environment, answered `{terminal_id}`. Repeating `request` starts nothing.
    /// Naming the Task continues it wherever it runs.
    case sessionContinue(session: String, request: String, rows: Int, cols: Int, task: String?, agent: String?)
    /// Start a Task shell named `shellID` in the checkout of the Machine that runs
    /// the Task, answered `{terminal_id}`; repeating `shellID` starts nothing.
    /// A Task with no checkout is `not_found {reason: "not_started"}`.
    case taskShellStart(issue: String, shellID: String, rows: Int, cols: Int)
    /// A ticket for a Task shell's running terminal, like `sessionAttach`; an
    /// ended or unknown shell is `not_found`.
    case taskShellAttach(issue: String, shellID: String)
    /// A provider hook's turn or tool boundary, answered `{steers, update, waiting}`.
    /// Desktop never sends it; `lf __context-block` and the OpenCode and Pi plugins do.
    case sessionBoundary(moment: String, delivery: String, adapter: JSONValue, callback: JSONValue, gap: JSONValue?,
                         printed: [String], inbox: JSONValue?)
    case sessionSteers(session: String, after: Int64, limit: Int)
    /// Live runtime counters for the serving process: threads, SQLite opens, spawns, and held facts.
    case serverDiagnostics

    private enum Keys: String, CodingKey {
        case kind, bytes, session, request, argv, cwd, env, rows, cols, placement, task, machine, agent, terminalID = "terminal_id"
        case issue, shellID = "shell_id", bootstrap, command
        case moment, delivery, adapter, callback, gap, printed, inbox, query, change, after, limit
    }
    public func encode(to encoder: Encoder) throws {
        switch self {
        case .read(let query): try query.encode(to: encoder)
        case .measuredRead(let query):
            var box = encoder.container(keyedBy: Keys.self)
            try box.encode("performance.read", forKey: .kind)
            try box.encode(query, forKey: .query)
        case .measuredWrite(let change):
            var box = encoder.container(keyedBy: Keys.self)
            try box.encode("performance.write", forKey: .kind)
            try box.encode(change, forKey: .change)
        case .measuredSubmission(let payload):
            var box = encoder.container(keyedBy: Keys.self)
            try box.encode("performance.write", forKey: .kind)
            try box.encode(payload, forKey: .change)
        case .command(let change): try change.encode(to: encoder)
        case .requestUpload(let bytes):
            var box = encoder.container(keyedBy: Keys.self)
            try box.encode("request.upload", forKey: .kind)
            try box.encode(bytes, forKey: .bytes)
        case .submittedCreation(let payload): try payload.encode(to: encoder)
        case .config(let operation): try operation.encode(to: encoder)
        case .sessionAttach(let session, let task):
            var box = encoder.container(keyedBy: Keys.self)
            try box.encode("session.attach", forKey: .kind)
            try box.encode(session, forKey: .session)
            // Any of the Session's held terminals; naming one pins it.
            try box.encodeNil(forKey: .terminalID)
            try box.encode(task, forKey: .task)
            try box.encodeNil(forKey: .machine)
        case .sessionStart(let session, let request, let argv, let cwd, let env, let rows, let cols, let placement):
            var box = encoder.container(keyedBy: Keys.self)
            try box.encode("session.start", forKey: .kind)
            try box.encode(session, forKey: .session)
            try box.encode(request, forKey: .request)
            try box.encode(argv, forKey: .argv)
            try box.encode(cwd, forKey: .cwd)
            try box.encode(env.map { [$0.0, $0.1] }, forKey: .env)
            try box.encode(rows, forKey: .rows)
            try box.encode(cols, forKey: .cols)
            try box.encode(placement, forKey: .placement)
        case .sessionContinue(let session, let request, let rows, let cols, let task, let agent):
            var box = encoder.container(keyedBy: Keys.self)
            try box.encode("session.continue", forKey: .kind)
            try box.encode(session, forKey: .session)
            try box.encode(request, forKey: .request)
            try box.encode(rows, forKey: .rows)
            try box.encode(cols, forKey: .cols)
            try box.encode(task, forKey: .task)
            try box.encodeNil(forKey: .machine)
            try box.encode(agent, forKey: .agent)
        case .taskShellStart(let issue, let shellID, let rows, let cols):
            var box = encoder.container(keyedBy: Keys.self)
            try box.encode("task.shell.start", forKey: .kind)
            try box.encode(issue, forKey: .issue)
            try box.encode(shellID, forKey: .shellID)
            try box.encode(rows, forKey: .rows)
            try box.encode(cols, forKey: .cols)
            // A login shell with no Ghostty startup: the phone draws it itself.
            try box.encodeNil(forKey: .bootstrap)
            try box.encode([String](), forKey: .command)
        case .taskShellAttach(let issue, let shellID):
            var box = encoder.container(keyedBy: Keys.self)
            try box.encode("task.shell.attach", forKey: .kind)
            try box.encode(issue, forKey: .issue)
            try box.encode(shellID, forKey: .shellID)
        case .sessionBoundary(let moment, let delivery, let adapter, let callback, let gap, let printed, let inbox):
            var box = encoder.container(keyedBy: Keys.self)
            try box.encode("session.boundary", forKey: .kind)
            try box.encode(moment, forKey: .moment)
            try box.encode(delivery, forKey: .delivery)
            try box.encode(adapter, forKey: .adapter)
            try box.encode(callback, forKey: .callback)
            try box.encode(gap, forKey: .gap)
            try box.encode(printed, forKey: .printed)
            try box.encode(inbox, forKey: .inbox)
        case .sessionSteers(let session, let after, let limit):
            var box = encoder.container(keyedBy: Keys.self)
            try box.encode("session.steers", forKey: .kind)
            try box.encode(session, forKey: .session)
            try box.encode(after, forKey: .after)
            try box.encode(limit, forKey: .limit)
        case .serverDiagnostics:
            var box = encoder.container(keyedBy: Keys.self)
            try box.encode("server.diagnostics", forKey: .kind)
        }
    }
}

/// Live runtime counters answered by `server.diagnostics`.
public struct ServerDiagnostics: Decodable, Equatable, Sendable {
    public let threads: UInt64
    public let storeOpens: UInt64
    public let spawns: UInt64
    public let heldFacts: UInt64

    private enum CodingKeys: String, CodingKey {
        case threads, spawns
        case storeOpens = "store_opens"
        case heldFacts = "held_facts"
    }
}

/// The `config.*` operations Desktop's Settings and Appearance panes use.
/// A destination is the Rust `config::files::Destination` as JSON: an owner,
/// never a file plus a scope. Mirrors `Read::Config*` and `Write::Config*`.
public enum ConfigOperation: Encodable, Sendable {
    case configCatalog
    /// `value` is YAML.
    case configSet(destination: JSONValue, key: String, value: String)
    case configPreview(destination: JSONValue, key: String, expected: [ConfigurationEntry], change: ConfigurationChange)
    case configEdit(destination: JSONValue, key: String, expected: [ConfigurationEntry], change: ConfigurationChange)
    case configPromote(destination: JSONValue, key: String, wave: String?, action: MoveAction)
    case configUnset(destination: JSONValue, key: String)
    /// The serving Machine's `theme:`: set to `value` (YAML), or read when nil.
    case configTheme(value: String?)

    public func encode(to encoder: Encoder) throws {
        try tagged.encode(to: encoder, tag: "kind")
    }

    private var tagged: TaggedFields {
        switch self {
        case .configCatalog: TaggedFields("config.catalog")
        case .configSet(let destination, let key, let value):
            TaggedFields("config.set", ["destination": destination, "key": key, "value": value])
        case .configPreview(let destination, let key, let expected, let change):
            TaggedFields("config.preview", ["destination": destination, "key": key, "expected": expected, "change": change])
        case .configEdit(let destination, let key, let expected, let change):
            TaggedFields("config.edit", ["destination": destination, "key": key, "expected": expected, "change": change])
        case .configPromote(let destination, let key, let wave, let action):
            TaggedFields("config.promote", ["destination": destination, "key": key, "wave": wave, "action": action])
        case .configUnset(let destination, let key):
            TaggedFields("config.unset", ["destination": destination, "key": key])
        case .configTheme(let value):
            TaggedFields("config.theme", ["value": value])
        }
    }
}

/// One key's declaration in one config file, as `config.get`, `config.set` and `config.theme` answer.
public struct ConfigurationFileValue: Decodable, Sendable {
    public let path: String
    public let key: String
    public let value: JSONValue
    public let lifecycle: String

    /// `value` when it is a string, as `theme:` is; nil when the file doesn't declare the key.
    public var text: String? {
        guard case .string(let text) = value else { return nil }
        return text
    }
}

/// An occurrence beside a complete reading. Unknown kinds stay subscription-local.
public enum SubscriptionEvent: Decodable, Sendable {
    case taskShipped(taskID: String, prID: String, number: UInt32, url: String, mergeCommit: String)
    case taskSteer(taskID: String, steer: Steer, comment: TaskComment?)
    case graphStepFinished(taskID: String, graphProcessID: String, step: GraphStepProcess)
    case unknown(kind: String)

    private enum Keys: String, CodingKey {
        case kind, number, url, steer, step, comment
        case taskID = "task_id", prID = "pr_id", mergeCommit = "merge_commit", graphProcessID = "graph_process_id"
    }

    public init(from decoder: Decoder) throws {
        let box = try decoder.container(keyedBy: Keys.self)
        let kind = try box.decode(String.self, forKey: .kind)
        switch kind {
        case "task.shipped":
            self = .taskShipped(taskID: try box.decode(String.self, forKey: .taskID),
                                prID: try box.decode(String.self, forKey: .prID),
                                number: try box.decode(UInt32.self, forKey: .number),
                                url: try box.decode(String.self, forKey: .url),
                                mergeCommit: try box.decode(String.self, forKey: .mergeCommit))
        case "task.steer":
            self = .taskSteer(taskID: try box.decode(String.self, forKey: .taskID),
                              steer: try box.decode(Steer.self, forKey: .steer),
                              comment: try box.decode(TaskComment?.self, forKey: .comment))
        case "graph.step_finished":
            self = .graphStepFinished(taskID: try box.decode(String.self, forKey: .taskID),
                                      graphProcessID: try box.decode(String.self, forKey: .graphProcessID),
                                      step: try box.decode(GraphStepProcess.self, forKey: .step))
        default: self = .unknown(kind: kind)
        }
    }
}

public struct Steer: Decodable, Sendable {
    public let id: String
    public let sequence: Int64
    public let source: String
    public let revision: String
    public let author: WorkAuthor
    public let text: String
}

public struct SessionSteerPage: Decodable, Sendable {
    public struct Item: Decodable, Sendable {
        public let steer: Steer
        public let deliveredAt: Int64?

        private enum Keys: String, CodingKey {
            case steer, deliveredAt = "delivered_at"
        }

        public init(from decoder: Decoder) throws {
            let box = try decoder.container(keyedBy: Keys.self)
            steer = try box.decode(Steer.self, forKey: .steer)
            deliveredAt = try box.decode(Int64?.self, forKey: .deliveredAt)
        }
    }

    public let items: [Item]
    public let nextAfter: Int64?
    public let pending: Int64
    public let waiting: String?

    private enum Keys: String, CodingKey {
        case items, nextAfter = "next_after", pending, waiting
    }

    public init(from decoder: Decoder) throws {
        let box = try decoder.container(keyedBy: Keys.self)
        items = try box.decode([Item].self, forKey: .items)
        nextAfter = try box.decode(Int64?.self, forKey: .nextAfter)
        pending = try box.decode(Int64.self, forKey: .pending)
        waiting = try box.decode(String?.self, forKey: .waiting)
    }
}

/// One message from the server. Answers keep their bytes: the caller who asked
/// knows their type and decodes them once.
public enum ServerMessage: Sendable {
    case welcome(ServerWelcome)
    case status(ServerStatus)
    /// What the request returned: a read's or write's value, or the ticket for
    /// `session.attach`; null once a subscription is confirmed. `revisions` is
    /// what a write advanced; nil for reads and server operations.
    case response(id: String, traceID: String, result: RawJSON, revisions: Revisions?)
    /// The answer to `attach`: the connection now speaks the viewer protocol
    /// with this held terminal.
    case bridged(terminalID: String)
    case reading(id: String, checkpoint: String, frame: RawJSON)
    /// The answer for `id` is `bytes` long; a ticketed connection delivers it.
    case bulk(id: String, ticket: String, bytes: Int)
    /// A ticketed connection's answer; what follows is what the ticket names.
    case admitted
    case event(id: String, seq: UInt64, event: SubscriptionEvent)
    /// The subscription's last reading was its answer (`task.wait` reached
    /// its state); nothing follows for `id`.
    case ended(id: String)
    /// `id` is nil before a request exists. An error for a subscription ends it.
    /// `code` is the Rust `ErrorCode`'s wire name: incompatible, invalid,
    /// not_found, conflict, unavailable, outcome_unknown or busy. `data` is
    /// structured detail, `.null` when there is none. `revisions` has the
    /// same meaning as `ServerError.revisions`.
    case error(id: String?, code: String, message: String, data: JSONValue, revisions: Revisions?)

    /// One message's line. The envelope is scanned, not parsed: a reading of
    /// hundreds of kilobytes is read once, by its consumer.
    public init(line: Data) throws {
        let fields = try RawJSON(line).fields()
        func field(_ key: String) throws -> RawJSON {
            guard let value = fields[key] else { throw RegistryQueryError("Server message is missing `\(key)`; update the client") }
            return value
        }
        func text(_ key: String) throws -> String {
            guard let text = try field(key).string else { throw RegistryQueryError("Server message `\(key)` is not a string") }
            return text
        }
        switch try text("type") {
        case "welcome": self = .welcome(try JSONDecoder().decode(ServerWelcome.self, from: line))
        case "status": self = .status(try JSONDecoder().decode(ServerStatus.self, from: line))
        case "response":
            self = .response(id: try text("id"), traceID: try text("trace_id"), result: try field("result"),
                             revisions: try field("revisions").decode(Revisions?.self))
        case "bridged": self = .bridged(terminalID: try text("terminal_id"))
        case "reading": self = .reading(id: try text("id"), checkpoint: try text("checkpoint"), frame: try field("frame"))
        case "bulk": self = .bulk(id: try text("id"), ticket: try text("ticket"), bytes: try field("bytes").decode(Int.self))
        case "admitted": self = .admitted
        case "event":
            self = .event(id: try text("id"), seq: try field("seq").decode(UInt64.self),
                          event: try field("event").decode(SubscriptionEvent.self))
        case "ended": self = .ended(id: try text("id"))
        case "error":
            self = .error(id: try fields["id"].flatMap { $0.isNull ? nil : try text("id") }, code: try text("code"),
                          message: try text("message"), data: try field("data").decode(JSONValue.self),
                          revisions: try field("revisions").decode(Revisions?.self))
        default: throw RegistryQueryError("Unsupported server message; update the client")
        }
    }
}

extension JSONValue {
    /// One field of an object result; `.null` for anything else.
    public subscript(field: String) -> JSONValue {
        if case .object(let fields) = self { return fields[field] ?? .null }
        return .null
    }
}

public struct ServerWelcome: Decodable, Sendable {
    /// The server's name for this connection, as `lf server status` lists it.
    public let clientID: String
    /// The revision both sides speak for this connection.
    public let revision: Int
    public let serverRevision: Int
    public let minRevision: Int
    /// Changes with every server start.
    public let instance: String
    public let build: String
    public let executableSHA256: String
    /// `.null` while the Machine registry is unavailable or uninitialized.
    public let machine: JSONValue
    public let limits: ServerLimits

    private enum CodingKeys: String, CodingKey {
        case revision, instance, build, machine, limits
        case clientID = "client_id", serverRevision = "server_revision", minRevision = "min_revision"
        case executableSHA256 = "executable_sha256"
    }
}

public struct ServerLimits: Decodable, Sendable {
    public let maxMessage: Int
    public let maxConnections: Int
    public let maxOpen: Int
    public let maxRetainedBytes: Int

    private enum CodingKeys: String, CodingKey { case maxMessage = "max_message", maxConnections = "max_connections", maxOpen = "max_open", maxRetainedBytes = "max_retained_bytes" }
}

public struct ServerStatus: Decodable, Sendable {
    public let revision: Int
    public let minRevision: Int
    public let instance: String
    public let executableSHA256: String
    /// Every welcomed connection still open.
    public let clients: [ServerConnectedClient]

    private enum CodingKeys: String, CodingKey {
        case revision, instance, clients, minRevision = "min_revision", executableSHA256 = "executable_sha256"
    }
}

/// One welcomed connection, from `welcome` until it closes.
public struct ServerConnectedClient: Decodable, Equatable, Sendable {
    public let id: String
    public let client: ServerClientIdentity
    /// RFC 3339.
    public let connectedAt: String
    /// Requests the connection has sent, subscriptions included.
    public let requests: UInt64
    public let open: Int
    public let retainedBytes: Int

    private enum CodingKeys: String, CodingKey { case id, client, requests, open, retainedBytes = "retained_bytes", connectedAt = "connected_at" }
}
