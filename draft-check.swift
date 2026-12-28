import Foundation

public struct UnixSeconds: RawRepresentable, Codable, Hashable, Sendable {
    public let rawValue: Int64

    public init(rawValue: Int64) {
        self.rawValue = rawValue
    }

    public var date: Date { Date(timeIntervalSince1970: Double(rawValue)) }
}

public struct UnixMillis: RawRepresentable, Codable, Hashable, Sendable {
    public let rawValue: Int64

    public init(rawValue: Int64) {
        self.rawValue = rawValue
    }

    public var date: Date { Date(timeIntervalSince1970: Double(rawValue) / 1000) }
}

public struct ProviderTimestamp: RawRepresentable, Codable, Hashable, Sendable {
    public let rawValue: String

    public init(rawValue: String) {
        self.rawValue = rawValue
    }
}
import Foundation

/// The install that reads and drafts, independent of its server connection.
public struct ContinuitySeat: Codable, Equatable, Sendable {
    public let id: String
    public let device: String

    private enum CodingKeys: String, CodingKey, CaseIterable { case id, device }

    public init(id: String, device: String) {
        self.id = id
        self.device = device
    }

    @MainActor public static func installation(device: String) -> Self {
        let key = "session-continuity-seat-\(device)"
        let defaults = UserDefaults.standard
        let id = defaults.string(forKey: key) ?? UUID().uuidString
        defaults.set(id, forKey: key)
        return Self(id: id, device: device)
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        id = try fields.decode(String.self, forKey: .id)
        device = try fields.decode(String.self, forKey: .device)
    }
}

/// Broadcast metadata, never the text of the draft.
public struct SessionDraft: Codable, Equatable, Sendable {
    public let id: String
    public let holder: ContinuitySeat
    public let charCount: UInt32
    /// Unix milliseconds.
    public let updatedAt: UnixMillis
    public let revision: String

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case id, holder, charCount = "char_count", updatedAt = "updated_at", revision
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        id = try fields.decode(String.self, forKey: .id)
        holder = try fields.decode(ContinuitySeat.self, forKey: .holder)
        charCount = try fields.decode(UInt32.self, forKey: .charCount)
        updatedAt = try fields.decode(UnixMillis.self, forKey: .updatedAt)
        revision = try fields.decode(String.self, forKey: .revision)
    }
}

public struct SessionReadingHandoff: Codable, Equatable, Sendable {
    public let from: ContinuitySeat
    public let lastReadKey: TranscriptItemKey
    /// Unix milliseconds.
    public let handedOffAt: UnixMillis

    public var recordedAt: Date { handedOffAt.date }

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case from, lastReadKey = "last_read_key", handedOffAt = "handed_off_at"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        from = try fields.decode(ContinuitySeat.self, forKey: .from)
        lastReadKey = try fields.decode(TranscriptItemKey.self, forKey: .lastReadKey)
        handedOffAt = try fields.decode(UnixMillis.self, forKey: .handedOffAt)
    }
}

public struct SessionContinuity: Codable, Equatable, Sendable {
    public let sessionId: String
    public let machineId: String?
    public let draft: SessionDraft?
    public let handoff: SessionReadingHandoff?
    public let claimedDraftId: String?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case sessionId = "session_id", machineId = "machine_id", draft, handoff, claimedDraftId = "claimed_draft_id"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        sessionId = try fields.decode(String.self, forKey: .sessionId)
        machineId = try fields.decode(String?.self, forKey: .machineId)
        draft = try fields.decode(SessionDraft?.self, forKey: .draft)
        handoff = try fields.decode(SessionReadingHandoff?.self, forKey: .handoff)
        claimedDraftId = try fields.decode(String?.self, forKey: .claimedDraftId)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(sessionId, forKey: .sessionId)
        try fields.encode(machineId, forKey: .machineId)
        try fields.encode(draft, forKey: .draft)
        try fields.encode(handoff, forKey: .handoff)
        try fields.encode(claimedDraftId, forKey: .claimedDraftId)
    }
}

public struct SessionDraftClaim: Codable, Equatable, Sendable {
    public let text: String
    public let continuity: SessionContinuity

    private enum CodingKeys: String, CodingKey, CaseIterable { case text, continuity }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        text = try fields.decode(String.self, forKey: .text)
        continuity = try fields.decode(SessionContinuity.self, forKey: .continuity)
    }
}
// The target contracts reject extra fields. The ordinary keyed container
// only exposes recognized keys, so inspect the wire keys before decoding.
extension Decoder {
    func contractFields<Key: CodingKey & CaseIterable>(_ type: Key.Type) throws -> KeyedDecodingContainer<Key> {
        try rejectUnknownContractFields(except: Key.allCases)
        return try container(keyedBy: type)
    }

    func rejectUnknownContractFields<Keys: Sequence>(except keys: Keys) throws where Keys.Element: CodingKey {
        try rejectUnknownContractFields(except: keys.map(\.stringValue))
    }

    func rejectUnknownContractFields(except keys: [String]) throws {
        let allowed = Set(keys)
        let fields = try container(keyedBy: ContractKey.self)
        if let unexpected = fields.allKeys.first(where: { !allowed.contains($0.stringValue) }) {
            throw DecodingError.dataCorruptedError(
                forKey: unexpected, in: fields, debugDescription: "Unknown contract field"
            )
        }
    }
}

private struct ContractKey: CodingKey {
    let stringValue: String
    var intValue: Int? { nil }

