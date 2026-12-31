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
edit("LoopflowMac/Repositories/RepositorySettings.swift",("extension ConfigExplain {","""extension ConfigExplain {
    var winningLayer: ConfigLayer? {
        layers.first { if case .set = $0.value { true } else { false } }
    }
"""))
edit("LoopflowMac/Work/WorkRoutingMatrixView.swift",
    ("[ConfigExplain] = []","[String: SkillRoute] = [:]"),
    (("            if let route = routes.first", "            }\n        }\n    }\n}\n\nstruct WorkRoutingTable"),"""            if let skill = editing, let route = routes[skill] {
                WorkRoutingEditSheet(window: window, scope: scope, skill: skill, route: route) {
                    routes = [:]
                    routingAttempt += 1
                }
"""),
    ("let routes: [ConfigExplain]","let routes: [String: SkillRoute]"),
    (("        let byKey =", "        if !keys.isEmpty"),"""        let skills = Set(routes.keys).union(bySkill.keys).sorted()
"""),
    ("if !keys.isEmpty","if !skills.isEmpty"),
    ('                        Text("Set by")','                        Text("Then")\n                        Text("Set by")'),
    (("                    ForEach(keys,", "                        let stats"),r"""                    ForEach(skills, id: \.self) { skill in
                        let route = routes[skill]
                        let cells = route.map { window.store.routingCells($0) }
"""),
    (("                            Text(workAgent", "                            Text(stats?"),"""                            Text(cells?.agent ?? "").font(Typography.mono)
                            Text(cells?.then ?? "").font(Typography.meta).foregroundStyle(palette.textSecondary)
                            Text(cells?.source ?? "").font(Typography.meta).foregroundStyle(palette.textSecondary)
"""),
    ("edit(key)", "edit(skill)"),
    ("Text(workAgent(token))","Text(token.settingsText)"),
    ("private struct WorkRoutingEditSheet", "struct WorkRoutingEditSheet"),
    ("    let route: ConfigExplain\n    let updated: (ConfigExplain) -> Void","""    let skill: String
    let route: SkillRoute
    let updated: () -> Void"""),
    ("    @State private var error: String?", """    @State private var layers: ConfigExplain?
    @State private var layerError: FailureText?
    @State private var saveError: FailureText?"""),
    (("            Text(\"Route ", "                .disabled(saving)"),r'''            Text("Route \(skill)").font(Typography.lede)
            switch route {
            case let .resolved(order, source):
                if order.pinned {
                    let by = source.map { " by \(window.store.routingSource($0))" } ?? ""
                    Text("Pinned to \(order.order[0])\(by).")
                    let here = source == .workSetting(workId: scope)
                        || (source == .personalRoot && window.store.projection.work(scope)?.kind == .personalRoot)
                    Text(here ? "Saving replaces the pin here with a preference." : "A preference here waits behind that pin.")
                        .foregroundStyle(palette.textSecondary)
                } else {
                    Text("Runs \(order.order.joined(separator: ", then ")).")
                }
            case .unselected: Text("Not selected")
            case .invalid(let error): Text(error).textSelection(.enabled)
            }
            Text("Change the personal setting at \(title). It applies to future launches.")
                .foregroundStyle(palette.textSecondary)
            if let layers {
                WorkRoutingLayers(window: window, route: layers)
            } else if let layerError {
                InlineCallout("Layers unavailable", failure: layerError)
            }
            InputField("Preferred agent (for example codex:sol)", text: $draft)
'''),
    ("if let error { Text(error).foregroundStyle(palette.failure) }",'if let saveError { InlineCallout("Couldn’t save preference", failure: saveError) }'),
    ('"Save Agent"','"Save Preference"'),
    (".interactiveDismissDisabled(saving)",r'''.interactiveDismissDisabled(saving)
        .task {
            do { layers = try await window.store.transport.setting("skill.\(skill).agent", in: scope) }
            catch { if !Task.isCancelled { layerError = FailureText(error) } }
        }'''),
    ("        error = nil", "        saveError = nil"),
    ("                updated(try await window.store.transport.setSetting(agent, for: route.key, in: scope))","""                try await window.store.transport.preferAgent(agent, for: skill, in: scope)
                updated()"""),
    ("self.error = error.localizedDescription", "saveError = FailureText(error)"),
    (("extension ConfigExplain {","    func routingSource"),'''private extension WorkStore {
    func routingCells(_ route: SkillRoute) -> (agent: String, then: String, source: String) {
        switch route {
        case let .resolved(order, source):
            (order.order[0], order.pinned ? "Pinned" : order.order.dropFirst().joined(separator: ", "),
             source.map(routingSource) ?? "")
        case .unselected: ("Not selected", "", "")
        case .invalid(let error): ("Invalid", error, "")
        }
    }

'''),
    (("private func workSkillName(", "func workCost("),""))
