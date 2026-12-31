import AppKit
import Loopflow
import UniformTypeIdentifiers

enum WorkDrop: Sendable {
    case url(URL)
    case text(String)
    case image(Data)

    static let types: [UTType] = [.fileURL, .image, .url, .utf8PlainText]
    static let textLimit = 32_768

    enum Failure: StructuredError {
        case unreadable, unsupportedURL, tooLarge

        var failure: FailureText {
            switch self {
            case .unreadable: .sentence("Could not read the drop.")
            case .unsupportedURL: .sentence("Drop a file, HTTP, or HTTPS link.")
            case .tooLarge: .sentence("A staged draft can contain up to 32 KiB of text.")
            }
        }
    }

    @MainActor static func load(_ provider: NSItemProvider) -> Task<Self, any Error>? {
        let types = provider.registeredContentTypes
        guard let type = Self.types.lazy.compactMap({ kind in types.first { $0.conforms(to: kind) } }).first else { return nil }
        // AppKit requires the data request to start before onDrop returns.
        return Task.immediate {
            let data: Data = try await withCheckedThrowingContinuation { result in
                _ = provider.loadDataRepresentation(for: type) { data, error in
                    if let data { result.resume(returning: data) }
                    else { result.resume(throwing: error ?? Failure.unreadable) }
                }
            }
            if type.conforms(to: .image) { return .image(data) }
            guard data.count <= textLimit else { throw Failure.tooLarge }
            if type.conforms(to: .url) {
                guard let url = URL(dataRepresentation: data, relativeTo: nil) else { throw Failure.unreadable }
                return .url(url)
            }
            guard let text = String(data: data, encoding: .utf8) else { throw Failure.unreadable }
            return .text(text)
        }
    }

    func draftText(imageDirectory: URL) async throws -> String {
        switch self {
        case .text(let text):
            guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { throw Failure.unreadable }
            guard text.utf8.count <= Self.textLimit else { throw Failure.tooLarge }
            return text
        case .url(let url):
            switch url.scheme?.lowercased() {
            case "file" where url.host == nil || url.host == "" || url.host == "localhost":
                return url.absoluteString
            case "http", "https":
                guard url.host?.isEmpty == false else { throw Failure.unsupportedURL }
                return url.absoluteString
            default: throw Failure.unsupportedURL
            }
        case .image(let data):
            try FileManager.default.createDirectory(at: imageDirectory, withIntermediateDirectories: true)
            let attachment = try await ChatImagePayload.data(data).save(in: imageDirectory.path)
            guard case .image(let path, _) = attachment else { throw Failure.unreadable }
            return imageDirectory.appending(path: path).absoluteString
        }
    }
}
