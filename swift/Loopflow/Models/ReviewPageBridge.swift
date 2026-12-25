import Foundation

/// The compiled page's ready/sync handshake used by both WebKit hosts.
public struct ReviewPageBridge {
    public static let stamp = #"<script type="application/json" id="lf-page">"#
    public static let handlerName = "loopflow"
    public static let applyState = "window.__lfDesktopApplyState?.(state);"
    let comments: ReviewComments
    let path: String

    public init(comments: ReviewComments, path: String) {
        self.comments = comments
        self.path = path
    }

    @MainActor
    public func reply(to payload: [String: Any]) -> Any {
        guard let buildID = payload["build_id"] as? String else { return NSNull() }
        switch payload["type"] as? String {
        case "ready":
            return Self.foundationState(comments.pageReady(path: path, buildID: buildID))
        case "sync":
            if let raw = payload["state"], JSONSerialization.isValidJSONObject(raw),
               let data = try? JSONSerialization.data(withJSONObject: raw),
               let state = try? JSONDecoder().decode(JSONValue.self, from: data) {
                let references = (payload["items"] as? [String] ?? []).filter { !$0.isEmpty }
                comments.syncPage(path: path, buildID: buildID, state: state, items: references)
            }
            return NSNull()
        default:
            return NSNull()
        }
    }

    public static func foundationState(_ state: JSONValue?) -> Any {
        guard let state, let data = try? JSONEncoder().encode(state) else { return NSNull() }
        return (try? JSONSerialization.jsonObject(with: data, options: .fragmentsAllowed)) ?? NSNull()
    }
}
