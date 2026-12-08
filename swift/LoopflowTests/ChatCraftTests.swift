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
        let attachment = try await ChatImageAttachment.save(.file(source), in: root.path)
        guard case let .image(name, path, byteCount) = attachment else {
            Issue.record("Expected an image attachment")
            return
        }
        let png = type == .png || type == .tiff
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
        await #expect(throws: ChatImageAttachment.Failure.invalidImage) {
            try await ChatImageAttachment.save(.data(Data("not an image".utf8), name: "image"), in: root.path)
        }
        await #expect(throws: ChatImageAttachment.Failure.tooLarge) {
            try await ChatImageAttachment.save(
                .data(Data(count: ChatImageAttachment.byteLimit + 1), name: "image"), in: root.path)
        }
        let data = try Self.imageData(.png)
        await #expect(throws: ChatImageAttachment.Failure.storage) {
            try await ChatImageAttachment.save(.data(data, name: "image"), in: root.path)
        }
        #expect(try FileManager.default.contentsOfDirectory(atPath: external.path).isEmpty)
    }

    static func imageData(_ type: UTType) throws -> Data {
        let context = try #require(CGContext(data: nil, width: 32, height: 32, bitsPerComponent: 8, bytesPerRow: 0,
                                            space: CGColorSpaceCreateDeviceRGB(),
                                            bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue))
        context.setFillColor(red: 1, green: 0, blue: 0, alpha: 1)
        context.fill(CGRect(x: 0, y: 0, width: 32, height: 32))
        let data = NSMutableData()
        let destination = try #require(CGImageDestinationCreateWithData(data, type.identifier as CFString, 1, nil))
        CGImageDestinationAddImage(destination, try #require(context.makeImage()), nil)
        try #require(CGImageDestinationFinalize(destination))
        return data as Data
    }
}
