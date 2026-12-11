#if os(macOS)
import Foundation
import Loopflow
import SwiftUI
import Testing
import ViewInspector
@testable import LoopflowMac

@MainActor
struct ContextSettingsWorkflowTests {
    @Test func scopedEditsAndPromoteRoundTripThroughTheServer() async throws {
        let root = URL(fileURLWithPath: "/tmp/lf-scope-\(UUID().uuidString.prefix(8))").resolvingSymlinksInPath()
        let repo = root.appending(path: "project")
        let home = root.appending(path: "home")
        let fm = FileManager.default
        let waveID = "8ae21a68-8940-4553-a3ab-135133925e35"
        let wave = repo.appending(path: ".lf/wave/old")
        for dir in [home, wave, repo.appending(path: ".lf/skills"), repo.appending(path: ".lf/graphs")] {
            try fm.createDirectory(at: dir, withIntermediateDirectories: true)
        }
        defer { try? fm.removeItem(at: root) }
        try Data("---\nid: \(waveID)\nagent: codex\n---\nA Wave.\n".utf8).write(to: wave.appending(path: "GOAL.md"))
        try Data("- step: {name: probe, id: work}\n- probe\n".utf8).write(to: repo.appending(path: ".lf/graphs/review.yaml"))
        try Data("Probe.\n".utf8).write(to: repo.appending(path: ".lf/skills/probe.md"))
        try Data("context: [README.md] # include\nrepo: {tracker: git}\n".utf8)
            .write(to: repo.appending(path: ".lf/config.yaml"))
        let lf = try BuiltLf(home: home, cwd: repo)
        _ = try await lf.run(["init", "-b", "main"], executable: "/usr/bin/git")
        let portfolio = try JSONSerialization.data(withJSONObject: ["mode": "manual", "paths": [repo.path]])
        _ = try await lf.run(["config", "set", "portfolio", String(decoding: portfolio, as: UTF8.self), "--global"])
        let server = LocalServerFixture(lf)
        let model = ScopedSettingsModel(location: server.location())
        let notices = NoticeCenter()
        model.select(checkout: repo.path)
        func scope(workId: WorkId? = nil, target: ConfigurationTarget = .general) async throws -> ConfigurationScope {
            try await ServerClient.read(
                .configScope(directory: repo.path, workId: workId, target: target),
                location: server.location()
            ).decode(ConfigurationScope.self)
        }
        func declaration(_ key: String, in owner: ConfigurationDestination) async throws -> SettingDeclaration {
            let reading = try await scope()
            return try #require(reading.files.first { $0.owner == owner }?.declaration(key))
        }
        func set(_ key: String, _ value: String, _ owner: ConfigurationDestination) async throws {
            let address = try await declaration(key, in: owner)
            let saved = await model.apply(.set(value), to: address, notices: notices, manager: nil)
            try #require(saved, "\(model.errors.values.first?.message ?? "Save failed")")
        }
        func cliValue(_ key: String, _ arguments: [String] = ["--local"]) async throws -> JSONValue {
            let output = try await lf.run(["config", "get", key, "--json"] + arguments)
            return try JSONDecoder().decode(ConfigurationFileValue.self, from: Data(output.utf8)).value
        }
        do {
            _ = try await server.status()
            #expect(try await declaration("context.docs", in: .personalRepository).slot.declared == .absent)
            try await set("context.docs", "[]", .personalRepository)
            #expect(try await cliValue("context.docs") == .array([]))
            #expect(try await scope().settings["context.docs"]?.value == .array([]))
            let mine = try await declaration("context.docs", in: .personalRepository)
            #expect(await model.apply(.reset, to: mine, notices: notices, manager: nil))
            #expect(try await cliValue("context.docs") == .null)
            #expect(try await scope().settings["context.docs"]?.value == .array([.string("README.md")]))

            try await set("agent", "claude", .sharedRepository)
            try await set("default_agent", "codex", .personalRepository)
            #expect(try await scope().settings["agent"]?.value == .string("claude"))
            #expect(try await cliValue("default_agent") == .string("codex"))
            try await set("repo.tracker", "{linear: {team: dev}}", .sharedRepository)
            #expect(try await cliValue("repo.tracker", ["--shared"]) == .object(["linear": .object(["team": .string("dev")])]))
            try await set("machine", "{session: local, tasks: local}", .personalRepository)
            try await set("machine", "{session: local, capacity: spare}", .personalRepository)
            #expect(try await cliValue("machine.tasks") == .null)
            #expect(try await cliValue("machine.capacity") == .string("spare"))

            try await set("diff_hidden", "[generated/**]", .personalRepository)
            let hidden = try #require(try await scope().settings["diff_hidden"])
            let graph = ServedRead.configShow(directory: repo.path, skill: nil, flow: "review", step: nil)
            let steps = try await ServerClient.read(graph, location: model.location).decode([SettingsTargetPicker.Step].self)
            #expect(steps.compactMap { $0.choice?.target } == [.step(graph: "review", step: "work"),
                                                              .step(graph: "review", step: "position:/1")])
            for (target, key) in [(ConfigurationTarget.skill("probe"), "skill.probe.context.diff"),
                                  (.step(graph: "review", step: "work"), "graphs.review.steps.work.context.diff")] {
                let reading = try await scope(target: target)
                let addressed = try #require(reading.files.first { $0.owner == .personalRepository }?.declaration("context.diff"))
                #expect(addressed.slot.key == key)
                #expect(await model.apply(.set("false"), to: addressed, notices: notices, manager: nil))
                #expect(try await scope(target: target).settings["context.diff"]?.value == .bool(false))
            }
            #expect(try await cliValue("context.diff") == .null)

            let source = try await declaration("default_agent", in: .personalRepository)
            let review = try #require(await model.promote(.preview, for: source, notices: notices, manager: nil))
            #expect(review.changes.count == 2)
            #expect(try await cliValue("default_agent", ["--shared"]) == .null)
            _ = await model.promote(.confirm(review), for: source, notices: notices, manager: nil)
            #expect(try await cliValue("default_agent", ["--shared"]) == .string("codex"))
            #expect(try await cliValue("default_agent") == .null)
            model.select(checkout: repo.path, wave: WorkId(waveID))
            try #require(notices.current?.action).perform()
            let deadline = ContinuousClock.now + .seconds(10)
            while try await cliValue("default_agent") == .null {
                try #require(ContinuousClock.now < deadline)
                try await Task.sleep(for: .milliseconds(20))
            }
            #expect(try await cliValue("default_agent", ["--shared"]) == .null)

            let selected = try await scope(workId: WorkId(waveID))
            #expect(selected.settings["agent"]?.value == .string("codex"))
            #expect(!selected.files.contains { $0.owner == .sharedWave })
        } catch {
            await server.stop()
            throw error
        }
        await server.stop()
    }
}
#endif
