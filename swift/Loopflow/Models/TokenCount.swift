import Foundation

public extension UsageBucketTotals {
    /// The sum can exceed either individual wire counter.
    var newTokens: UInt128? {
        guard meteredTurns > 0, let uncachedInputTokens, let outputTokens else { return nil }
        return UInt128(uncachedInputTokens) + UInt128(outputTokens)
    }

    var totalTokens: UInt128? {
        guard let cachedInputTokens, let newTokens else { return nil }
        return UInt128(cachedInputTokens) + newTokens
    }

    var cachePercent: Int? {
        guard meteredTurns > 0, let cachedInputTokens, let uncachedInputTokens else { return nil }
        let input = UInt128(cachedInputTokens) + UInt128(uncachedInputTokens)
        guard input > 0 else { return nil }
        return Int(100 * UInt128(cachedInputTokens) / input)
    }
}

public enum TokenCount {
    public static func compact(_ count: some BinaryInteger) -> String {
        Double(count).formatted(.number.locale(Locale(identifier: "en_US"))
            .notation(.compactName).precision(.fractionLength(0...1)))
    }

    public static func usedSentence(_ totals: UsageBucketTotals) -> String {
        guard totals.turns > 0 else { return "No tokens used" }
        func turns(_ count: UInt64) -> String {
            "\(count.formatted()) \(count == 1 ? "turn" : "turns")"
        }
        guard totals.meteredTurns > 0 else { return "\(turns(totals.turns)) unmetered" }
        guard let tokens = totals.totalTokens else { return "Token count unavailable for \(turns(totals.turns))" }
        var summary = "\(compact(tokens)) \(tokens == 1 ? "token" : "tokens") in \(turns(totals.turns))"
        if let percent = totals.cachePercent {
            summary += ", \(percent)% from cache"
        }
        if totals.turns > totals.meteredTurns {
            summary += ", \(turns(totals.turns - totals.meteredTurns)) unmetered"
        }
        return summary
    }
}
