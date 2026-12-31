from pathlib import Path
def edit(path, *pairs):
    p=Path("swift")/path
    s=p.read_text()
    for a,b in pairs:
        if isinstance(a,tuple):
            start=s.index(a[0])
            a=s[start:s.index(a[1],start)]
        assert a in s, a
        s=s.replace(a,b)
    p.write_text(s)
edit("Loopflow/Models/Contract/SystemContract.swift",("public struct ConfigExplain:", """public struct AgentOrder: Codable, Equatable, Sendable {
    public let order: [String]
    public let pinned: Bool

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case order, pinned
    }

    public init(order: [String], pinned: Bool) {
        self.order = order
        self.pinned = pinned
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        order = try fields.decode([String].self, forKey: .order)
        pinned = try fields.decode(Bool.self, forKey: .pinned)
    }
}

public enum SkillRoute: Codable, Equatable, Sendable {
    case resolved(agentOrder: AgentOrder, source: ConfigLayerSource?)
    case unselected
    case invalid(error: String)

    private enum CodingKeys: String, CodingKey {
        case kind, source, error
        case agentOrder = "agent_order"
    }

    private enum Kind: String, Codable {
        case resolved, unselected, invalid
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        switch try fields.decode(Kind.self, forKey: .kind) {
        case .resolved:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .agentOrder, .source])
            self = .resolved(
                agentOrder: try fields.decode(AgentOrder.self, forKey: .agentOrder),
                source: try fields.decode(ConfigLayerSource?.self, forKey: .source)
            )
        case .unselected:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind])
            self = .unselected
        case .invalid:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .error])
            self = .invalid(error: try fields.decode(String.self, forKey: .error))
        }
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case let .resolved(agentOrder, source):
            try fields.encode(Kind.resolved, forKey: .kind)
            try fields.encode(agentOrder, forKey: .agentOrder)
            try fields.encode(source, forKey: .source)
        case .unselected:
            try fields.encode(Kind.unselected, forKey: .kind)
        case let .invalid(error):
            try fields.encode(Kind.invalid, forKey: .kind)
            try fields.encode(error, forKey: .error)
        }
    }
}

public struct ConfigExplain:"""))
edit("Loopflow/Services/ServerProtocol.swift",
    ("Revision 73 reports whether cleanup finished after cancellation.\n    public static let revision = 73","Revision 74 adds bulk Skill routes and preference writes.\n    public static let revision = 74"),
    ("    case configPreview(", """    /// Plain agent name. A nil preference clears both the preference and pin.
    case configPrefer(destination: JSONValue, skill: String, agent: String?)
    case configPreview("""),
    ("        case .configPreview(", """        case .configPrefer(let destination, let skill, let agent):
            TaggedFields("config.prefer", ["destination": destination, "skill": skill, "agent": agent])
        case .configPreview("""))
edit("Loopflow/Services/RegistryQuery.swift",
    ("    case configExplain(", "    case configRoutes(destination: JSONValue)\n    case configExplain("),
    ("        case .configExplain(", '''        case .configRoutes(let destination):
            TaggedFields("config.routes", ["destination": destination])
        case .configExplain('''))
edit("Loopflow/Services/WorkTransport.swift", (("    /// Agent declarations", "    /// nil means no usage"), """    func routing(for work: WorkId) async throws -> [String: SkillRoute]
    /// Replace a same-scope pin with a preference, or clear both to inherit.
    func preferAgent(_ agent: String?, for skill: String, in work: WorkId) async throws
"""))
edit("LoopflowMac/Work/LiveWorkTransport.swift",
    ("    private var repositoryPaths: [WorkId: String] = [:]\n",""),
    (("    func routing(", "    func usage("),"""    func routing(for work: WorkId) async throws -> [String: SkillRoute] {
        try await read(.configRoutes(destination: workSettings(work)))
    }

    func preferAgent(_ agent: String?, for skill: String, in work: WorkId) async throws {
        let change = ConfigOperation.configPrefer(destination: workSettings(work), skill: skill, agent: agent)
        _ = try await ServerClient.configuration(change, location: location)
    }

"""),
    (("        let route: ConfigExplain", "    private func workSettings"), """        try await read(.configExplain(destination: workSettings(work), key: key))
    }

"""),
    ("configurationKey(key)", "key"),
    (("    private func configurationKey(", "    func previewSteer("),""),
    (("    private func repositoryPath(", "    private nonisolated func read<"),""))
