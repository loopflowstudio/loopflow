import Foundation
import Loopflow
import Observation
import OSLog

/// One Mac's view of a Session, independent of its Machine's transcript.
@MainActor
@Observable
final class SessionChatStateStore {
    enum Mode: String, CaseIterable, Codable {
        case chat = "Chat"
        case tui = "TUI"
    }

    private struct Saved: Codable {
        var mode: Mode
        var place: TranscriptItemKey?
        var savedAt: Date = .distantPast
    }

    private static let log = Logger(subsystem: "studio.loopflow", category: "chat-state")
    private let url: URL
    @ObservationIgnored private var scheduled: Task<Void, Never>?
    @ObservationIgnored private var dirty = false
    private(set) var mode: Mode
    @ObservationIgnored private(set) var place: TranscriptItemKey?
    @ObservationIgnored private(set) var savedAt: Date

    init(directory: URL, key: SessionTranscriptKey, headless: Bool) {
        let route = key.task.map { "task-" + Self.component($0) }
            ?? key.machineId.map { "machine-" + Self.component($0) } ?? "local"
        url = directory.appendingPathComponent(route, isDirectory: true)
            .appendingPathComponent(Self.component(key.sessionId) + ".json", isDirectory: false)
        let saved = Self.load(from: url)
        mode = headless ? .chat : saved?.mode ?? .tui
        place = saved?.place
        savedAt = saved?.savedAt ?? .distantPast
    }

    deinit { scheduled?.cancel() }

    func setMode(_ mode: Mode) {
        guard mode != self.mode else { return }
        self.mode = mode
        dirty = true
        flush()
    }

    func setPlace(_ place: TranscriptItemKey?) {
        guard place != self.place else { return }
        self.place = place
        savedAt = .now
        dirty = true
        scheduled?.cancel()
        scheduled = Task { [weak self] in
            do { try await Task.sleep(for: .milliseconds(300)) } catch { return }
            self?.flush()
        }
    }

    func flush() {
        scheduled?.cancel()
        scheduled = nil
        guard dirty else { return }
        do {
            try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            let saved = Saved(mode: mode, place: place, savedAt: savedAt)
            try JSONEncoder().encode(saved).write(to: url, options: .atomic)
            dirty = false
        } catch {
            Self.log.error("Couldn't save the local Session Chat state: \(error.localizedDescription, privacy: .private)")
        }
    }

    private static func load(from url: URL) -> Saved? {
        guard let data = try? Data(contentsOf: url) else { return nil }
        if let saved = try? JSONDecoder().decode(Saved.self, from: data) { return saved }
        try? FileManager.default.removeItem(at: url)
        return nil
    }

    private static func component(_ value: String) -> String {
        let allowed = CharacterSet(charactersIn: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_")
        return value.addingPercentEncoding(withAllowedCharacters: allowed) ?? ""
    }
}
