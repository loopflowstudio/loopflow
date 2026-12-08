import Foundation
import ImageIO
import Testing
import UniformTypeIdentifiers
@testable import Loopflow

@MainActor
struct ChatCraftTests {
    @Test(arguments: [
        ("- 🐢", "- 🐢\n- "),
        ("  * item", "  * item\n  * "),
        ("+ item", "+ item\n+ "),
        ("- [ ] open", "- [ ] open\n- [ ] "),
        ("- [x] done", "- [x] done\n- [ ] "),
        ("9. item", "9. item\n10. "),
        ("> reply", "> reply\n> "),
        ("> > reply", "> > reply\n> > "),
        ("  - ", ""),
        ("1. ", ""),
        ("> > ", ""),
        ("```swift\n- code", "```swift\n- code\n"),
        ("~~~\r\n> code", "~~~\r\n> code\n"),
        ("```\n```\n- item", "```\n```\n- item\n- ")
    ])
    func newlineContinuesOrExitsMarkdown(input: String, expected: String) {
        let edit = ChatComposerMarkdown.continueNewline(in: input,
            selection: NSRange(location: input.utf16.count, length: 0))
        #expect((input as NSString).replacingCharacters(in: edit.range, with: edit.replacement) == expected)
        #expect(edit.caret == expected.utf16.count)
    }

    @Test(arguments: ["```swift", "  ~~~~"])
    func newFenceClosesAndLeavesTheCaretInside(source: String) {
        let edit = ChatComposerMarkdown.continueNewline(in: source,
            selection: NSRange(location: source.utf16.count, length: 0))
        let indent = source.hasPrefix(" ") ? "  " : ""
        let marker = source.hasPrefix(" ") ? "~~~~" : "```"
        #expect(edit.replacement == "\n\(indent)\n\(indent)\(marker)")
        #expect(edit.caret == source.utf16.count + 1 + indent.count)
        let closed = source + "\n\(indent)\(marker)"
        let inside = ChatComposerMarkdown.continueNewline(in: closed, selection: edit.range)
        #expect(inside.replacement == "\n" + indent)
    }

    @Test func liveStylesUseNativeRangesAndRevealSyntaxAtTheCaret() {
        let text = "🐢 **strong** *italic* `*code*`\n# Heading\n> Quote\n```\n**raw**\n```"
        func matches(_ style: ChatComposerMarkdown.Style, caret: Int? = nil) -> [String] {
            ChatComposerMarkdown.styleSpans(in: text, selection: caret.map { NSRange(location: $0, length: 0) })
                .filter { $0.style == style }.map { (text as NSString).substring(with: $0.range) }
        }
        #expect(matches(.strong) == ["strong", "# Heading"])
        #expect(matches(.emphasis) == ["italic"])
        #expect(matches(.code) == ["*code*", "```", "**raw**", "```"])
        #expect(matches(.quote) == ["Quote"])
        #expect(matches(.marker).filter { $0 == "**" }.count == 2)
        let caret = (text as NSString).range(of: "strong").location
        #expect(!matches(.marker, caret: caret).contains("**"))
        #expect(matches(.marker, caret: caret).contains("*"))
        #expect(ChatComposerMarkdown.styleSpans(in: String(repeating: "*italic* ", count: 2_000), selection: nil).isEmpty)
    }

