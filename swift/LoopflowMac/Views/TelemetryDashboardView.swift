import Loopflow
import SwiftUI

/// Session usage, provider retention, and local ledger health.
struct TelemetryDashboardView: View {
    @Environment(\.palette) private var palette

    @State private var usage: [SessionHistory] = []
    @State private var doctor: DoctorReport?
    @State private var retention: RetentionSummary?
    @State private var retentionError: String?
    @State private var selectedRepo: String?
    @State private var errorMessage: String?
    @State private var isLoading = true

    var body: some View {
        let history = usage.shown(in: selectedRepo)
        VStack(spacing: 0) {
            header(history: history)
            Divider()
            ScrollView {
                LazyVStack(alignment: .leading, spacing: Spacing.xl) {
                    ledgerHealth

                    card(
                        "Session usage · 30 days",
                        subtitle: "Provider-authored cumulative counters. Dashes are unknown; final receipts and evidence gaps remain explicit."
                    ) {
                        DirectSessionUsageList(history: history)
                    }

                    card(
                        "Retention",
                        subtitle: "Conversations providers still keep, and what they remove next. Loopflow keeps the facts."
                    ) {
                        RetentionCard(summary: retention, failure: retentionError)
                    }
                }
                .padding(Spacing.xxl)
            }
        }
        .background(palette.background)
        .task { await refresh() }
    }

