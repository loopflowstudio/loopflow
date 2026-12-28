import SwiftUI
public struct TranscriptSession: Equatable, Sendable {}
enum ReviewPageItem { static func isCompiledPath(_ s:String)->Bool { false } }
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

public enum TranscriptTurnState: String, Codable, Sendable { case running, ended, interrupted }

public enum TranscriptTurnProvenance: Codable, Equatable, Sendable {
    case continued
    case retried(step: String, reason: String)

    private enum CodingKeys: String, CodingKey { case kind, step, reason }
    private enum Kind: String, Codable { case continued, retried }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        switch try fields.decode(Kind.self, forKey: .kind) {
        case .continued:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind])
            self = .continued
        case .retried:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .step, .reason])
            self = .retried(step: try fields.decode(String.self, forKey: .step),
                            reason: try fields.decode(String.self, forKey: .reason))
        }
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .continued:
            try fields.encode(Kind.continued, forKey: .kind)
        case .retried(let step, let reason):
            try fields.encode(Kind.retried, forKey: .kind)
            try fields.encode(step, forKey: .step)
            try fields.encode(reason, forKey: .reason)
        }
    }
}

/// Identity is independent of the text a tool may add to the item later.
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

public enum TranscriptRequestSource: String, Codable, Sendable { case person, injected }
public enum TranscriptToolEffect: String, Codable, Sendable { case reads, runs, edits, other }
public enum TranscriptToolStatus: String, Codable, Sendable { case pending, running, completed, failed, interrupted }

public struct TranscriptToolSubject: Codable, Equatable, Sendable {
    public enum Kind: String, Codable, Sendable { case file, command, query, url }

    public let kind: Kind
    public let text: String

    private enum CodingKeys: String, CodingKey, CaseIterable { case kind, text }

    public init(kind: Kind, text: String) {
        self.kind = kind
        self.text = text
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        kind = try fields.decode(Kind.self, forKey: .kind)
        text = try fields.decode(String.self, forKey: .text)
    }
}

func transcriptWithDirectories(_ directories: String...) -> ChatTranscript {
    let tools = directories.enumerated().map { index, directory in
        ChatItem(key: .init(sourceGen: "test", recordLocator: String(index), partOrdinal: 0),
                 content: .tool(name: "bash", effect: .runs, status: .completed, input: nil, output: nil,
                                duration: nil, workingDirectory: directory))
    }
    let turn = ChatTurn(key: tools.first?.key, conversation: .init(harness: "claude", agentSessionID: "test"),
                        state: .ended, items: tools)
    return ChatTranscript(source: .read, turns: [turn])
}
@MainActor struct Harness {
struct Reading { var value:ChatTranscript? }
struct Model { let reading:Reading }
let model: Model
struct Actions {
let openLink:(TerminalHyperlink)->Void
let openTask:((String)->Void)? = nil
let openPullRequest:(UInt64)->Void = { _ in }
}
let actions: Actions
    func linkAction(before key: ChatItemKey?) -> OpenURLAction {
        OpenURLAction { url in
            let directories = key.flatMap { model.reading.value?.toolWorkingDirectories(before: $0) } ?? []
            if url.scheme?.lowercased() == MarkdownReference.scheme {
                guard let reference = MarkdownReference(url: url) else { return .discarded }
                switch reference {
                case .file(let path, let line):
                    actions.openLink(TerminalHyperlink(path: path, line: line, directories: directories))
                case .task(let id): actions.openTask?(id)
                case .pullRequest(let number): actions.openPullRequest(number)
                }
            } else {
                actions.openLink(TerminalHyperlink(url: url, directories: directories))
            }
            return .handled
        }
    }
}
@main struct Run {
@MainActor static func main() async {
let capped = transcriptWithDirectories("a","b","c","d","e","f","g","h","i","h")
precondition(capped.toolWorkingDirectories() == ["h","i","g","f","e","d","c","b"])
let t = transcriptWithDirectories("swift","rust")
let key = t.turns[0].items[1].key
var opened:[TerminalHyperlink]=[]
let h = Harness(model:.init(reading:.init(value:t)),actions:.init(openLink:{opened.append($0)}))
let open = h.linkAction(before:key)
open(MarkdownReference.file(path:"README.md",line:8).url!)
open(URL(string:"../AGENTS.md:12")!)
open(URL(string:"Package.swift:4")!)
open(URL(string:"Loopflow/Foo.swift:2")!)
let cwd = FileManager.default.currentDirectoryPath
func reference(_ link:TerminalHyperlink)->CheckoutFileReference {
 guard case .file(let f) = link, let ref=f.reference(in:cwd) else { fatalError("bad link: \\(link)") }
 return ref
}
let files=opened.map(reference)
print(files)
precondition(files.map(\.path)==["swift/README.md","AGENTS.md","swift/Package.swift","swift/Loopflow/Foo.swift"])
precondition(files.map(\.line)==[8,12,4,2])
for target in ["README.md","./Package.swift:4","./AGENTS.md:12"] {
 let ref=reference(.init(target:target, transcript:t, reportedDirectory:cwd))
 let path=await ref.resolvedPath { @Sendable in !FileManager.default.fileExists(atPath:$0) }
 print(target,path)
 precondition(path == (target=="README.md" ? "swift/README.md" : target.contains("Package") ? "swift/Package.swift" : "AGENTS.md"))
}
let shell=reference(.init(target:"README.md",transcript:nil,reportedDirectory:cwd))
precondition(shell.path=="README.md" && shell.fallbacks.isEmpty)
}
}