    @Test(arguments: [UTType.png, .tiff, .jpeg, .heic])
    func imageBecomesAnAttachmentThatTheCheckoutCanRead(type: UTType) async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let data = try Self.imageData(type)
        let source = root.appendingPathComponent("Camera Roll.\(try #require(type.preferredFilenameExtension))")
        try data.write(to: source)
        let attachment = try await ChatImagePayload.file(source).save(in: root.path)
        guard case let .image(path, byteCount) = attachment else {
            Issue.record("Expected an image attachment")
            return
        }
        let png = type == .png || type == .tiff
        let name = URL(filePath: path).lastPathComponent
        #expect(name.hasPrefix("Camera-Roll-"))
        #expect(name.hasSuffix(png ? ".png" : ".jpg"))
        #expect(path == ".lf/scratch/attachments/" + name)
        let written = try Data(contentsOf: root.appendingPathComponent(path))
        #expect(written.count == byteCount)
        let image = try #require(CGImageSourceCreateWithData(written as CFData, nil))
        #expect(CGImageSourceGetType(image) as String? == (png ? UTType.png.identifier : UTType.jpeg.identifier))
        #expect(CGImageSourceGetStatusAtIndex(image, 0) == .statusComplete)
        #expect(ChatDraft(text: "Compare this", attachments: [attachment]).wire == path + "\n\nCompare this")
    }

    @Test func imageStorageRejectsInvalidDataOversizeAndAnEscapingDirectory() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let external = root.appendingPathComponent("outside")
        let scratch = root.appendingPathComponent(".lf/scratch")
        try FileManager.default.createDirectory(at: external, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: scratch, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let path = scratch.appendingPathComponent("attachments")
        try FileManager.default.createSymbolicLink(at: path, withDestinationURL: external)
        await #expect(throws: ChatImagePayload.Failure.invalidImage) {
            try await ChatImagePayload.data(Data("not an image".utf8)).save(in: root.path)
        }
        let localLimit = ChatImagePayload.localByteLimit
        await #expect(throws: ChatImagePayload.Failure.tooLarge(maxBytes: localLimit)) {
            try await ChatImagePayload.data(Data(count: localLimit + 1)).save(in: root.path)
        }
        let data = try Self.imageData(.png)
        await #expect(throws: ChatImagePayload.Failure.storage) {
            try await ChatImagePayload.data(data).save(in: root.path)
        }
        #expect(try FileManager.default.contentsOfDirectory(atPath: external.path).isEmpty)
    }

    @Test func imagePreparationRotatesJPEGAndKeepsTheSuggestedName() async throws {
        let data = try Self.imageData(.jpeg, height: 16, orientation: 6)
        let prepared = try await ChatImagePayload.data(data, suggestedName: "Camera Roll/IMG_1234.jpeg")
            .prepare(maxEncodedBytes: ChatImagePayload.remoteByteLimit)
        #expect(prepared.name == "Camera Roll/IMG_1234")
        #expect(prepared.format == .jpeg)
        let source = try #require(CGImageSourceCreateWithData(prepared.data as CFData, nil))
        let image = try #require(CGImageSourceCreateImageAtIndex(source, 0, nil))
        #expect(image.width == 16)
        #expect(image.height == 32)
    }

    @Test func imageUploadChecksTheEncodedLimitBeforeSending() async throws {
        var png = try Self.imageData(.png)
        let limit = ChatImagePayload.remoteByteLimit
        // ImageIO reads the PNG dimensions before the padding at the end.
        png.count = limit + 1
        let query = RegistryQuery(operate: { _ in
            Issue.record("An oversized image reached the Machine")
            throw CancellationError()
        }) { _, _ in throw CancellationError() }
        await #expect(throws: ChatImagePayload.Failure.tooLarge(maxBytes: limit)) {
            try await ChatImagePayload.data(png).upload(session: "chat", task: nil, machine: "mini", using: query)
        }

        let tiff = ChatImagePayload.data(try Self.imageData(.tiff))
        let prepared = try await tiff.prepare(maxEncodedBytes: limit)
        let tooSmall = prepared.data.count - 1
        await #expect(throws: ChatImagePayload.Failure.tooLarge(maxBytes: tooSmall)) {
            try await tiff.prepare(maxEncodedBytes: tooSmall)
        }
    }

    static func imageData(_ type: UTType, height: Int = 32, orientation: Int = 1) throws -> Data {
        let context = try #require(CGContext(data: nil, width: 32, height: height, bitsPerComponent: 8, bytesPerRow: 0,
                                            space: CGColorSpaceCreateDeviceRGB(),
                                            bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue))
        context.setFillColor(red: 1, green: 0, blue: 0, alpha: 1)
        context.fill(CGRect(x: 0, y: 0, width: 32, height: height))
        let data = NSMutableData()
        let destination = try #require(CGImageDestinationCreateWithData(data, type.identifier as CFString, 1, nil))
        CGImageDestinationAddImage(destination, try #require(context.makeImage()),
                                   [kCGImagePropertyOrientation: orientation] as CFDictionary)
        try #require(CGImageDestinationFinalize(destination))
        return data as Data
    }
}
