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
edit("LoopflowTests/ContractFixtureTests.swift",
    ("    @Test func configKeeps",'''    @Test func skillRoutesPreserveOrdersPinsAndMissingSources() throws {
        let order = try check(AgentOrder.self, "agent_order")
        #expect(order.order == ["claude:fable", "claude:opus", "claude:sonnet", "claude:haiku"])
        #expect(!order.pinned)
        let routes = try check([String: SkillRoute].self, "config_routes", openObjects: [""])
        #expect(routes["implement"] == .resolved(
            agentOrder: AgentOrder(order: ["codex", "pi"], pinned: false),
            source: .workSetting(workId: WorkId("task_00000000000040008000000000000015"))))
        #expect(routes["design"] == .resolved(
            agentOrder: AgentOrder(order: ["claude:opus"], pinned: true),
            source: .repoFile(workId: WorkId("repo_00000000000040008000000000000001"))))
        #expect(routes["polish"] == .resolved(agentOrder: AgentOrder(order: ["pi"], pinned: false), source: nil))
        #expect(routes["review"] == .unselected)
        #expect(routes["broken-skill"] == .invalid(error: "invalid agent: unknown"))
    }

    @Test func configKeeps'''),
    ('            guard !openObjects.contains(path) else { return }\n',''),
    ('''                    var missing = fields
                    missing.removeValue(forKey: key)
                    try check(.object(missing), field)''','''                    // A map can omit an entry, but its values still have required fields.
                    if !openObjects.contains(path) {
                        var missing = fields
                        missing.removeValue(forKey: key)
                        try check(.object(missing), field)
                    }'''))
edit("LoopflowTests/ServerProtocolTests.swift",
    ('"agents.implement"', '"skill.implement.agent"'),
    ('            (.configTheme(value: nil),', '''            (.configPrefer(destination: destination, skill: "implement", agent: nil),
             #"{"kind":"config.prefer","destination":{"kind":"personal_global"},"skill":"implement","agent":null}"#),
            (.configTheme(value: nil),'''),
    ('                                (.flowLs(directory: "/repo"), "flow_ls")', '''                                (.configRoutes(destination: settings), "config_routes"),
                                (.flowLs(directory: "/repo"), "flow_ls")'''),
    ('        #expect(try encoded(.request(id: "flow-customize-1",','''        let prefer = ConfigOperation.configPrefer(destination: settings, skill: "implement", agent: "codex")
        #expect(try encoded(.request(id: "config-prefer-1", operation: .config(prefer), idempotencyKey: nil))
                == value("config_prefer"))
        #expect(try encoded(.request(id: "flow-customize-1",'''))
edit("LoopflowTests/LiveWorkTransportTests.swift",
    ("    @Test(.timeLimit(.minutes(1)))\n    func cachedPaint", r'''    @Test(.timeLimit(.minutes(1)))
    func routingReplacesAWorkPinAndInheritsAgain() async throws {
        let fixture = try WorkCLIFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        try await fixture.prepare()
        try Data("agents: [claude]\nclaude: {model: fable}\n".utf8)
            .write(to: fixture.repo.appending(path: ".lf/config.yaml"))
        let work = try await fixture.createWork("Tune routes")
        try await withLiveWindow(fixture, showing: work) { window in
            let transport = window.store.transport
            let before = try await transport.routing(for: work)
            let source = ConfigLayerSource.workSetting(workId: work)
            _ = try await transport.setSetting("pi", for: "skill.implement.agent", in: work)
            let pinned = try await transport.routing(for: work)
            #expect(pinned["implement"] == .resolved(agentOrder: AgentOrder(order: ["pi"], pinned: true), source: source))

            try await transport.preferAgent("codex", for: "implement", in: work)
            let preferred = try await transport.routing(for: work)
            let order = ["codex", "claude:fable", "claude:opus", "claude:sonnet", "claude:haiku"]
            #expect(preferred["implement"] == .resolved(agentOrder: AgentOrder(order: order, pinned: false), source: source))
            let layers = try await transport.setting("skill.implement.agent", in: work)
            #expect(layers.layers.contains { $0.source == source && $0.value == .set(value: .string("codex")) })

            try await transport.preferAgent(nil, for: "implement", in: work)
            let inherited = try await transport.routing(for: work)
            #expect(inherited == before)
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func cachedPaint'''))
for path in ["LoopflowTests/RepositoriesTests.swift", "../tests/fixtures/dto/contract_work.json", "../rust/loopflow-execution/tests/fixtures/dto/server/work_detail.json"]:
    edit(path,('"agents.implement"', '"skill.implement.agent"'))
