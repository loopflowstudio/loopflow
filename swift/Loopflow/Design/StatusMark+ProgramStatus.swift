import LoopflowDesign

extension StatusMark {
    /// A program's report: its text, literal; the tooltip lists every bounded record.
    public init?(status: ProgramStatusRecords) {
        guard let report = status.summary else { return nil }
        self.init(report.displayText, tone: report.state.workTone, detail: status.records.map { record in
            let source = ProgramStatusReport.displaySafe(record.id ?? "Program")
            let app = status.app(for: record).map { " (\(ProgramStatusReport.displaySafe($0)))" } ?? ""
            let title = record.title.map { " · \(ProgramStatusReport.displaySafe($0))" } ?? ""
            return "\(source)\(app): \(record.displayText)\(title)"
        }.joined(separator: "\n"))
    }
}
