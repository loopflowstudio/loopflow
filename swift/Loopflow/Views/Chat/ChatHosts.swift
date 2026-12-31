import SwiftUI

/// A replacement pane can mount before its predecessor leaves the same window.
@MainActor
public final class ChatHosts {
    public struct ID: Hashable, Sendable {
        public let pane: UUID
        public let window: UUID

        public init(pane: UUID, window: UUID) {
            self.pane = pane
            self.window = window
        }
    }

    public struct Host: Equatable, Sendable {
        public enum Showing: Sendable { case chat, terminal }

        public let showing: Showing
        public let covered: Bool

        public init(showing: Showing, covered: Bool) {
            self.showing = showing
            self.covered = covered
        }
    }

    private var panes: [ID: Host] = [:]

    public var isEmpty: Bool { panes.isEmpty }
    public var drawable: Bool { panes.values.contains { !$0.covered } }
    public var drawableChat: Bool { panes.values.contains { !$0.covered && $0.showing == .chat } }

    // A covered Chat still has a mounted scroll view.
    public func hasChat(outside window: UUID?) -> Bool {
        panes.contains { id, host in id.window != window && host.showing == .chat }
    }

    public func set(_ host: Host, for id: ID) {
        panes[id] = host
    }

    @discardableResult
    public func remove(_ id: ID) -> Bool {
        panes.removeValue(forKey: id) != nil
    }
}

public extension EnvironmentValues {
    @Entry var chatHost: ChatHosts.ID?
}
