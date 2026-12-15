import Foundation
let directory = URL.temporaryDirectory.appending(path: UUID().uuidString)
try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
defer { try? FileManager.default.removeItem(at: directory) }
for (name, options) in [("none", Data.WritingOptions.noFileProtection), ("complete", .completeFileProtection), ("atomic-complete", [.atomic, .completeFileProtection])] {
    let url = directory.appending(path: name)
    try Data("fixture".utf8).write(to: url, options: options)
    let attributes = try FileManager.default.attributesOfItem(atPath: url.path)
    print(name, attributes[.protectionKey] as? FileProtectionType as Any)
}
