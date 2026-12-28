#if os(macOS)
import Foundation
import Loopflow
import Testing
@testable import LoopflowMac

@Suite("Configuration destinations")
struct ConfigurationSettingsTests {
    @Test func settingsOffersOpenAreasAndParentTasksAsWaves() throws {
        func work(_ id: String, _ kind: WorkKind, parent: String?, trackerKind: String? = nil,
                  ended: Bool = false) -> [String: Any] {
            let tracker: Any = trackerKind.map {
                ["provider": "linear", "kind": $0, "external_id": id, "identifier": NSNull(), "url": NSNull()] as [String: Any]
            } ?? NSNull()
            let end: Any = ended ? ["at": 1, "reason": "completed"] as [String: Any] : NSNull()
            let repository: Any = kind == .repository ? ["remote_url": NSNull()] as Any : NSNull()
            return ["id": id, "kind": kind.rawValue, "parent_id": parent ?? NSNull(), "short_name": id,
                    "title": id, "repository": repository, "tracker": tracker, "doc": NSNull(), "chat": NSNull(),
                    "ended": end, "rank": 0, "owner": NSNull()]
        }
        let rows = [
            work("repo", .repository, parent: nil),
            work("product", .task, parent: "repo", trackerKind: "issue"),
            work("mobile", .area, parent: "product", trackerKind: "project"),
            work("ship", .task, parent: "product", trackerKind: "issue"),
            work("release", .area, parent: "repo"),
            work("dual", .task, parent: "repo", trackerKind: "project"),
            work("retired", .area, parent: "repo", ended: true),
            work("hidden", .area, parent: "retired"),
            work("other", .area, parent: nil),
        ]
        let works = try JSONDecoder().decode([Work].self, from: JSONSerialization.data(withJSONObject: rows))
        let scopes = WorkScopes(works: works)
        let waves = SettingsProjects.waves(under: WorkId("repo"), in: scopes)
        #expect(waves.map(\.name) == ["product", "product/mobile", "release"])
        #expect(scopes.canScope(WorkId("product")))
        #expect(!scopes.canScope(WorkId("release")))
    }

    @Test func checkoutScopeAndCheckedEditShareTheRustWireShape() throws {
        let fixture = try JSONDecoder().decode([String: JSONValue].self, from:
            loadFixtureData("configuration_scope.json"))
        func json(_ value: some Encodable) throws -> JSONValue {
            try JSONDecoder().decode(JSONValue.self, from: JSONEncoder().encode(value))
        }
        let scope = try JSONDecoder().decode(ConfigurationScope.self, from: JSONEncoder().encode(fixture["scope"]))
        #expect(try json(scope) == fixture["scope"])
        let mine = try #require(scope.files.first { $0.owner == .personalRepository })
        #expect(mine.editable)
        let shared = try #require(scope.files.first { $0.owner == .sharedRepository })
        #expect(!shared.editable)
        #expect(shared.slots["context.diff"] != nil)
        #expect(shared.declaration("context.diff") == nil)
        guard case .object(var incomplete) = try json(shared) else { Issue.record("Expected a file"); return }
        incomplete.removeValue(forKey: "editable")
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(ConfigurationScope.File.self, from: JSONEncoder().encode(incomplete))
        }
        #expect(try json(ServedRead.configScope(directory: "/project", workId: nil, target: .general)) == fixture["read"])
        #expect(try json(ConfigOperation.configEdit(destination: mine.destination, key: "context.diff", expected: try #require(mine.slots["context.diff"]).entries, change: .reset)) == fixture["write"])
        #expect(try json(ConfigOperation.configPreview(destination: mine.destination, key: "context.diff", expected: try #require(mine.slots["context.diff"]).entries, change: .reset)) == fixture["preview"])
        let result = try JSONDecoder().decode(MoveResult.self, from: JSONEncoder().encode(fixture["move_result"]))
        guard case .preview(let preview) = result else { Issue.record("Expected a move preview"); return }
        let id = "8ae21a68-8940-4553-a3ab-135133925e35"
        let wave = JSONValue.object(["kind": .string("personal_wave"), "repo": .string("/project"), "wave": .string(id)])
        #expect(try json(ConfigOperation.configPromote(destination: wave, key: "context.diff", work: WorkId(id), action: .confirm(preview))) == fixture["promote"])
        let receipt = try JSONDecoder().decode(ConfigurationEditReceipt.self, from: JSONEncoder().encode(fixture["receipt"]))
        #expect(try json(receipt) == fixture["receipt"])
    }

    @Test func nullableDeclarationsKeepAbsentNullAndFalseDistinct() throws {
        for (json, expected) in [
            (#"{"kind":"absent"}"#, ConfigurationScope.Authored.absent),
            (#"{"kind":"present","value":null}"#, .present(.null)),
            (#"{"kind":"present","value":false}"#, .present(.bool(false)))
        ] {
            let decoded = try JSONDecoder().decode(ConfigurationScope.Authored.self, from: Data(json.utf8))
            #expect(decoded == expected)
        }
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(ConfigurationScope.Authored.self, from: Data(#"{"kind":"present"}"#.utf8))
        }
    }

    @Test func rowsSummarizeMapsAndListsInWords() {
        #expect(JSONValue.object(["name": .null]).settingsText == "None")
        #expect(JSONValue.object(["linear_requests": .bool(false)]).settingsText == "Linear Requests: Off")
        #expect(JSONValue.object([:]).settingsText == "Empty")
        #expect(JSONValue.array([]).settingsText == "Empty list")
        #expect(JSONValue.null.settingsText == "None")
        #expect(JSONValue.array([.string("README.md"), .string("docs/")]).settingsText == "README.md, docs/")
        #expect(JSONValue.object(["groups": .array([.string("a")])]).settingsText == #"{"groups":["a"]}"#)
    }

    @Test func catalogueIncludesFeatureCategory() throws {
        let fixture = try loadFixtureData("configuration_catalog.json")
        let catalogue = try JSONDecoder().decode([ConfigurationDefinition].self, from: fixture)
        #expect(catalogue.map(\.key) == ["theme", "agent", "default_agent"])
        #expect(catalogue.map(\.unset) == [nil, "Use starting preference", "First in fallback order"])
        #expect(catalogue[0].category == "Desktop")
    }

    @Test func destinationKindsMatchTheRustFiles() throws {
        let files = try JSONDecoder().decode([JSONValue].self, from: loadFixtureData("configuration_destinations.json"))
        let owners = files.map { ConfigurationScope.File(destination: $0, editable: true, path: "", slots: [:]).owner }
        #expect(owners == [.personalGlobal, .personalRepository, .sharedRepository, .personalWave])
    }
}
#endif
