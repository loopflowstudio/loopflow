import LoopflowDesign
import Loopflow
import SwiftUI

/// Spend by Skill and Work, and local ledger health.
struct TelemetryDashboardView: View {
    @Environment(\.palette) private var palette

    @State private var report: UsageReport?
    @State private var titles: [WorkId: String] = [:]
    @State private var usageError: String?
    @State private var doctor: DoctorReport?
    @State private var errorMessage: String?
    @State private var isLoading = true

    var body: some View {
        VStack(spacing: 0) {
            header
            Divider()
            ScrollView {
                LazyVStack(alignment: .leading, spacing: Spacing.xl) {
                    ledgerHealth

                    if let usageError {
                        EmptyCardHint(message: "Usage unavailable", hint: usageError)
                    } else if let report {
                        card("Usage · 30 days", subtitle: "By Skill. A dash is unknown, never zero.") {
                            SkillUsageTable(skills: report.skills)
                        }
                        card("Top Work", subtitle: "\(report.pricedWorkCount) of \(report.workCount) Work priced") {
                            TopWorkTable(works: report.topWorks, titles: titles)
                        }
                    }
                }
                .padding(Spacing.xxl)
            }
        }
        .background(palette.background)
        .task { await refresh() }
    }

    private var header: some View {
        HStack(spacing: Spacing.lg) {
            VStack(alignment: .leading, spacing: Spacing.xxs) {
                Text("Telemetry")
                    .font(Typography.lede)
                    .foregroundStyle(palette.text)
                Text("Where the tokens went, and whether the ledger heard it.")
                    .font(Typography.meta)
                    .foregroundStyle(palette.textSecondary)
            }
            Spacer()
            if let report {
                Text("\(workCost(report.totalCostUsd)) total · \(workCost(report.averageWorkCostUsd)) per Work")
                    .font(Typography.mono)
                    .foregroundStyle(palette.textSecondary)
            }
            Button {
                Task { await refresh() }
            } label: {
                Image(systemName: "arrow.clockwise")
            }
            .buttonStyle(.plain)
            .disabled(isLoading)
            .help("Refresh telemetry")
        }
        .padding(.horizontal, Spacing.xxl)
        .padding(.vertical, Spacing.lg)
    }

    @ViewBuilder
    private var ledgerHealth: some View {
        if let errorMessage {
            Text(errorMessage)
                .font(Typography.meta)
                .foregroundStyle(palette.failure)
        } else if let doctor {
            HStack(spacing: Spacing.sm) {
                ForEach(doctor.checks) { check in
                    HStack(spacing: Spacing.xs) {
                        Circle()
                            .fill(healthColor(check.status))
                            .frame(width: 7, height: 7)
                        Text(check.name)
                            .font(Typography.meta)
                            .foregroundStyle(palette.text)
                    }
                    .padding(.horizontal, Spacing.sm)
                    .padding(.vertical, Spacing.xs)
                    .background(palette.surfaceMuted, in: RoundedRectangle(cornerRadius: CornerRadius.control))
                    .help(check.detail)
                }
                Spacer()
            }
        }
    }

    private func card<Content: View>(
        _ title: String,
        subtitle: String,
        @ViewBuilder content: () -> Content
    ) -> some View {
        VStack(alignment: .leading, spacing: Spacing.md) {
            VStack(alignment: .leading, spacing: Spacing.xxs) {
                Text(title)
                    .font(Typography.lede)
                    .foregroundStyle(palette.text)
                Text(subtitle)
                    .font(Typography.meta)
                    .foregroundStyle(palette.textSecondary)
            }
            content()
        }
        .padding(Spacing.lg)
        .background(palette.surface, in: RoundedRectangle(cornerRadius: CornerRadius.pane))
        .overlay {
            RoundedRectangle(cornerRadius: CornerRadius.pane)
                .stroke(palette.border, lineWidth: 1)
        }
    }

    private func refresh() async {
        isLoading = true
        defer { isLoading = false }
        do {
            let works = try await RegistryQueryLocal.shared.works()
            titles = Dictionary(uniqueKeysWithValues: works.map { ($0.id, $0.title) })
            report = try await RegistryQueryLocal.shared.usageReport()
            usageError = nil
        } catch {
            report = nil
            usageError = error.localizedDescription
        }
        do {
            doctor = try await RegistryQueryLocal.shared.doctor()
            errorMessage = nil
        } catch {
            doctor = nil
            errorMessage = error.localizedDescription
        }
    }

    private func healthColor(_ status: String) -> Color {
        switch status {
        case "ok": palette.success
        case "warn": palette.warning
        default: palette.failure
        }
    }
}

private struct SkillUsageTable: View {
    let skills: [SkillUsage]

    var body: some View {
        if skills.isEmpty {
            EmptyCardHint(message: "No provider usage in this window")
        } else {
            VStack(spacing: 0) {
                UsageRow(name: "SKILL", cells: ["TURNS", "INPUT", "OUTPUT", "SHARE", "COST"], heading: true)
                ForEach(skills, id: \.skill) { skill in
                    Divider()
                    UsageRow(name: skill.skill.isEmpty ? "No Skill" : skill.skill, cells: [
                        skill.turns.formatted(),
                        tokens(skill.usage.inputTokens),
                        tokens(skill.usage.outputTokens),
                        skill.costShare.map { $0.formatted(.percent.precision(.fractionLength(0...1))) } ?? "—",
                        workCost(skill.usage.costUsd),
                    ])
                }
            }
        }
    }
}

private struct TopWorkTable: View {
    let works: [WorkUsage]
    let titles: [WorkId: String]

    var body: some View {
        if works.isEmpty {
            EmptyCardHint(message: "No Work usage in this window")
        } else {
            VStack(spacing: 0) {
                UsageRow(name: "WORK", cells: ["INPUT", "OUTPUT", "COST"], heading: true)
                ForEach(works, id: \.workId) { work in
                    Divider()
                    let name = titles[work.workId] ?? work.workId.rawValue
                    UsageRow(name: name, cells: [
                        tokens(work.usage.inputTokens),
                        tokens(work.usage.outputTokens),
                        workCost(work.usage.costUsd),
                    ])
                    .help(name)
                }
            }
        }
    }
}

private func tokens(_ value: UInt64?) -> String {
    value?.formatted() ?? "—"
}

private struct UsageRow: View {
    @Environment(\.palette) private var palette
    let name: String
    let cells: [String]
    var heading = false

    var body: some View {
        HStack(spacing: Spacing.md) {
            Text(name).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
            ForEach(Array(cells.enumerated()), id: \.offset) { _, cell in
                Text(cell).lineLimit(1).frame(width: 120, alignment: .trailing)
            }
        }
        .font(heading ? Typography.meta : Typography.mono)
        .foregroundStyle(heading ? palette.textSecondary : palette.text)
        .padding(.vertical, Spacing.sm)
    }
}

private struct EmptyCardHint: View {
    @Environment(\.palette) private var palette

    let message: String
    var hint: String = "Run `lf doctor` to check the ledger is being written"

    var body: some View {
        VStack(spacing: Spacing.xs) {
            Text(message)
                .font(Typography.meta)
                .foregroundStyle(palette.textSecondary)
            Text(hint)
                .font(Typography.mono)
                .foregroundStyle(palette.textSecondary)
        }
        .frame(maxWidth: .infinity, minHeight: 120)
    }
}
