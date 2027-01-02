import Foundation

/// The server protocol uses one connection per client, a negotiated revision,
/// and requests multiplexed by id. Mirrors `rust/loopflow-execution/src/machine/wire.rs`;
/// carriers add no Work authority.
public enum ServerProtocol {
    /// Revision 84 reports unshared clients on session.attach so clients can offer take-over.
    public static let revision = 84
    public static let minRevision = 84
    static func compatibleRevision(_ revision: Int, minimum: Int) throws -> Int {
        let selected = min(Self.revision, revision)
        guard selected >= minRevision, selected >= minimum else {
            throw incompatible(revision, minimum: minimum)
        }
        return selected
    }

    static func incompatible(_ revision: Int, minimum: Int) -> ServerError {
        ServerError(code: "incompatible",
                    failure: .sentence("Server speaks protocol revisions \(minimum)–\(revision). Update the selected Loopflow installation."),
                    data: .null)
    }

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

/// A reading's snapshot or the planning revision a write asks it to reach.
/// Mirrors Rust's `Revisions`.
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

    /// A reading must reach every domain named in the answer.
    public func covers(_ answer: Revisions) -> Bool {
        answer.domains.allSatisfy { domain, revision in (domains[domain] ?? 0) >= revision }
    }
}

/// A request's result and the revision a Work reading must reach.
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
public struct ServerError: StructuredError, Sendable, Equatable {
    public let code: ServerErrorCode?
    public let failure: FailureText
    public let data: JSONValue
    /// The planning revision if it advanced while the failed write ran.
    /// Nil when the Machine observed no advance.
    public let revisions: Revisions?

    public init(code: String, failure: FailureText, data: JSONValue, revisions: Revisions? = nil) {
        self.code = ServerErrorCode(rawValue: code)
        self.failure = failure
        self.data = data
        self.revisions = revisions
    }

    /// The Machine explicitly reported an unknown outcome.
    public var mayHaveHappened: Bool { code == .outcomeUnknown }
}

/// The Machine that refused the action may be a peer of the connected server.
public struct CheckoutRefusal: Sendable, Equatable {
    public let machine: String?
    public let repository: WorkId
    public let failure: FailureText
}

extension ServerError {
    /// An unfamiliar code cannot establish that the write was refused.
    public var isDefiniteRefusal: Bool { code != nil && !mayHaveHappened }

    public var cursorExpired: Bool {
        code == .invalid && data["reason"] == .string("cursor_expired")
    }

    public var openChildren: Bool {
        code == .conflict && data["reason"] == .string("open_children")
    }

    public func takeOverRefusal(for session: String) -> (summary: String, cost: String)? {
        guard code == .conflict, data["reason"] == .string("take_over_required"),
              data["session_id"] == .string(session),
              case .string(let summary) = data["summary"],
              case .string(let cost) = data["cost"] else { return nil }
        return (summary, cost)
    }

    public var draftAlreadySent: Bool {
        code == .conflict && data["reason"] == .string("draft_sent")
    }

    public var idempotencyConflict: Bool {
        code == .invalid && data["reason"] == .string("idempotency_conflict")
    }

    public var chatSteerRejection: String {
        idempotencyConflict ? "This draft was already sent. Sending it again adds a second message." : failure.line
    }

    /// A Task with no checkout yet, wherever it runs: `not_found {reason: "not_started"}`.
    public var notStarted: Bool {
        code == .notFound && data["reason"] == .string("not_started")
    }

    public var checkoutRefusal: CheckoutRefusal? {
        guard code == .notFound, data["reason"] == .string("checkout_missing"),
              case .string(let repository) = data["repository_id"] else { return nil }
        // Older revision-49 peers omit machine_id. Keep their guidance without guessing a target.
        let machine: String? = if case .string(let id) = data["machine_id"] { id } else { nil }
        return CheckoutRefusal(machine: machine, repository: WorkId(repository), failure: failure)
    }

    public var needsAgentChoice: Bool {
        code == .unavailable && data["reason"] == .string("agent_selection")
    }

    public var ticketExpired: Bool {
        code == .conflict && data["reason"] == .string("ticket_expired")
    }
}

/// One message from the client.
public enum ServerClientMessage: Encodable, Sendable {
    case hello(ServerHello)
    /// A pre-hello readiness probe; the server answers `status` and closes.
    case status
    case readiness
    /// `idempotencyKey` names a remembered write across connections: a repeat gets its
    /// first answer. The server refuses one on a read or a self-identifying write.
    case request(id: String, operation: ServerOperation, idempotencyKey: String?)
    /// A read with a subscription: a null `response`, then readings until cancelled.
    case subscribe(id: String, operation: ServedRead, resume: String?)
    /// Ask the live subscription `id` for a reading now; the next reading's
    /// `answers` carries `mark`, changed or not.
    case mark(id: String, mark: UInt64)
    /// Forget a request's answer, or end a subscription.
    case cancel(id: String)
    /// A bridge's first and only message: the ticket `session.attach` issued.
    /// The server answers `bridged`, and the connection then speaks the owner protocol.
    case attach(ticket: String)

