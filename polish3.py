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
edit("../tests/fixtures/dto/server_schema.json", ('"agents.implement"', '"skill.implement.agent"'))
edit("../tests/fixtures/dto/contract_config_routes.json",
    ('["codex", "pi"]', '["codex:sol", "pi"]'),
    ('task_00000000000040008000000000000015', 'repo_00000000000000000000000000000002'),
    ('repo_00000000000040008000000000000001', 'repo_00000000000000000000000000000002'))
edit("LoopflowTests/ContractFixtureTests.swift",
    (('        #expect(routes["implement"]', '        #expect(routes["polish"]'), '''        let repo = WorkId("repo_00000000000000000000000000000002")
        #expect(routes["implement"] == .resolved(
            agentOrder: AgentOrder(order: ["codex:sol", "pi"], pinned: false), source: .workSetting(workId: repo)))
        #expect(routes["design"] == .resolved(
            agentOrder: AgentOrder(order: ["claude:opus"], pinned: true), source: .repoFile(workId: repo)))
'''),
    ("    @Test func configKeeps", '''    @Test func skillRoutesRejectEmptyOrdersAndFieldsFromOtherCases() throws {
        for json in [
            #"{"kind":"resolved","agent_order":{"order":[],"pinned":true},"source":null}"#,
            #"{"kind":"unselected","source":null}"#,
            #"{"kind":"invalid","error":"broken","source":null}"#,
        ] {
            #expect(throws: DecodingError.self) { try JSONDecoder().decode(SkillRoute.self, from: Data(json.utf8)) }
        }
    }

    @Test func configKeeps'''))
edit("Loopflow/Models/Contract/SystemContract.swift",
    ('        pinned = try fields.decode(Bool.self, forKey: .pinned)', '''        guard !order.isEmpty else {
            throw DecodingError.dataCorruptedError(forKey: .order, in: fields, debugDescription: "Missing first agent")
        }
        pinned = try fields.decode(Bool.self, forKey: .pinned)'''))
edit("LoopflowTests/WorkFixtureTransport.swift",
    (('            if case .resolved(let order, .repoFile)', '            let key = "skill.'),r'''            switch route {
            case .resolved(_, .repoFile(let repo)):
                if !chain.contains(where: { $0.id == repo }) { routes[skill] = .unselected }
                else { continue } // A preference can't replace the shared file's pin.
            case .resolved(_, .workSetting(let owner)) where !chain.contains(where: { $0.id == owner }):
                routes[skill] = .unselected
            default: break
            }
'''),
    ('''            // Use the wire fixture's Git example for the Implement row of the matrix.
            sources.append((source, key == "skill.implement.agent" ? declared(source) : .inherited))''', '''            let shared: ConfigValue = switch key {
            case "skill.implement.agent": declared(source)
            case "skill.design.agent": .set(value: .string("claude:opus"))
            default: .inherited
            }
            sources.append((source, shared))'''))
edit("LoopflowMac/Work/WorkRoutingMatrixView.swift",
    ("            catch { if !Task.isCancelled { routingError = FailureText(error) } }", """            catch {
                guard !Task.isCancelled else { return }
                routes = [:]
                routingError = FailureText(error)
            }"""),
    ("                    routes = [:]\n                    routingAttempt", "                    routingAttempt"),
    ("case let .resolved(order, source):","case let .resolved(agents, source):"),
    ("order.pinned","agents.pinned"),("order.order","agents.order"),
    ("case .workSetting(let id), .localWorkSetting(let id):",r'''case .localWorkSetting(let id): "\(projection.work(id)?.title ?? id.rawValue) (local)"
        case .workSetting(let id):'''))
