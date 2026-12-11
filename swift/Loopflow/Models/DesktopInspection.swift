import Foundation

public struct DesktopOpening: Codable, Sendable, Equatable {
    public let revision: String
    public enum Status: String, Codable, Sendable { case opening, usable, failed }
    public let url: String
    public let status: Status
    public let reason: String?

    public init(revision: String, url: String, status: Status, reason: String?) {
        self.revision = revision
        self.url = url; self.status = status; self.reason = reason
    }
}

public enum DesktopActionScope: String, Codable, Sendable { case window, pane }

/// Children retain first/second order; a pane has no children. Values are copied
/// from MultiplexerStore at inspection, never written back as layout authority.
/// A shell tab carries its own occurrence and surface; a browser tab shares its pane's.
/// A shell surface's commands as its shell integration reports them: lines `run`
/// submitted, commands finished, and the last one's exit status. `lf desktop wait` reads it.
public struct DesktopCommandStatus: Codable, Sendable, Equatable {
    public let submitted: Int
    public let finished: Int
    public let exitStatus: Int?

    public init(submitted: Int, finished: Int, exitStatus: Int?) {
        self.submitted = submitted; self.finished = finished; self.exitStatus = exitStatus
    }
    public func encode(to encoder: Encoder) throws {
        var values = encoder.container(keyedBy: CodingKeys.self)
        try values.encode(submitted, forKey: .submitted)
        try values.encode(finished, forKey: .finished)
        try values.encode(exitStatus, forKey: .exitStatus)
    }
    enum CodingKeys: String, CodingKey { case submitted, finished; case exitStatus = "exit_status" }
}

/// An exact retained view, never a selector that follows current focus.
/// A read additionally requires the native surface incarnation. Neither grants input authority.
public struct DesktopPaneTarget: Codable, Sendable, Equatable {
    public let repository: String
    public let window: String
    public let work: WorkWorkspaceKey
    public let pane: String
    public let incarnation: String
    public let tab: String?

    public init(repository: String, window: String, work: WorkWorkspaceKey,
                pane: String, incarnation: String, tab: String?) {
        self.repository = repository; self.window = window; self.work = work; self.pane = pane; self.incarnation = incarnation; self.tab = tab
    }
    enum CodingKeys: String, CodingKey {
        case repository, window, work, pane, incarnation, tab
    }
    public func encode(to encoder: Encoder) throws {
        var values = encoder.container(keyedBy: CodingKeys.self)
        try values.encode(repository, forKey: .repository)
        try values.encode(window, forKey: .window)
        try values.encode(work, forKey: .work)
        try values.encode(pane, forKey: .pane)
        try values.encode(incarnation, forKey: .incarnation)
        try values.encode(tab, forKey: .tab)
    }
}

public enum DesktopKey: String, Codable, Sendable, CaseIterable {
    case enter, tab, escape, backspace, delete, left, right, up, down, home, end
}

/// A bounded observation of one native surface, independent of current focus.
public struct DesktopTextRequest: Codable, Sendable, Equatable {
    public let target: DesktopPaneTarget
    public let surface: String
    public let region: DesktopTextRegion
    public let maxBytes: Int

    public init(target: DesktopPaneTarget, surface: String, region: DesktopTextRegion, maxBytes: Int) {
        self.target = target; self.surface = surface; self.region = region; self.maxBytes = maxBytes
    }
    enum CodingKeys: String, CodingKey { case target, surface, region; case maxBytes = "max_bytes" }
}

public enum DesktopTextRegion: String, Codable, Sendable { case screen, scrollback, selection }

public enum DesktopTextUnavailable: String, Codable, Sendable {
    case missingSurface = "missing_surface"
    case notTerminal = "not_terminal"
}

/// Empty text is a successful observation, never a missing surface.
public enum DesktopTextResult: Codable, Sendable, Equatable {
    case available(text: String, truncated: Bool)
    case unavailable(reason: DesktopTextUnavailable)

    private enum CodingKeys: String, CodingKey { case status, text, truncated, reason }
    private enum Status: String, Codable { case available, unavailable }

    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        switch try values.decode(Status.self, forKey: .status) {
        case .available:
            self = .available(text: try values.decode(String.self, forKey: .text),
                              truncated: try values.decode(Bool.self, forKey: .truncated))
        case .unavailable:
            self = .unavailable(reason: try values.decode(DesktopTextUnavailable.self, forKey: .reason))
        }
    }
    public func encode(to encoder: Encoder) throws {
        var values = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .available(let text, let truncated):
            try values.encode(Status.available, forKey: .status)
            try values.encode(text, forKey: .text)
            try values.encode(truncated, forKey: .truncated)
        case .unavailable(let reason):
            try values.encode(Status.unavailable, forKey: .status)
            try values.encode(reason, forKey: .reason)
        }
    }
}
