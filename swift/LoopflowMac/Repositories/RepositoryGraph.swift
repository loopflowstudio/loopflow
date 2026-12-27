import Loopflow
import LoopflowDesign
import SwiftUI

enum UsageWindow: String, CaseIterable {
    case hours24 = "Last 24 hours"
    case days7 = "Last week"
    case days30 = "Last month"

    func scale(_ series: UsageMultiScale) -> UsageScaleSeries {
        switch self {
        case .hours24: series.hours24
        case .days7: series.days7
        case .days30: series.days30
        }
    }

    // The current UTC day extends past the last hourly bucket.
    func shade(in series: UsageMultiScale) -> ClosedRange<Double> {
        let month = series.days30
        let visible = scale(series)
        guard let origin = month.buckets.first, let start = visible.buckets.first,
              month.bucketSeconds > 0 else { return 0...0 }
        let duration = Double(month.bucketSeconds) * Double(month.buckets.count)
        let offset = start.start.date.timeIntervalSince(origin.start.date)
        let end = offset + Double(visible.bucketSeconds) * Double(visible.buckets.count)
        return (offset / duration)...(end / duration)
    }

    func ticks(_ buckets: [UsageBucket]) -> [UsageButterfly.Tick] {
        guard !buckets.isEmpty else { return [] }
        let steps = min(4, buckets.count - 1)
        return (0...steps).map { position in
            let index = position * (buckets.count - 1) / max(1, steps)
            let time = buckets[index].start.date
            let label = self == .hours24 ? time.formatted(.dateTime.hour()) : time.formatted(.dateTime.month().day())
            return .init(index, label)
        }
    }
}

extension WorkTreeProjection.Rollup {
    var statusFacts: [MetaLine.Fact] {
        var facts: [MetaLine.Fact] = []
        if waiting > 0 { facts.append(.init("\(waiting) waiting", tone: .warning)) }
        if failed > 0 { facts.append(.init("\(failed) failed", tone: .failure)) }
        if working > 0 { facts.append(.init("\(working) working")) }
        if stopped > failed { facts.append(.init("\(stopped - failed) stopped")) }
        if !staleMachines.isEmpty { facts.append(.init("Last known activity")) }
        return facts
    }

    func repositoryStatus(usage: RepositoryUsage?) -> [MetaLine.Fact] {
        var facts = statusFacts
        if facts.isEmpty, let last = usage?.lastActivityAt {
            // Older daily rollups give a UTC day, not a time of day.
            if let week = usage?.series.days7, week.buckets.contains(where: {
                let elapsed = last.date.timeIntervalSince($0.start.date)
                return $0.totals.turns > 0 && elapsed >= 0 && elapsed < Double(week.bucketSeconds)
            }) {
                facts.append(.init("Last turn " + last.date.formatted(.dateTime.month().day().hour())))
            } else {
                var date = Date.FormatStyle.dateTime.month().day()
                date.timeZone = .gmt
                facts.append(.init("Last turn " + last.date.formatted(date)))
            }
        }
        return facts
    }
}

extension RepositorySeat {
    var status: [MetaLine.Fact] { activity.repositoryStatus(usage: usage) }

    var monthTotal: String {
        guard let totals = usage?.series.days30.totals, totals.turns > 0 else { return "No tokens this month" }
        guard let tokens = totals.totalTokens else { return TokenCount.usedSentence(totals) }
        return "\(TokenCount.compact(tokens)) tokens"
    }
}

struct RepositoryGraph: View {
    let series: UsageMultiScale?
    @Binding var window: UsageWindow
    @State private var hover: Int?

    var body: some View {
        if let series, series.days30.totals.turns > 0 {
            let scale = window.scale(series)
            let summary = TokenCount.usedSentence(scale.totals)
            let graph = UsageButterfly(bars: scale.bars, ticks: window.ticks(scale.buckets),
                                       label: "\(window.rawValue), \(summary)") { hover = $0 }
            VStack(alignment: .leading, spacing: Spacing.md) {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: Spacing.lg) {
                        picker
                        Text(verbatim: summary).fixedSize()
                    }
                    VStack(alignment: .leading, spacing: Spacing.sm) {
                        picker
                        Text(verbatim: summary)
                    }
                }
                graph.id(window)
                if let hover, scale.buckets.indices.contains(hover) {
                    let bucket = scale.buckets[hover]
                    let start = bucket.start.date
                    let end = start.addingTimeInterval(Double(scale.bucketSeconds))
                    MetaText(TokenCount.usedSentence(bucket.totals),
                             (start..<end).formatted(.interval.month().day().hour().minute()))
                } else {
                    MetaText("Above the line, tokens from cache. Below it, new tokens at \(graph.magnification.formatted())× height.")
                }
                UsageBrush(bars: series.days30.bars, shaded: window.shade(in: series),
                           label: "Last month, \(window.rawValue.lowercased()) highlighted")
            }
            .monospacedDigit()
        } else {
            Text("No tokens this month")
        }
    }

    private var picker: some View {
        SegmentedSwitch(items: UsageWindow.allCases.map { .init($0, $0.rawValue) }, selection: window) {
            hover = nil
            window = $0
        }
    }
}
