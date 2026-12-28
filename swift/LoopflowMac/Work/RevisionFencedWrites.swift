import Loopflow

/// Values Desktop wrote that still take precedence over a reading.
struct RevisionFencedWrites<Key: Hashable, Value> {
    enum Phase: Equatable {
        case sending(String)
        case answered(Revisions)
        case unconfirmed
    }

    struct Entry {
        let value: Value
        var phase: Phase
        var isSending: Bool { if case .sending = phase { true } else { false } }
    }

    private(set) var entries: [Key: Entry] = [:]
    subscript(key: Key) -> Entry? { entries[key] }

    mutating func begin(_ key: Key, _ value: Value, requestID: String) -> Entry? {
        entries.updateValue(Entry(value: value, phase: .sending(requestID)), forKey: key)
    }

    mutating func hold(_ key: Key, _ value: Value, at revisions: Revisions?) {
        guard let revisions, !revisions.domains.isEmpty else {
            entries[key] = nil
            return
        }
        entries[key] = Entry(value: value, phase: .answered(revisions))
    }

    mutating func answer(_ key: Key, requestID: String, _ value: Value, at revisions: Revisions?) {
        guard entries[key]?.phase == .sending(requestID) else { return }
        hold(key, value, at: revisions)
    }

    mutating func markUnconfirmed(_ key: Key, requestID: String) {
        guard entries[key]?.phase == .sending(requestID) else { return }
        entries[key]?.phase = .unconfirmed
    }

    mutating func restore(_ previous: Entry?, for key: Key, requestID: String) {
        guard entries[key]?.phase == .sending(requestID) else { return }
        entries[key] = previous
    }

    /// Return nil when nothing changed so WorkStore can skip notifying observers.
    func releasing(where caughtUp: (Entry) -> Bool) -> Self? {
        var remaining = self
        for (key, entry) in entries where caughtUp(entry) {
            remaining.entries[key] = nil
        }
        return remaining.entries.count == entries.count ? nil : remaining
    }
}
