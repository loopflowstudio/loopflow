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
        let fixture = try WorkCLIFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        let repo = fixture.repo
        let lf = fixture.lf
        for dir in [repo.appending(path: ".lf/skills"), repo.appending(path: ".lf/graphs")] {
            try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        }
        try Data("- step: {name: probe, id: work}\n- probe\n".utf8).write(to: repo.appending(path: ".lf/graphs/review.yaml"))
        try Data("Probe.\n".utf8).write(to: repo.appending(path: ".lf/skills/probe.md"))
        let config = repo.appending(path: ".lf/config.yaml")
        let sharedBytes = Data("context: [README.md] # include\nagent: claude\nrepo: {tracker: git}\n".utf8)
        try sharedBytes.write(to: config)
        try await fixture.prepare()
        let created = try await fixture.json(["work", "create", "--name", "probe", "--json"])
        let wave = WorkId(try #require((created["task"] as? [String: Any])?["id"] as? String))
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
        func declaration(_ key: String) async throws -> SettingDeclaration {
            let reading = try await scope()
            return try #require(reading.files.first { $0.owner == .personalRepository }?.declaration(key))
        }
        func set(_ key: String, _ value: String) async throws {
            let address = try await declaration(key)
            let saved = await model.apply(.set(value), to: address, notices: notices, manager: nil)
            try #require(saved, "\(model.errors.values.first?.message ?? "Save failed")")
        }
        func cliValue(_ key: String) async throws -> JSONValue {
            let output = try await lf.run(["config", "get", key, "--json", "--local"])
            return try JSONDecoder().decode(ConfigurationFileValue.self, from: Data(output.utf8)).value
        }
        do {
            _ = try await server.status()
            #expect(try await declaration("context.docs").slot.declared == .absent)
            try await set("context.docs", "[]")
            #expect(try await cliValue("context.docs") == .array([]))
            #expect(try await scope().settings["context.docs"]?.value == .array([]))
            let mine = try await declaration("context.docs")
            #expect(await model.apply(.reset, to: mine, notices: notices, manager: nil))
            #expect(try await cliValue("context.docs") == .null)
            #expect(try await scope().settings["context.docs"]?.value == .array([.string("README.md")]))

            let shared = try #require(try await scope().files.first { $0.owner == .sharedRepository })
            let tracker = try #require(shared.slots["repo.tracker"])
            do {
                _ = try await ServerClient.edit(.set("{linear: {team: dev}}"), destination: shared.destination,
                    key: tracker.key, expected: tracker.entries, location: model.location)
                Issue.record("Shared edit succeeded")
            } catch let error as ServerError {
                #expect(error.message.contains(".lf/config.yaml is read-only to lf"))
            }
            #expect(try Data(contentsOf: config) == sharedBytes)
            try await set("default_agent", "codex")
            #expect(try await scope().settings["agent"]?.value == .string("claude"))
            #expect(try await cliValue("default_agent") == .string("codex"))
            try await set("machine", "{session: local, tasks: local}")
            try await set("machine", "{session: local, capacity: spare}")
            #expect(try await cliValue("machine.tasks") == .null)
            #expect(try await cliValue("machine.capacity") == .string("spare"))

            try await set("diff_hidden", "[generated/**]")
            #expect(try await scope().settings["diff_hidden"]?.value == .array([.string("generated/**")]))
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

            model.select(checkout: repo.path, wave: wave)
            func waveDiff() async throws -> SettingDeclaration {
                let selected = try await scope(workId: wave)
                return try #require(selected.files.first { $0.owner == .personalWave }?.declaration("context.diff"))
            }
            async let _: Void = model.observe()
            try await eventually("Wave settings") { model.file?.owner == .personalWave }
            let initial = try #require(model.file?.declaration("context.diff"))
            try #require(await model.apply(.set("false"), to: initial, notices: notices, manager: nil))
            let pane = ScopedSettings(model: model, pane: .project, checkouts: [repo.path], projects: SettingsProjects(), notices: notices)
            let row = try pane.inspect().find(viewWithId: "context.diff")
            _ = try row.find(button: "Move to My Repository Settings…")
            let source = try row.find(ScopedSettingRow.self).actualView().declaration
            let review = try #require(await model.promote(.preview, for: source, notices: notices, manager: nil))
            #expect(review.changes.map(\.path) == [repo.appending(path: ".lf/config.local.yaml").path])
            #expect(try await cliValue("context.diff") == .null)
            _ = await model.promote(.confirm(review), for: source, notices: notices, manager: nil)
            try #require(try await cliValue("context.diff") == .bool(false))
            #expect(try await waveDiff().slot.declared == .absent)
            model.select(checkout: repo.path)
            try #require(notices.current?.action).perform()
            let deadline = ContinuousClock.now + .seconds(10)
            while try await cliValue("context.diff") != .null {
                try #require(ContinuousClock.now < deadline)
                try await Task.sleep(for: .milliseconds(20))
            }
            #expect(try await waveDiff().slot.declared == .present(.bool(false)))
            #expect(try Data(contentsOf: config) == sharedBytes)
        } catch {
            await server.stop()
            throw error
        }
        await server.stop()
    }
}
#endif
