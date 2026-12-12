import Foundation
import Testing

struct DesignRatchetTests {
    private static let swiftRoot = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent()

    // Count these source forms across target trees, scoped outside shared and app Design/ code.
    private static let rules = [
        "plainButtonStyle": #"\.buttonStyle\(\s*\.plain\s*\)"#,
        "literalFrameDimension": #"\.frame\(\s*(?:[^,()\n]+,\s*)*(?:minWidth|idealWidth|maxWidth|minHeight|idealHeight|maxHeight|width|height):\s*[0-9]"#,
        "middleDotJoin": #"\bjoined\(separator:\s*" · "\s*\)"#,
        "progressView": #"\bProgressView\s*\("#,
        "shapeConstructor": #"\b(?:Rectangle|RoundedRectangle|Circle|Capsule)\s*\("#,
        "paletteReference": #"\bpalette\.[A-Za-z_]"#,
    ]
    private static let targets = ["Loopflow", "LoopflowMac", "LoopflowMobile", "LoopflowiOS"]

    @Test func countsMatchReviewedBaselines() throws {
        let fixture = try #require(Bundle.module.url(forResource: "design_ratchet_baseline", withExtension: "json"))
        let baseline = try JSONDecoder().decode([String: [String: Int]].self, from: Data(contentsOf: fixture))
        #expect(Set(baseline.keys) == Set(Self.targets))
        let rules = try Self.rules.mapValues { try NSRegularExpression(pattern: $0) }
        for target in Self.targets {
            let root = Self.swiftRoot.appendingPathComponent(target)
            let files = try #require(FileManager.default.enumerator(at: root, includingPropertiesForKeys: nil))
            let sources = try files.compactMap { entry -> String? in
                guard let file = entry as? URL, file.pathExtension == "swift",
                      !file.pathComponents.dropFirst(root.pathComponents.count).contains("Design") else { return nil }
                return try String(contentsOf: file, encoding: .utf8)
            }
            try #require(!sources.isEmpty, "No Swift sources under \(target)")
            let expected = try #require(baseline[target])
            #expect(Set(expected.keys) == Set(rules.keys))
            for (rule, expression) in rules {
                let actual = sources.reduce(0) { count, source in
                    count + expression.numberOfMatches(in: source, range: NSRange(source.startIndex..., in: source))
                }
                let saved = try #require(expected[rule])
                #expect(actual == saved, "\(target)/\(rule) has \(actual) occurrences, baseline \(saved). Remove the increase or commit the lower count.")
            }
        }
    }
}
