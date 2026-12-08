import Foundation
import ImageIO
import UniformTypeIdentifiers

public enum ChatImagePayload: Sendable {
    case file(URL)
    case data(Data, suggestedName: String? = nil)

    typealias Load = @MainActor () async throws -> Self

    private func read() throws -> (Data, String) {
        switch self {
        case .data(let data, let suggestedName):
            let name = suggestedName ?? "image"
            let pathExtension = (name as NSString).pathExtension
            let isImageExtension = UTType(filenameExtension: pathExtension)?.conforms(to: .image) == true
            return (data, isImageExtension ? (name as NSString).deletingPathExtension : name)
        case .file(let url):
            let access = url.startAccessingSecurityScopedResource()
            defer { if access { url.stopAccessingSecurityScopedResource() } }
            guard try url.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile == true else {
                throw Failure.invalidImage
            }
            let file = try FileHandle(forReadingFrom: url)
            defer { try? file.close() }
            let data = try file.read(upToCount: Self.localByteLimit + 1) ?? Data()
            return (data, url.deletingPathExtension().lastPathComponent)
        }
    }

    static let localByteLimit = 25 * 1024 * 1024
    static let remoteByteLimit = 20 * 1024 * 1024
    private static let pixelLimit = 64_000_000

    enum Failure: LocalizedError, Equatable {
        case invalidImage, tooLarge(maxBytes: Int), tooManyPixels, storage

        var errorDescription: String? {
            switch self {
            case .invalidImage: "Could not read this image."
            case .tooLarge(let maxBytes): "Images can be up to \(maxBytes / (1024 * 1024)) MiB."
            case .tooManyPixels: "Images can be up to 64 megapixels."
            case .storage: "Could not save the image in the checkout’s attachments folder."
            }
        }
    }

    struct Prepared: Sendable {
        let name: String
        let format: UTType
        let data: Data
    }

    @concurrent
    func prepare(maxEncodedBytes: Int) async throws -> Prepared {
        let (data, name) = try read()
        guard data.count <= Self.localByteLimit else { throw Failure.tooLarge(maxBytes: Self.localByteLimit) }
        guard !data.isEmpty, let source = CGImageSourceCreateWithData(data as CFData, nil),
              let identifier = CGImageSourceGetType(source) as String?,
              let type = UTType(identifier), type.conforms(to: .image),
              let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
              let width = properties[kCGImagePropertyPixelWidth] as? Int, width > 0,
              let height = properties[kCGImagePropertyPixelHeight] as? Int, height > 0 else {
            throw Failure.invalidImage
        }
        guard width <= Self.pixelLimit / height else { throw Failure.tooManyPixels }
        let orientation = properties[kCGImagePropertyOrientation] as? Int ?? 1
        let format: UTType = type == .png || type == .tiff ? .png : .jpeg
        let contents: Data
        if type == format, orientation == 1 {
            guard data.count <= maxEncodedBytes else { throw Failure.tooLarge(maxBytes: maxEncodedBytes) }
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
        guard contents.count <= maxEncodedBytes else { throw Failure.tooLarge(maxBytes: maxEncodedBytes) }
        return Prepared(name: name, format: format, data: contents)
    }

    @concurrent
    public func upload(session: String, task: String?, machine: String?, using query: RegistryQuery) async throws -> ChatAttachment {
        let prepared = try await prepare(maxEncodedBytes: Self.remoteByteLimit)
        try Task.checkCancellation()
        let saved = try await query.saveSessionImage(id: session, task: task, machine: machine,
                                                     name: prepared.name, contentBase64: prepared.data.base64EncodedString())
        return .image(path: saved.path, byteCount: saved.byteCount)
    }

    @concurrent
    public func save(in checkout: String) async throws -> ChatAttachment {
        let prepared = try await prepare(maxEncodedBytes: Self.localByteLimit)
        let fileExtension = prepared.format == .png ? "png" : "jpg"
        let suffix = UUID().uuidString.prefix(8).lowercased()
        let filename = "\(Self.safeStem(prepared.name))-\(suffix).\(fileExtension)"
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
            try prepared.data.write(to: temporary, options: .withoutOverwriting)
            try FileManager.default.linkItem(at: temporary, to: directory.appendingPathComponent(filename))
        } catch {
            throw Failure.storage
        }
        return .image(path: (folders + [filename]).joined(separator: "/"), byteCount: prepared.data.count)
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
