import LoopflowDesign

public extension UsageScaleSeries {
    var bars: [UsageButterfly.Bar] {
        buckets.map { bucket in
            let totals = bucket.totals
            guard let cached = totals.cachedInputTokens, let fresh = totals.newTokens else {
                return .init(above: nil, below: nil)
            }
            return .init(above: Double(cached), below: Double(fresh))
        }
    }
}
