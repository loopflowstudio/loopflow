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
edit("LoopflowTests/WorkFixtureTransport.swift",
    ("private let routingSeed: ConfigExplain","private let routingSeed: [String: SkillRoute]\n    private let layerSeed: ConfigExplain"),
    ('routingSeed = try Self.decode(loadFixture("contract_config_explain.json"))','''routingSeed = try Self.decode(loadFixture("contract_config_routes.json"))
        layerSeed = try Self.decode(loadFixture("contract_config_explain.json"))'''),
    ("routingSeed.layers", "layerSeed.layers"),
    (('    func routing(for work:', '    func usage(for work:'), r'''    func routing(for work: WorkId) throws -> [String: SkillRoute] {
        callCount += 1
        if let error = failures[.routing] { throw error }
        guard let leaf = works[work] else { throw FixtureError.missingWork }
        let chain = Array(sequence(first: leaf) { $0.parentId.flatMap { self.works[$0] } })
        var routes = routingSeed
        for (skill, route) in routingSeed {
            if case .resolved(let order, .repoFile) = route, let repo = chain.first(where: \.isRepository) {
                routes[skill] = .resolved(agentOrder: order, source: .repoFile(workId: repo.id))
                continue
            }
            let key = "skill.\(skill).agent"
            for node in chain {
                guard case .set(.string(let name)) = routeChanges[node.id]?[key] else { continue }
                let source: ConfigLayerSource = node.kind == .personalRoot ? .personalRoot : .workSetting(workId: node.id)
                let order = AgentOrder(order: [name], pinned: false)
                routes[skill] = .resolved(agentOrder: order, source: source)
                break
            }
        }
        return routes
    }

    func preferAgent(_ agent: String?, for skill: String, in work: WorkId) throws {
        callCount += 1
        guard works[work] != nil else { throw FixtureError.missingWork }
        // The layer breakdown combines pins and preferences under one key.
        routeChanges[work, default: [:]]["skill.\(skill).agent"] = agent.map { .set(value: .string($0)) } ?? .cleared
    }

'''),
    ('"agents.implement"', '"skill.implement.agent"'))
edit("LoopflowTests/WorkDesktopTests.swift",
    (('            let key = "agents.implement"', '            let router = WorkRoutingMatrixView'),r'''            let transport = workWindow.store.transport
            let inherited = try await transport.setting("skill.implement.agent", in: task)
            #expect(inherited.layers[1].source == .workSetting(workId: task))
            #expect(inherited.layers[1].value == .cleared)
            let layers = try WorkRoutingLayers(window: workWindow, route: inherited).inspect()
            _ = try layers.find(text: "Cleared · inherits")
            _ = try layers.find(text: "Studio personal")
            _ = try layers.find(text: ".lf/config.yaml")
            _ = try layers.find(text: "Read-only")

            let initial = try await transport.routing(for: task)
            try await transport.preferAgent("codex:personal", for: "review", in: root.id)
            try await transport.preferAgent("claude:leaf", for: "review", in: task)
            let leaf = try await transport.routing(for: task)
            #expect(leaf["review"] == .resolved(agentOrder: AgentOrder(order: ["claude:leaf"], pinned: false),
                                               source: .workSetting(workId: task)))
            try await transport.preferAgent(nil, for: "review", in: task)
            let cleared = try await transport.routing(for: task)
            #expect(cleared["review"] == .resolved(agentOrder: AgentOrder(order: ["codex:personal"], pinned: false),
                                                  source: .personalRoot))

'''),
    ('routes: [teamDefault]', 'routes: initial'),
    ('            _ = try unpriced.find(text: "Set by .lf/config.yaml")', '''            _ = try unpriced.find(text: "Then")
            _ = try unpriced.find(text: "pi")
            _ = try unpriced.find(text: "Pinned")
            _ = try unpriced.find(text: ".lf/config.yaml")
            _ = try unpriced.find(text: "Not selected")
            _ = try unpriced.find(text: "Invalid")
            _ = try unpriced.find(text: "invalid agent: unknown")'''),
    ('            _ = try content.find(text: "Set by My Work")','''            _ = try content.find(text: "My Work")
            _ = try content.find(text: "research")
            #expect(throws: (any Error).self) { try content.find(viewWithAccessibilityLabel: "Edit research routing") }'''),
    ('''            try content.find(button: "Edit…").tap()
            #expect(edited == key)''','''            try content.find(viewWithAccessibilityLabel: "Edit implement routing").button().tap()
            #expect(edited == "implement")'''),
    ('            let repo = try #require(ancestors.first { $0.isRepository })\n            let root = try #require(ancestors.last)\n            let transport = workWindow.store.transport','            let root = try #require(ancestors.last)\n            let transport = workWindow.store.transport'))