    private enum Keys: String, CodingKey {
        case type, id, operation, resume, mark, ticket, revision, client
        case minRevision = "min_revision", idempotencyKey = "idempotency_key"
    }
    public func encode(to encoder: Encoder) throws {
        var box = encoder.container(keyedBy: Keys.self)
        switch self {
        case .hello(let hello):
            try box.encode("hello", forKey: .type)
            try box.encode(hello.revision, forKey: .revision)
            try box.encode(hello.minRevision, forKey: .minRevision)
            try box.encode(hello.client, forKey: .client)
        case .readiness: try box.encode("readiness", forKey: .type)
        case .status: try box.encode("status", forKey: .type)
        case .request(let id, let operation, let idempotencyKey):
            try box.encode("request", forKey: .type)
            try box.encode(id, forKey: .id)
            try box.encode(operation, forKey: .operation)
            try box.encode(idempotencyKey, forKey: .idempotencyKey)
        case .subscribe(let id, let operation, let resume):
            try box.encode("subscribe", forKey: .type)
            try box.encode(id, forKey: .id)
            try box.encode(operation, forKey: .operation)
            try box.encode(resume, forKey: .resume)
        case .mark(let id, let mark):
            try box.encode("mark", forKey: .type)
            try box.encode(id, forKey: .id)
            try box.encode(mark, forKey: .mark)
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

/// Server operations sent by Desktop or iOS.
/// A read or write encodes its own `kind` and fields.
public enum ServerOperation: Encodable, Sendable {
    case read(ServedRead)
    case measuredRead(ServedRead)
    case measuredWrite(ServedWrite)
    case command(ServedWrite)
    case config(ConfigOperation)
    case sessionDraftSet(session: String, task: WorkId?, seat: ContinuitySeat, text: String, draftID: String?, machine: String? = nil)
    case sessionDraftClaim(session: String, task: WorkId?, seat: ContinuitySeat, machine: String? = nil)
    case sessionReadingHandoff(session: String, task: WorkId?, seat: ContinuitySeat, lastReadKey: TranscriptItemKey,
                               machine: String? = nil, draft: String?, draftID: String?, expectedDraftRevision: String?)
    /// Continue a Session on `agent`; `creationID` names the request once.
    case sessionRestart(session: String, work: WorkId?, machine: String?, agent: String?, confirmRestart: Bool,
                        creationID: String)
    case sessionImageSave(session: String, task: WorkId?, machine: String?, name: String, contentBase64: String)
    /// A ticket for the Session's held terminal, answered `{ticket, terminal_id,
    /// expires_in_ms}`. Naming the Task attaches wherever it runs.
    case sessionAttach(session: String, task: WorkId?, machine: String? = nil)
    case steerPreview(target: SteerTarget, machine: String? = nil)
    case requestUpload(bytes: Int)
    /// Open an existing Session in its Machine's environment, answered
    /// `{terminal_id}`. Repeating `request` starts nothing. Naming the Task
    /// opens it wherever it runs.
    case sessionOpen(session: String, request: String, rows: Int, cols: Int, task: WorkId?, machine: String?, takeOver: Bool)
    /// Start a shell named `shellID` in a Workspace, answered `{terminal_id}`;
    /// repeating `shellID` starts nothing.
    case workspaceShellStart(WorkspaceId, machine: String?, shellID: String, rows: Int, cols: Int)
    /// A ticket for a Workspace shell's running terminal, like `sessionAttach`;
    /// an ended or unknown shell is `not_found`.
    case workspaceShellAttach(WorkspaceId, machine: String?, shellID: String)
    case workspaceShellClose(WorkspaceId, machine: String?, shellID: String)

    private enum Keys: String, CodingKey {
        case kind, bytes, rows, cols, machine
        case shellID = "shell_id", workspaceID = "workspace_id", bootstrap, command
        case query, change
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
        case .command(let change): try change.encode(to: encoder)
        case .requestUpload(let bytes):
            var box = encoder.container(keyedBy: Keys.self)
            try box.encode("request.upload", forKey: .kind)
            try box.encode(bytes, forKey: .bytes)
        case .config(let operation): try operation.encode(to: encoder)
        case .sessionDraftSet(let session, let task, let seat, let text, let draftID, let machine):
            try TaggedFields("session.draft.set", ["session_id": session, "work_id": task, "machine": machine, "seat": seat,
                                                   "text": text, "draft_id": draftID])
                .encode(to: encoder, tag: "kind")
        case .sessionDraftClaim(let session, let task, let seat, let machine):
            try TaggedFields("session.draft.claim", ["session_id": session, "work_id": task, "machine": machine, "seat": seat])
                .encode(to: encoder, tag: "kind")
        case .sessionReadingHandoff(let session, let task, let seat, let lastReadKey, let machine, let draft, let draftID, let expectedRevision):
            try TaggedFields("session.reading.handoff", ["session_id": session, "work_id": task, "machine": machine, "seat": seat,
                                                        "last_read_key": lastReadKey, "draft": draft, "draft_id": draftID,
                                                        "expected_draft_revision": expectedRevision])
                .encode(to: encoder, tag: "kind")
        case .sessionRestart(let session, let work, let machine, let agent, let confirmRestart, let creationID):
            try TaggedFields("session.restart", [
                "session_id": session, "work_id": work, "machine": machine, "agent": agent,
                "fresh_thread": false, "confirm_restart": confirmRestart, "creation_id": creationID,
            ]).encode(to: encoder, tag: "kind")
        case .sessionImageSave(let session, let task, let machine, let name, let contentBase64):
            try TaggedFields("session.image.save", [
                "session_id": session, "work_id": task, "machine": machine, "name": name, "content_base64": contentBase64,
            ]).encode(to: encoder, tag: "kind")
        case .steerPreview(let target, let machine):
            try TaggedFields("steer.preview", ["target": target, "machine": machine]).encode(to: encoder, tag: "kind")
        case .sessionAttach(let session, let task, let machine):
            // A null terminal_id accepts any of the Session's held terminals.
            try TaggedFields("session.attach", [
                "session_id": session, "work_id": task, "machine": machine, "terminal_id": nil,
            ]).encode(to: encoder, tag: "kind")
        case .sessionOpen(let session, let request, let rows, let cols, let task, let machine, let takeOver):
            try TaggedFields("session.open", [
                "session_id": session, "work_id": task, "machine": machine, "request": request,
                "rows": rows, "cols": cols, "settings": nil, "placement": nil, "take_over": takeOver,
            ]).encode(to: encoder, tag: "kind")
        case .workspaceShellStart(let workspace, let machine, let shellID, let rows, let cols):
            var box = encoder.container(keyedBy: Keys.self)
            try box.encode("workspace.shell.start", forKey: .kind)
            try box.encode(workspace, forKey: .workspaceID)
            try box.encode(machine, forKey: .machine)
            try box.encode(shellID, forKey: .shellID)
            try box.encode(rows, forKey: .rows)
            try box.encode(cols, forKey: .cols)
            // A login shell with no Ghostty startup: the phone draws it itself.
            try box.encodeNil(forKey: .bootstrap)
            try box.encode([String](), forKey: .command)
        case .workspaceShellAttach(let workspace, let machine, let shellID):
            var box = encoder.container(keyedBy: Keys.self)
            try box.encode("workspace.shell.attach", forKey: .kind)
            try box.encode(workspace, forKey: .workspaceID)
            try box.encode(machine, forKey: .machine)
            try box.encode(shellID, forKey: .shellID)
        case .workspaceShellClose(let workspace, let machine, let shellID):
            var box = encoder.container(keyedBy: Keys.self)
            try box.encode("workspace.shell.close", forKey: .kind)
            try box.encode(workspace, forKey: .workspaceID)
            try box.encode(machine, forKey: .machine)
            try box.encode(shellID, forKey: .shellID)
        }
    }
}

/// The `config.*` operations Desktop's Settings and Appearance panes use.
/// A destination is the Rust `config::files::Destination` as JSON: an owner,
/// never a file plus a scope. Mirrors `Read::Config*` and `Write::Config*`.
public enum ConfigOperation: Encodable, Sendable {
    case configCatalog
    /// `value` is YAML.
    case configSet(destination: JSONValue, key: String, value: String)
    /// Plain agent name. A nil preference clears both the preference and pin.
    case configPrefer(destination: JSONValue, skill: String, agent: String?)
    case configPreview(destination: JSONValue, key: String, expected: [ConfigurationEntry], change: ConfigurationChange)
    case configEdit(destination: JSONValue, key: String, expected: [ConfigurationEntry], change: ConfigurationChange)
    case configPromote(destination: JSONValue, key: String, work: WorkId?, action: MoveAction)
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
        case .configPrefer(let destination, let skill, let agent):
            TaggedFields("config.prefer", ["destination": destination, "skill": skill, "agent": agent])
        case .configPreview(let destination, let key, let expected, let change):
            TaggedFields("config.preview", ["destination": destination, "key": key, "expected": expected, "change": change])
        case .configEdit(let destination, let key, let expected, let change):
            TaggedFields("config.edit", ["destination": destination, "key": key, "expected": expected, "change": change])
        case .configPromote(let destination, let key, let work, let action):
            TaggedFields("config.promote", ["destination": destination, "key": key, "work_id": work, "action": action])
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

/// One message from the server. Answers keep their bytes: the caller who asked
/// knows their type and decodes them once.
public enum ServerMessage: Sendable {
    case welcome(ServerWelcome)
    case status(ServerStatus)
    case readiness(ServerStatus, WorkReadiness)
    /// What the request returned: a read's or write's value, or the ticket for
    /// `session.attach`; null once a subscription is confirmed. `revisions` is
    /// the owner's planning revision for writes and nil for reads and server operations.
    case response(id: String, traceID: String, result: RawJSON, revisions: Revisions?)
    case progress(id: String, step: String)
    /// The answer to `attach`: the connection now speaks the viewer protocol
    /// with this held terminal.
    case bridged(terminalID: String)
    case reading(id: String, resume: String, frame: RawJSON)
    /// The answer for `id` is `bytes` long; a ticketed connection delivers it.
    case bulk(id: String, ticket: String, bytes: Int)
    /// A ticketed connection's answer; what follows is what the ticket names.
    case admitted
    /// The subscription's last reading was its answer (`task.wait` reached
    /// its state); nothing follows for `id`.
    case ended(id: String)
    /// `id` is nil before a request exists. An error for a subscription ends it.
    case error(id: String?, ServerError)

    /// One message's line. The envelope is scanned, not parsed: a reading of
    /// hundreds of kilobytes is read once, by its consumer.
    public init(line: Data) throws {
        let fields = try RawJSON(line).fields()
        func field(_ key: String) throws -> RawJSON {
            guard let value = fields[key] else {
                throw RegistryQueryError("Update the client. The server omitted this field", machine: key)
            }
            return value
        }
        func text(_ key: String) throws -> String {
            guard let text = try field(key).string else {
                throw RegistryQueryError("Update the client. This server field must be a string", machine: key)
            }
            return text
        }
        func nullableText(_ key: String) throws -> String? {
            try field(key).isNull ? nil : text(key)
        }
        switch try text("type") {
        case "welcome":
            let welcome = try JSONDecoder().decode(ServerWelcome.self, from: line)
            guard try ServerProtocol.compatibleRevision(welcome.serverRevision, minimum: welcome.minRevision)
                == welcome.revision else {
                throw ServerProtocol.incompatible(welcome.serverRevision, minimum: welcome.minRevision)
            }
            self = .welcome(welcome)
        case "status", "readiness":
            let status = try JSONDecoder().decode(ServerStatus.self, from: line)
            _ = try ServerProtocol.compatibleRevision(status.revision, minimum: status.minRevision)
            if try text("type") == "readiness" {
                self = .readiness(status, try field("work").decode(WorkReadiness.self))
            } else {
                self = .status(status)
            }
        case "response":
            self = .response(id: try text("id"), traceID: try text("trace_id"), result: try field("result"),
                             revisions: try field("revisions").decode(Revisions?.self))
        case "progress":
            self = .progress(id: try text("id"), step: try text("step"))
        case "bridged": self = .bridged(terminalID: try text("terminal_id"))
        case "reading": self = .reading(id: try text("id"), resume: try text("resume"), frame: try field("frame"))
        case "bulk": self = .bulk(id: try text("id"), ticket: try text("ticket"), bytes: try field("bytes").decode(Int.self))
        case "admitted": self = .admitted
        case "ended": self = .ended(id: try text("id"))
        case "error":
            let failure: FailureText
            switch (try nullableText("sentence"), try nullableText("machine")) {
            case (let sentence?, let machine): failure = .sentence(sentence, machine: machine)
            case (nil, let machine?): failure = .machine(machine)
            case (nil, nil):
                throw RegistryQueryError("Update the client. The server omitted this field", machine: "sentence")
            }
            let error = try ServerError(code: text("code"), failure: failure,
                                        data: field("data").decode(JSONValue.self),
                                        revisions: field("revisions").decode(Revisions?.self))
            self = .error(id: try nullableText("id"), error)
        default: throw RegistryQueryError("Unsupported server message; update the client")
        }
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

public struct WorkReadiness: Decodable, Sendable {
    public enum State: String, Decodable, Sendable {
        case ready, stalled, unavailable, unknown
    }

    public let state: State
    public let error: String?

    private enum CodingKeys: CodingKey { case state, error }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        state = try fields.decode(State.self, forKey: .state)
        error = try fields.decode(String?.self, forKey: .error)
    }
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
