import Loopflow

/// Values Desktop wrote that still take precedence over a reading.
struct RevisionFencedWrites<Key: Hashable> {
    enum Phase: Equatable {
        case sending
        case answered(Revisions)
        case unconfirmed
    }

    struct Entry {
        let value: Bool
        let phase: Phase
    }

    var entries: [Key: Entry] = [:]

    mutating func hold(_ key: Key, _ value: Bool, at revisions: Revisions?) {
        guard let revisions, !revisions.domains.isEmpty else {
            entries[key] = nil
            return
        }
        entries[key] = Entry(value: value, phase: .answered(revisions))
    }

    /// Return nil when nothing changed so WorkStore can skip notifying observers.
    func releasing(where caughtUp: (Key, Phase) -> Bool) -> Self? {
        var remaining = self
        for (key, entry) in entries where caughtUp(key, entry.phase) {
            remaining.entries[key] = nil
        }
        return remaining.entries.count == entries.count ? nil : remaining
    }
}
