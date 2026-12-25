import Foundation
import Loopflow
import LoopflowDesign
import Testing

struct RepositoriesTests {
    @Test func cacheReadsRiseAndNewInputAndOutputShareTheLowerWing() throws {
        let data = Data("""
        {"turns":7106,"metered_turns":7105,"priced_turns":0,"cost_usd":null,
         "cached_input_tokens":15300000000,"uncached_input_tokens":700000000,"output_tokens":500000000}
        """.utf8)
        let fields = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let bucket = fields.merging(["start": 1_796_428_800]) { _, value in value }
        let series = try JSONDecoder().decode(UsageScaleSeries.self, from: JSONSerialization.data(withJSONObject: [
            "bucket_seconds": 3600, "totals": fields, "buckets": [bucket],
        ] as [String: Any]))
        #expect(series.bars == [.init(above: 15_300_000_000, below: 1_200_000_000)])
        let totals = series.totals
        #expect(totals.newTokens == 1_200_000_000)
        #expect(totals.totalTokens == 16_500_000_000)
        #expect(TokenCount.usedSentence(totals) == "16.5B tokens in \(7106.formatted()) turns, 95% from cache, 1 turn unmetered")
        #expect([850, 42_000, 178_000_000].map(TokenCount.compact) == ["850", "42K", "178M"])
    }

    @Test func unmeteredAndEmptyBucketsAreDifferentGaps() throws {
        let usage = try JSONDecoder().decode(RepositoryUsageSeries.self, from: loadFixtureData("contract_repository_usage.json"))
        let hour = try #require(usage.repositories.first?.series.hours24)
        #expect(hour.bars == [.init(above: nil, below: nil)])
        #expect(hour.totals.totalTokens == nil)
        #expect(TokenCount.usedSentence(hour.totals) == "1 turn unmetered")
        #expect(TokenCount.usedSentence(usage.unattributed.days30.totals) == "No tokens used")
    }

    @Test func magnificationFitsTheLargestLowerWingAcrossAllBuckets() {
        for (below, expected) in [(5.0, 10.0), (10, 5), (25, 2), (50, 1), (100, 0.5)] {
            let bars: [UsageButterfly.Bar] = [
                .init(above: 99, below: 1), .init(above: nil, below: nil), .init(above: 0, below: below),
            ]
            #expect(UsageButterfly.magnification(bars: bars) == expected)
        }
        #expect(UsageButterfly.magnification(bars: []) == 1)
    }
}