    private func header(history: [SessionHistory]) -> some View {
        let repos = usage.localRepositories.sorted()
        let gaps = history.reduce(0) { $0 + $1.evidenceGaps }
        return HStack(spacing: Spacing.lg) {
            VStack(alignment: .leading, spacing: Spacing.xxs) {
                Text("Telemetry")
                    .serif(.title)
                    .foregroundStyle(palette.text)
                Text("Where the tokens went, and whether the ledger heard it.")
                    .font(Typography.meta)
                    .foregroundStyle(palette.textSecondary)
            }
            Spacer()
            if !repos.isEmpty {
                Picker("Repo", selection: $selectedRepo) {
                    Text("All repositories").tag(String?.none)
                    ForEach(repos, id: \.self) { repo in
                        Text(shortRepoName(repo)).tag(Optional(repo))
                    }
                }
                .labelsHidden()
                .frame(maxWidth: 220)
            }
            Text("\(history.count) Sessions · \(gaps) evidence gaps")
                .font(Typography.mono)
                .foregroundStyle(palette.textSecondary)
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

    private func shortRepoName(_ repo: String) -> String {
        repo.split(separator: "/").last.map(String.init) ?? repo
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
                    .background(palette.surfaceMuted, in: Capsule())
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
            let latestUsage = try await RegistryQueryLocal.shared.usage()
            if let selectedRepo, !latestUsage.localRepositories.contains(selectedRepo) {
                self.selectedRepo = nil
            }
            usage = latestUsage
            errorMessage = nil
            do {
                doctor = try await RegistryQueryLocal.shared.doctor()
            } catch {
                doctor = nil
                errorMessage = error.localizedDescription
            }
        } catch {
            errorMessage = error.localizedDescription
        }
        do {
            retention = try await RegistryQueryLocal.shared.retention()
            retentionError = nil
        } catch {
            retention = nil
            retentionError = error.localizedDescription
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

extension [SessionHistory] {
    /// The picker lists repositories with runs from this Machine.
    var localRepositories: Set<String> {
        Set(filter { $0.origin == nil }.compactMap(\.repo))
    }

    /// Keep runs in the selected repository and collected runs without a
    /// matching local repository.
    func shown(in repo: String?) -> [SessionHistory] {
        guard let repo else { return self }
        let repositories = localRepositories
        return filter { run in
            run.repo == repo || (run.origin != nil && run.repo.map(repositories.contains) != true)
        }
    }
}

private struct DirectSessionUsageList: View {
    @Environment(\.palette) private var palette
    let history: [SessionHistory]

    private var visible: [SessionHistory] {
        Array(history.prefix(30))
    }

    var body: some View {
        if visible.isEmpty {
            EmptyCardHint(message: "No provider usage in this window")
        } else {
            VStack(spacing: 0) {
                row("WORK", "RUN", "INPUT", "OUTPUT", "FINAL", "GAPS", heading: true)
                ForEach(visible) { run in
                    Divider()
                    row(
                        work(run),
                        run.skill ?? run.harness,
                        tokens(run.usage.inputTokens),
                        tokens(run.usage.outputTokens),
                        "\(run.usage.finalStreams)/\(run.usage.streams)",
                        run.evidenceGaps.formatted(),
                        heading: false
                    )
                    .help(run.id)
                }
            }
        }
    }

    private func tokens(_ value: Int?) -> String {
        value?.formatted() ?? "—"
    }

    private func work(_ run: SessionHistory) -> String {
        [run.workLabel, run.origin.map { "from \($0.name)" }].compactMap { $0 }.joined(separator: " · ")
    }

    private func row(
        _ work: String,
        _ run: String,
        _ input: String,
        _ output: String,
        _ finality: String,
        _ gaps: String,
        heading: Bool
    ) -> some View {
        HStack(spacing: Spacing.md) {
            Text(work).frame(maxWidth: .infinity, alignment: .leading)
            Text(run).frame(maxWidth: .infinity, alignment: .leading)
            Text(input).frame(width: 100, alignment: .trailing)
            Text(output).frame(width: 100, alignment: .trailing)
            Text(finality).frame(width: 70, alignment: .trailing)
            Text(gaps).frame(width: 60, alignment: .trailing)
        }
        .font(heading ? Typography.meta : Typography.mono)
        .foregroundStyle(heading ? palette.textSecondary : palette.text)
        .padding(.vertical, Spacing.sm)
    }
}

/// What each provider still keeps of your Sessions, from `lf history retention --json`.
struct RetentionCard: View {
    @Environment(\.palette) private var palette
    let summary: RetentionSummary?
    let failure: String?

    private static let shownExpiries = 5

    var body: some View {
        if let failure {
            EmptyCardHint(message: "Retention unavailable", hint: failure)
        } else if let summary, summary.sessions > 0 {
            VStack(alignment: .leading, spacing: Spacing.sm) {
                ForEach(summary.harnesses) { harness in
                    Text(Self.line(harness))
                        .font(Typography.mono)
                        .foregroundStyle(palette.text)
                }
                Text("Expiring in the next 7 days: \(summary.expiringWithinWeek)")
                    .font(Typography.meta)
                    .foregroundStyle(palette.textSecondary)
                ForEach(summary.nextExpiries.prefix(Self.shownExpiries)) { expiring in
                    Text("after \(Self.date(expiring.after))  \(expiring.harness)  \(expiring.title)")
                        .font(Typography.mono)
                        .foregroundStyle(palette.textSecondary)
                        .lineLimit(1)
                        .help(expiring.sessionID)
                }
                if let hint = Self.keepMoreHint(summary) {
                    Text(hint)
                        .font(Typography.meta)
                        .foregroundStyle(palette.textSecondary)
                }
            }
        } else {
            EmptyCardHint(message: "No Sessions recorded", hint: "Retention appears once a Session runs")
        }
    }

    static func line(_ harness: HarnessRetention) -> String {
        var line = "\(harness.harness)  \(harness.provider.formatted()) readable · \(harness.facts.formatted()) facts only"
        if harness.unknown > 0 {
            line += " · \(harness.unknown.formatted()) not checked"
        }
        if let next = harness.nextExpiry {
            line += " · next removal after \(date(next))"
        } else if harness.harness != "claude" {
            line += " · no provider expiry"
        }
        return line
    }

    /// Claude is the only provider that removes history; name its setting.
    static func keepMoreHint(_ summary: RetentionSummary) -> String? {
        for home in summary.homes {
            if case let .claudeCleanup(days, settings) = home.policy {
                let file = settings ?? "\(home.home)/settings.json"
                return "Claude removes conversations idle \(days) days. Raise cleanupPeriodDays in \(file) to keep more."
            }
        }
        return nil
    }

    static func date(_ unix: Int64) -> String {
        let formatter = DateFormatter()
        formatter.dateFormat = "yyyy-MM-dd"
        formatter.timeZone = TimeZone(identifier: "UTC")
        return formatter.string(from: Date(timeIntervalSince1970: TimeInterval(unix)))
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
