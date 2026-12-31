/// Reading modes that can be restored without opening a terminal.
public enum CompanionMode: String, CaseIterable, Sendable {
    case brief = "Brief", changes = "Changes", files = "Files", workflow = "Workflow", review = "Review"

    public static func modes(for work: WorkId?) -> [Self] {
        guard let work else { return [.brief, .changes, .files] }
        return work.isRepository ? [.brief, .review] : allCases
    }

    public func label(for work: WorkId?) -> String {
        self == .brief && work?.isRepository == true ? "Overview" : rawValue
    }

    public var symbol: String {
        switch self {
        case .brief: "doc.text"
        case .changes: "plus.forwardslash.minus"
        case .files: "folder"
        case .workflow: "list.number"
        case .review: "eyeglasses"
        }
    }
}
