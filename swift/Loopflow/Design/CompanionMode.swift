/// Reading modes that can be restored without opening a terminal.
public enum CompanionMode: String, CaseIterable, Sendable {
    case brief = "Brief", changes = "Changes", files = "Files", workflow = "Workflow", review = "Review"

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