    init?(stringValue: String) { self.stringValue = stringValue }
    init?(intValue: Int) { return nil }
}

public struct TranscriptItemKey: Codable, Hashable, Sendable {
    public let sourceGen: String
    public let recordLocator: String
    public let partOrdinal: UInt32

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case sourceGen = "source_gen", recordLocator = "record_locator", partOrdinal = "part_ordinal"
    }

    public init(sourceGen: String, recordLocator: String, partOrdinal: UInt32) {
        self.sourceGen = sourceGen
        self.recordLocator = recordLocator
        self.partOrdinal = partOrdinal
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        sourceGen = try fields.decode(String.self, forKey: .sourceGen)
        recordLocator = try fields.decode(String.self, forKey: .recordLocator)
        partOrdinal = try fields.decode(UInt32.self, forKey: .partOrdinal)
    }
}
public enum SteerDeliveryMode: String, CaseIterable, Codable, Sendable {
    case immediate
    case afterTurn = "after_turn"

    public var label: String { self == .immediate ? "Steer" : "Queue" }
    var pendingLabel: String { self == .immediate ? "Sending" : "Queueing" }
    var alternate: Self { self == .immediate ? .afterTurn : .immediate }
}
public typealias ChatItemKey = TranscriptItemKey
public enum ChatAttachment: Codable, Equatable, Sendable {
    case shell(command: String, output: String, exitCode: Int32, truncated: Bool)
    case quote(text: String, source: ChatItemKey)
    case paste(String)
    case image(path: String, byteCount: Int)

    var wire: String {
        switch self {
        case let .shell(command, output, code, truncated):
            return Self.fenced("$ " + command + "\n" + output
                + (output.isEmpty || output.hasSuffix("\n") ? "" : "\n")
                + (truncated ? "[Output truncated]\n" : "") + "[Exit code: \(code)]")
        case let .quote(text, _):
            let normalized = text.replacingOccurrences(of: "\r\n", with: "\n")
                .replacingOccurrences(of: "\r", with: "\n")
            return normalized.components(separatedBy: "\n").map { "> " + $0 }.joined(separator: "\n")
        case .paste(let text):
            return Self.fenced(text)
        case .image(let path, _):
            return path
        }
    }

    private static func fenced(_ text: String) -> String {
        var longest = 2
        var run = 0
        for byte in text.utf8 {
            run = byte == 96 ? run + 1 : 0
            longest = max(longest, run)
        }
        let fence = String(repeating: "`", count: longest + 1)
        return fence + "\n" + text + (text.hasSuffix("\n") ? "" : "\n") + fence
    }
}
import Foundation
import Observation

public struct PendingSessionSteer: Codable, Equatable, Sendable {
    let id: String
    let body: String
    public let machineID: String?
    let sessionID: String
    let task: String?
    // Older phone records omitted delivery and stored only a failure flag.
    var delivery: SteerDeliveryMode?
    var failed: Bool?
    var failureReason: String?
    var rejection: String? { failureReason ?? (failed == true ? "The Machine rejected this steer." : nil) }

}
struct SavedChatDraft: Codable, Equatable {
    var id: String?
    var text = ""
    var attachments: [ChatAttachment] = []
    var confirmed = false
    var pending: [PendingSessionSteer] = []
}
extension SavedChatDraft {
    init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        text = try fields.decode(String.self, forKey: .text)
        pending = try fields.decode([PendingSessionSteer].self, forKey: .pending)
        // The original iPhone file contained just text and pending requests.
        attachments = try fields.decodeIfPresent([ChatAttachment].self, forKey: .attachments) ?? []
        id = try fields.decodeIfPresent(String.self, forKey: .id)
        confirmed = try fields.decodeIfPresent(Bool.self, forKey: .confirmed) ?? false
    }
}
let decoder = JSONDecoder()
let encoder = JSONEncoder()
let wire = try Data(contentsOf: URL(fileURLWithPath:"tests/fixtures/dto/session_continuity.json"))
let state = try decoder.decode(SessionContinuity.self, from: wire)
let encoded = try encoder.encode(state)
var fields = try JSONSerialization.jsonObject(with:encoded) as! [String:Any]
precondition(fields.removeValue(forKey:"claimed_draft_id") is NSNull)
let missing = try JSONSerialization.data(withJSONObject:fields)
precondition((try? decoder.decode(SessionContinuity.self,from:missing)) == nil)
let answer = try Data(contentsOf: URL(fileURLWithPath:"rust/loopflow-execution/tests/fixtures/dto/server/session_draft_claim_answer.json"))
let envelope = try JSONSerialization.jsonObject(with: answer) as! [String:Any]
let claim = try decoder.decode(SessionDraftClaim.self,from:JSONSerialization.data(withJSONObject:envelope["result"]!))
precondition(claim.continuity.claimedDraftId == state.draft!.id)
let legacy = Data(#"{"id":"D1","text":"saved","pending":[],"confirmedRevision":"R1"}"#.utf8)
var local = try decoder.decode(SavedChatDraft.self, from:legacy)
precondition(!local.confirmed && local.id == "D1" && local.text == "saved")
local.confirmed = true
let saved = try JSONSerialization.jsonObject(with:encoder.encode(local)) as! [String:Any]
precondition(saved["confirmed"] as? Bool == true && saved["confirmedRevision"] == nil)
print("Swift continuity fixtures and draft upgrade passed")
