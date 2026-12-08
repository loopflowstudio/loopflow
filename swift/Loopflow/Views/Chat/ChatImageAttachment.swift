import Foundation
import ImageIO
import UniformTypeIdentifiers

public enum ChatImagePayload: Sendable {
    case file(URL)
    case data(Data, name: String)

    fileprivate func read() throws -> (Data, String) {
        switch self {
        case let .data(data, name):
            return (data, name)
        case .file(let url):
            let access = url.startAccessingSecurityScopedResource()
            defer { if access { url.stopAccessingSecurityScopedResource() } }
            guard try url.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile == true else {
                throw ChatImageAttachment.Failure.invalidImage
            }
            let file = try FileHandle(forReadingFrom: url)
            defer { try? file.close() }
            let data = try file.read(upToCount: ChatImageAttachment.byteLimit + 1) ?? Data()
            return (data, url.deletingPathExtension().lastPathComponent)
        }
    }
}

public enum ChatImageAttachment {
    static let byteLimit = 25 * 1024 * 1024
    private static let pixelLimit = 64_000_000

    enum Failure: LocalizedError {
        case invalidImage, tooLarge, tooManyPixels, storage

        var errorDescription: String? {
            switch self {
            case .invalidImage: "Could not read this image."
            case .tooLarge: "Images can be up to 25 MiB."
            case .tooManyPixels: "Images can be up to 64 megapixels."
            case .storage: "Could not save the image in the checkout’s attachments folder."
            }
        }
    }

    public static func save(_ payload: ChatImagePayload, in checkout: String) async throws -> ChatAttachment {
        try await Task.detached(priority: .userInitiated) { try write(payload, in: checkout) }.value
    }

    private static func write(_ payload: ChatImagePayload, in checkout: String) throws -> ChatAttachment {
        let (data, name) = try payload.read()
        guard data.count <= byteLimit else { throw Failure.tooLarge }
        guard !data.isEmpty, let source = CGImageSourceCreateWithData(data as CFData, nil),
              let identifier = CGImageSourceGetType(source) as String?,
              let type = UTType(identifier), type.conforms(to: .image),
              let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
              let width = properties[kCGImagePropertyPixelWidth] as? Int, width > 0,
              let height = properties[kCGImagePropertyPixelHeight] as? Int, height > 0 else {
            throw Failure.invalidImage
        }
        guard width <= pixelLimit / height else { throw Failure.tooManyPixels }
        // Use ImageIO's orientation transform when encoding a new format so
        // pixels from a phone photo keep their upright orientation.
        let format: UTType = type == .png || type == .tiff ? .png : .jpeg
        let contents: Data
        if type == format {
            guard CGImageSourceCreateImageAtIndex(source, 0, [kCGImageSourceShouldCacheImmediately: true] as CFDictionary) != nil,
                  CGImageSourceGetStatusAtIndex(source, 0) == .statusComplete else { throw Failure.invalidImage }
            contents = data
        } else {
            guard let image = CGImageSourceCreateThumbnailAtIndex(source, 0, [
                kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceCreateThumbnailWithTransform: true,
                kCGImageSourceThumbnailMaxPixelSize: max(width, height)
            ] as CFDictionary), CGImageSourceGetStatusAtIndex(source, 0) == .statusComplete else {
                throw Failure.invalidImage
            }
            let encoded = NSMutableData()
            guard let destination = CGImageDestinationCreateWithData(encoded, format.identifier as CFString, 1, nil) else {
                throw Failure.invalidImage
            }
            CGImageDestinationAddImage(destination, image, [kCGImageDestinationLossyCompressionQuality: 0.88] as CFDictionary)
            guard CGImageDestinationFinalize(destination) else { throw Failure.invalidImage }
            contents = encoded as Data
        }
        let fileExtension = format == .png ? "png" : "jpg"
        let suffix = UUID().uuidString.prefix(8).lowercased()
        let filename = "\(safeStem(name))-\(suffix).\(fileExtension)"
        let folders = [".lf", "scratch", "attachments"]
        var directory = URL(fileURLWithPath: checkout, isDirectory: true)
        do {
            for folder in folders {
                directory.appendPathComponent(folder, isDirectory: true)
                // Check each component before descending, including a dangling
                // symlink at the final component.
                if !FileManager.default.fileExists(atPath: directory.path) {
                    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
                }
                let attributes = try FileManager.default.attributesOfItem(atPath: directory.path)
                guard attributes[.type] as? FileAttributeType == .typeDirectory else { throw Failure.storage }
            }
            let temporary = directory.appendingPathComponent(".\(UUID().uuidString).tmp")
            defer { try? FileManager.default.removeItem(at: temporary) }
            try contents.write(to: temporary, options: .withoutOverwriting)
            try FileManager.default.linkItem(at: temporary, to: directory.appendingPathComponent(filename))
        } catch {
            throw Failure.storage
        }
        return .image(name: filename, path: (folders + [filename]).joined(separator: "/"), byteCount: contents.count)
    }

    private static func safeStem(_ name: String) -> String {
        let safe = name.utf8.prefix(64).map { byte -> UInt8 in
            switch byte {
            case 48...57, 65...90, 97...122, 45, 95: byte
            default: 45
            }
        }
        let stem = String(decoding: safe, as: UTF8.self).trimmingCharacters(in: CharacterSet(charactersIn: "-_"))
        return stem.isEmpty ? "image" : stem
    }
}
