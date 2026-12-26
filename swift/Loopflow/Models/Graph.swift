// Compiled graphs and catalogs projected by Rust.

import Foundation

public struct CompiledGraph: Decodable, Sendable, Hashable {
    public let name: String
    public let steps: [GraphNode]

    public init(name: String, steps: [GraphNode]) {
        self.name = name; self.steps = steps
    }

    /// Locate an exact captured occurrence, including nested XOR paths.
    public func node(_ key: UInt32) -> GraphNode? {
        func find(_ nodes: [GraphNode]) -> GraphNode? {
            for node in nodes {
                if node.key == key { return node }
                for path in node.paths {
                    if let found = find(path.steps) { return found }
                }
            }
            return nil
        }
        return find(steps)
    }
}

public struct GraphNode: Decodable, Sendable, Hashable {
    /// Captured preorder ID, local to this Graph and including all XOR alternatives.
    public let key: UInt32
    /// Authored occurrence name; never used as graph identity.
    public let id: String?
    /// Literal skill name, operation, breakpoint, or XOR router.
    public let label: String
    public let kind: GraphNodeKind
    public let returnsTo: UInt32?
    /// Composed Graphs this occurrence came from, outermost first.
    public let sources: [String]
    public let paths: [CompiledGraphPath]

    /// Includes this node and every descendant, without interpreting an ID as a path.
    public func contains(_ key: UInt32) -> Bool {
        self.key == key || paths.contains { $0.steps.contains { $0.contains(key) } }
    }

    enum CodingKeys: String, CodingKey {
        case key, id, label, kind, sources, paths
        case returnsTo = "returns_to"
    }
}

public enum GraphNodeKind: String, Decodable, Sendable, Hashable {
    case breakpoint
    case skill
    case op
    case xor
}

public struct CompiledGraphPath: Decodable, Sendable, Hashable {
    public let name: String
    public let description: String
    public let steps: [GraphNode]
}

/// One autonomous definition, including an invalid local source.
public struct GraphCatalogEntry: Decodable, Sendable, Hashable, Identifiable {
    public let name: String
    /// Its `description:` line; nil when the file has none or does not load.
    public let description: String?
    public let source: String?
    public let compiled: CompiledGraph?
    public let composition: GraphComposition?
    /// The Graph as a Task's workflow line draws it; nil exactly when `compiled` is.
    public let workflow: WorkflowOutline?
    public let unavailable: String?
    /// The Graphs that include this one with `graph:`; empty for a Graph people start with.
    public let includedBy: [String]
    /// What it runs for: a Task, or a Wave's own operation.
    public let runs: GraphSubject
    public var id: String { name }

    enum CodingKeys: String, CodingKey {
        case name, description, source, compiled, composition, workflow, unavailable, runs
        case includedBy = "included_by"
    }

    public init(from decoder: any Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        name = try values.decode(String.self, forKey: .name)
        description = try values.decode(String?.self, forKey: .description)
        source = try values.decode(String?.self, forKey: .source)
        compiled = try values.decode(CompiledGraph?.self, forKey: .compiled)
        composition = try values.decode(GraphComposition?.self, forKey: .composition)
        workflow = try values.decode(WorkflowOutline?.self, forKey: .workflow)
        unavailable = try values.decode(String?.self, forKey: .unavailable)
        includedBy = try values.decode([String].self, forKey: .includedBy)
        runs = try values.decode(GraphSubject.self, forKey: .runs)
    }
}

/// What a Graph is started on.
public enum GraphSubject: String, Decodable, Sendable, Hashable {
    case task, wave
}

public enum GraphDelivery: String, Codable, Sendable, CaseIterable {
    case publish, land
}

/// A Graph as the workflow line shows it before any Task stands on it.
public struct WorkflowOutline: Codable, Sendable, Hashable {
    public let delivery: GraphDelivery?
    public let start: WorkflowControl
    /// The Graph's top-level steps in order, as `TaskGraph.steps` carries them.
    public let steps: [TaskGraph.Step]
    /// Every breakpoint in order, composed Graphs and XOR paths included.
    public let breakpoints: [String]
    /// "You take part at after-explore and after-ship-review." or "Runs on its own."
    public let sentence: String

    private enum CodingKeys: String, CodingKey {
        case delivery, start, steps, breakpoints, sentence
    }

    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        delivery = try values.decode(GraphDelivery?.self, forKey: .delivery)
        start = try values.decode(WorkflowControl.self, forKey: .start)
        steps = try values.decode([TaskGraph.Step].self, forKey: .steps)
        breakpoints = try values.decode([String].self, forKey: .breakpoints)
        sentence = try values.decode(String.self, forKey: .sentence)
    }

    public func encode(to encoder: Encoder) throws {
        var values = encoder.container(keyedBy: CodingKeys.self)
        try values.encode(delivery, forKey: .delivery)
        try values.encode(start, forKey: .start)
        try values.encode(steps, forKey: .steps)
        try values.encode(breakpoints, forKey: .breakpoints)
        try values.encode(sentence, forKey: .sentence)
    }
}

/// Formatting only: order and nesting are supplied by Rust's captured definition.
public func graphIterationLabel(_ levels: [[UInt32]]) -> String? {
    let counts = levels.flatMap { $0 }
    let passes = counts.enumerated().filter { $0.element > 0 }.map { index, count in
        counts.count == 1 ? "pass \(UInt64(count) + 1)" : "loop \(index + 1) pass \(UInt64(count) + 1)"
    }
    return passes.isEmpty ? nil : passes.joined(separator: ", ")
}

/// Template-local disclosure IDs never identify execution or an invocation.
public struct GraphComposition: Decodable, Sendable, Hashable {
    public let revision: String
    public let items: [GraphCompositionItem]
}

public indirect enum GraphCompositionItem: Decodable, Sendable, Hashable, Identifiable {
    case node(key: UInt32, paths: [String: [GraphCompositionItem]])
    case group(id: String, name: String, items: [GraphCompositionItem])

    public var id: String {
        switch self {
        case .node(let key, _): "node-\(key)"
        case .group(let id, _, _): id
        }
    }

    private enum CodingKeys: String, CodingKey { case kind, key, paths, id, name, items }
    private enum Kind: String, Decodable { case node, group }
    public init(from decoder: Decoder) throws {
        let value = try decoder.container(keyedBy: CodingKeys.self)
        switch try value.decode(Kind.self, forKey: .kind) {
        case .node:
            self = .node(key: try value.decode(UInt32.self, forKey: .key),
                         paths: try value.decode([String: [GraphCompositionItem]].self, forKey: .paths))
        case .group:
            self = .group(id: try value.decode(String.self, forKey: .id),
                          name: try value.decode(String.self, forKey: .name),
                          items: try value.decode([GraphCompositionItem].self, forKey: .items))
        }
    }

    public var nodeKeys: [UInt32] {
        switch self {
        case .node(let key, let paths): [key] + paths.keys.sorted().flatMap { paths[$0]!.flatMap(\.nodeKeys) }
        case .group(_, _, let items): items.flatMap(\.nodeKeys)
        }
    }
}
