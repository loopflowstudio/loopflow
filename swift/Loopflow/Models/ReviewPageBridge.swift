import CryptoKit
import Foundation

/// The document's state and verified capture reads for both WebKit hosts.
@MainActor
public final class ReviewPageBridge {
    nonisolated public static let stamp = #"<script type="application/json" id="lf-page">"#
    public static let handlerName = "loopflow"
    public static let applyState = "window.__lfDesktopApplyState?.(state);"
    private let comments: ReviewComments
    private let path: String

    // nil until ready, then .null for an empty draft.
    private var documentState: JSONValue?

    public typealias ReadImage = @MainActor (String) async throws -> WorkspaceFileSnapshot
    private let images: [String: ReviewPage.StampedImage]
    private let readImage: ReadImage

    public init(comments: ReviewComments, path: String, html: String, readImage: @escaping ReadImage) {
        self.images = ReviewPage.stampedImages(in: html)
        self.readImage = readImage
        self.comments = comments
        self.path = path
    }

    /// Take the arguments for one external change, skipping edits this document sent itself.
    public func takePendingState() -> [String: Any]? {
        guard let documentState else { return nil }
        let saved = comments.savedPageState(path: path) ?? .null
        guard saved != documentState else { return nil }
        self.documentState = saved
        return ["state": Self.foundationState(saved)]
    }

    public func reply(to payload: [String: Any]) async -> Any {
        if payload["type"] as? String == "image" {
            guard let src = payload["src"] as? String, let image = images[src],
                  image.path.hasPrefix(".lf/scratch/"),
                  !image.path.split(separator: "/").contains("..") else {
                return ["error": "Unknown page image"]
            }
            guard let file = try? await readImage(image.path),
                  let encoded = await Self.verifiedImage(image, file: file) else {
                return ["error": "Image unavailable or changed since build. Rebuild with lf page build."]
            }
            return ["content_base64": encoded]
        }
        guard let buildID = payload["build_id"] as? String else { return NSNull() }
        switch payload["type"] as? String {
        case "ready":
            let restored = comments.pageReady(path: path, buildID: buildID) ?? .null
            documentState = restored
            return Self.foundationState(restored)
        case "sync":
            if let raw = payload["state"], JSONSerialization.isValidJSONObject(raw),
               let data = try? JSONSerialization.data(withJSONObject: raw),
               let state = try? JSONDecoder().decode(JSONValue.self, from: data) {
                let references = (payload["items"] as? [String] ?? []).filter { !$0.isEmpty }
                var composites: [PageComposite]?
                if let raw = payload["composites"] {
                    guard let entries = raw as? [[String: String]],
                          let decoded = decodeComposites(entries) else {
                        return ["error": "Cannot attach marked images. Edit the marks and try again."]
                    }
                    composites = decoded
                }
                comments.syncPage(path: path, buildID: buildID, state: state, items: references, composites: composites)
                documentState = state
            }
            return NSNull()
        default:
            return NSNull()
        }
    }

    // Reject the whole edit if a picture is invalid. Never pair new numbers with old pixels.
    private func decodeComposites(_ entries: [[String: String]]) -> [PageComposite]? {
        var seen = Set<String>()
        var result = [PageComposite]()
        for entry in entries {
            guard let src = entry["src"], images[src] != nil, seen.insert(src).inserted,
                  let name = entry["name"], let encoded = entry["content_base64"],
                  encoded.utf8.count <= (ChatImagePayload.remoteByteLimit + 2) / 3 * 4,
                  let data = Data(base64Encoded: encoded), data.count <= ChatImagePayload.remoteByteLimit,
                  data.starts(with: [137, 80, 78, 71, 13, 10, 26, 10]) else { return nil }
            result.append(PageComposite(name: name + ".png", data: data))
        }
        return result
    }

    @concurrent
    private static func verifiedImage(_ image: ReviewPage.StampedImage, file: WorkspaceFileSnapshot) async -> String? {
        guard file.path == image.path, file.state == .binary, file.readOnlyReason == nil,
              let data = file.data else { return nil }
        switch image.mime {
        case "image/png" where data.starts(with: [137, 80, 78, 71, 13, 10, 26, 10]),
             "image/jpeg" where data.starts(with: [255, 216, 255]):
            break
        default: return nil
        }
        let digest = SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
        return digest == image.sha256 ? data.base64EncodedString() : nil
    }

    private static func foundationState(_ state: JSONValue) -> Any {
        guard state != .null, let data = try? JSONEncoder().encode(state) else { return NSNull() }
        return (try? JSONSerialization.jsonObject(with: data, options: .fragmentsAllowed)) ?? NSNull()
    }
}
