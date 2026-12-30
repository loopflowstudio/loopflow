import LoopflowDesign
import SwiftUI

/// Work-wide verification evidence in the Work Page or Changes scroll stream.
public struct ProofOfWorkStrip<Revision: Equatable>: View {
    private let read: () async throws -> WorkProof
    private let revision: Revision

    @Environment(\.palette) private var palette
    @State private var proof = Reading<WorkProof>.loading
    @State private var expanded = false
    @State private var retry = 0

    public init(revision: Revision, read: @escaping () async throws -> WorkProof) {
        self.revision = revision
        self.read = read
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: Spacing.sm) {
            if let report = proof.value, !report.receipts.isEmpty {
                Button {
                    expanded.toggle()
                    if expanded { retry += 1 }
                } label: {
                    HStack(alignment: .firstTextBaseline, spacing: Spacing.xs) {
                        Image(systemName: expanded ? "chevron.down" : "chevron.right")
                            .accessibilityHidden(true)
                        Text(verbatim: Self.summary(report))
                    }
                    .frame(maxWidth: .infinity, minHeight: HitTarget.control, alignment: .leading)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityValue(expanded ? "Expanded" : "Collapsed")
                if expanded {
                    ForEach(Array(report.receipts.enumerated()), id: \.offset) { _, receipt in
                        Divider()
                        row(receipt)
                    }
                }
            } else if let report = proof.current {
                Text(verbatim: Self.summary(report))
            } else if proof.isLoading {
                HStack(spacing: Spacing.xs) {
                    ProgressView().controlSize(.mini)
                    Text("Checking verification receipts…")
                }
            }
            if let report = proof.value {
                if case .unavailable(let reason) = report.availability {
                    Text("Verification evidence unavailable. \(reason)")
                }
                if report.truncated { Text("Showing a limited set of verification receipts") }
            }
            if let reason = proof.failure {
                Text("Could not refresh verification receipts.")
                if let sentence = reason.sentence { Text(verbatim: sentence).font(Typography.meta) }
                if let machine = reason.machine {
                    Text(verbatim: machine).font(Typography.mono).textSelection(.enabled)
                }
                Button("Retry verification receipts") { retry += 1 }.buttonStyle(LoopflowButtonStyle())
            }
        }
        .font(Typography.meta)
        .foregroundStyle(palette.textSecondary)
        .padding(Spacing.sm)
        .frame(maxWidth: .infinity, alignment: .leading)
        .codeWell()
        .accessibilityIdentifier("proof-of-work")
        .task(id: Refresh(revision: revision, retry: retry)) { await load() }
    }

    private struct Refresh: Equatable {
        let revision: Revision
        let retry: Int
    }

    static func summary(_ report: WorkProof) -> String {
        if report.receipts.isEmpty {
            if report.availability != .available { return "Proof-of-work receipts" }
            if report.truncated { return "No verification commands found in the records read" }
            return "No verification commands recorded"
        }
        let count = report.receipts.count
        return "Proof-of-work receipts · \(count) \(count == 1 ? "command" : "commands")"
    }

    private func row(_ receipt: ProofReceipt) -> some View {
        let (symbol, color): (String, Color) = switch receipt.outcome {
        case .passed: ("checkmark.circle", palette.success)
        case .failed: ("xmark.circle", palette.failure)
        case .running: ("clock", palette.textSecondary)
        case .unknown: ("questionmark.circle", palette.textSecondary)
        }
        return VStack(alignment: .leading, spacing: Spacing.xxs) {
            Text(verbatim: receipt.command)
                .font(Typography.mono)
                .foregroundStyle(palette.text)
                .textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
            Label(Self.detail(receipt), systemImage: symbol)
                .foregroundStyle(color)
            if receipt.staleAfterEdits, receipt.outcome == .passed {
                Text("Stale — edited since").foregroundStyle(palette.warning)
            }
        }
    }

    static func detail(_ receipt: ProofReceipt) -> String {
        var parts = [receipt.outcome.rawValue.capitalized]
        if let duration = receipt.durationMs {
            parts.append((Double(duration) / 1000).formatted(.number.precision(.fractionLength(0...2))) + "s")
        }
        if let at = receipt.at, let date = ChatTimestampFormatter.recordedDate(at.rawValue) {
            parts.append(date.formatted(date: .abbreviated, time: .shortened))
        }
        return parts.joined(separator: " · ")
    }

    private func load() async {
        do {
            let report = try await read()
            try Task.checkCancellation()
            proof = .available(report)
        } catch is CancellationError {
        } catch {
            guard !Task.isCancelled else { return }
            proof = proof.failed(FailureText(error))
        }
    }
}
