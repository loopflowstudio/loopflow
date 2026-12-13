import LoopflowDesign

public enum CompanionMode: String, CaseIterable, Sendable {
    case brief = "Brief", changes = "Changes", files = "Files", workflow = "Workflow", pages = "Pages"
    #if os(iOS)
    case shell = "Shell"
    #endif

    private var symbol: String {
        switch self {
        case .brief: "doc.text"
        case .changes: "plus.forwardslash.minus"
        case .files: "folder"
        case .workflow: "list.number"
        case .pages: "book"
        #if os(iOS)
        case .shell: "terminal"
        #endif
        }
    }

    @MainActor public static let items: [ModeStrip<Self>.Item] = allCases.enumerated().map { index, mode in
        #if os(macOS)
        let shortcut: String? = "⌥⌘\(index + 1)"
        #else
        let shortcut: String? = nil
        #endif
        return .init(mode, mode.rawValue, symbol: mode.symbol, shortcut: shortcut)
    }
}
