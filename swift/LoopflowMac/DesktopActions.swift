// The one mutation path for Desktop gestures. The shortcut monitor, menus,
// Keyboard Shortcuts window and the Desktop socket's `perform` all
// look actions up here and call `perform`; `lf desktop` verbs name them.

#if os(macOS)
import AppKit
import Loopflow
import SwiftUI
import WebKit

extension NSWindow {
    func acceptsPaneEvent(from eventWindow: NSWindow?) -> Bool {
        isKeyWindow && eventWindow === self && attachedSheet == nil
    }
}

/// A default key and the arguments pressing it supplies (⌘2 is `goto index=2`).
struct DesktopKeyBinding: Codable, Equatable {
    enum Key: RawRepresentable, Codable, Equatable {
        case character(Character), `return`, tab, left, right, up, down

        init?(rawValue: String) {
            switch rawValue {
            case "return": self = .return
            case "tab": self = .tab
            case "left": self = .left
            case "right": self = .right
            case "up": self = .up
            case "down": self = .down
            default:
                guard rawValue.count == 1, let character = rawValue.first else { return nil }
                self = .character(character)
            }
        }

        var rawValue: String {
            switch self {
            case .character(let character): String(character)
            case .return: "return"
            case .tab: "tab"
            case .left: "left"
            case .right: "right"
            case .up: "up"
            case .down: "down"
            }
        }
    }
    let key: Key
    private let modifierBits: UInt
    var modifiers: NSEvent.ModifierFlags { .init(rawValue: modifierBits) }
    static let supportedModifiers: NSEvent.ModifierFlags = [.command, .shift, .option, .control]
    let args: [String: String]
    let alternate: String?

    init(_ key: Key, _ modifiers: NSEvent.ModifierFlags, args: [String: String] = [:], alternate: String? = nil) {
        self.key = key; self.modifierBits = modifiers.rawValue; self.args = args; self.alternate = alternate
    }

    init?(event: NSEvent) {
        let key: Key
        switch event.specialKey {
        case .leftArrow: key = .left
        case .rightArrow: key = .right
        case .upArrow: key = .up
        case .downArrow: key = .down
        default:
            if event.keyCode == 36 || event.keyCode == 76 { key = .return }
            else if event.keyCode == 48 { key = .tab }
            else if let characters = event.charactersIgnoringModifiers?.lowercased(),
                    characters.count == 1, let character = characters.first,
                    characters.unicodeScalars.allSatisfy({ !CharacterSet.controlCharacters.contains($0) }),
                    event.specialKey == nil {
                key = .character(character)
            } else { return nil }
        }
        self.init(key, event.modifierFlags.intersection(Self.supportedModifiers))
    }

    func sharesChord(with other: Self) -> Bool {
        key == other.key && modifiers == other.modifiers
    }

    var display: String {
        let symbols: [(NSEvent.ModifierFlags, String)] = [(.control, "⌃"), (.option, "⌥"), (.shift, "⇧"), (.command, "⌘")]
        let prefix = symbols.filter { modifiers.contains($0.0) }.map(\.1).joined()
        return switch key {
        case .character(" "): prefix + "Space"
        case .character(let character):
            if modifiers.isEmpty { String(character) }
            else if modifiers == .shift { String(character).uppercased() }
            else { prefix + String(character).uppercased() }
        case .return: prefix + "↩"
        case .tab: prefix + "⇥"
        case .left: prefix + "←"
        case .right: prefix + "→"
        case .up: prefix + "↑"
        case .down: prefix + "↓"
        }
    }

    var keyEquivalent: KeyEquivalent {
        switch key {
        case .character(let character): KeyEquivalent(character)
        case .return: .return
        case .tab: .tab
        case .left: .leftArrow
        case .right: .rightArrow
        case .up: .upArrow
        case .down: .downArrow
        }
    }

    var eventModifiers: EventModifiers {
        var result: EventModifiers = []
        if modifiers.contains(.command) { result.insert(.command) }
        if modifiers.contains(.shift) { result.insert(.shift) }
        if modifiers.contains(.option) { result.insert(.option) }
        if modifiers.contains(.control) { result.insert(.control) }
        return result
    }

    func matches(characters: String?, keyCode: UInt16, specialKey: NSEvent.SpecialKey?, modifiers flags: NSEvent.ModifierFlags) -> Bool {
        guard flags.intersection(Self.supportedModifiers) == modifiers else { return false }
        return switch key {
        case .character(let character): characters?.lowercased() == String(character)
        case .return: keyCode == 36 || keyCode == 76
        // ⌃⇧⇥ arrives as backtab.
        case .tab: characters == "\t" || characters == "\u{19}"
        case .left: specialKey == .leftArrow
        case .right: specialKey == .rightArrow
        case .up: specialKey == .upArrow
        case .down: specialKey == .downArrow
        }
    }
}

extension DesktopKeyBinding {
    static let openRepository = Self(.character("o"), [.command, .shift])
    static let settings = Self(.character(","), .command)
    static let repositoryNavigator = Self(.character("k"), .command)
    static let repositorySidebar = Self(.character("\\"), .command)
    static let taskActions = Self(.character("/"), .command)
    static let saveTaskFile = Self(.character("s"), .command)
}

extension View {
    func keyboardShortcut(_ binding: DesktopKeyBinding) -> some View {
        keyboardShortcut(binding.keyEquivalent, modifiers: binding.eventModifiers)
    }
}

/// The window an action runs in and, for pane actions, the addressed pane:
/// the focused one for keys and menus, an exact target for scripts.
@MainActor
struct DesktopActionContext {
    let model: WorkModel
    let workspaces: SessionsWorkspaceRegistry
    let workspace: SessionsWorkspace?
    let pane: PaneState?
    let window: NSWindow?
    /// The addressed shell or browser tab; nil addresses the pane's selected tab.
    let tab: String?
    let args: [String: String]

    init(model: WorkModel, workspaces: SessionsWorkspaceRegistry, workspace: SessionsWorkspace?,
         pane: PaneState?, tab: String? = nil, args: [String: String] = [:], window: NSWindow? = nil) {
        self.model = model; self.workspaces = workspaces; self.workspace = workspace
        self.pane = pane; self.tab = tab; self.args = args
        self.window = window
    }

    func with(args: [String: String]) -> Self {
        Self(model: model, workspaces: workspaces, workspace: workspace, pane: pane, tab: tab, args: args, window: window)
    }

    fileprivate func string(_ name: String) throws -> String {
        guard let value = args[name] else { throw DesktopArgumentError("Missing argument \(name)=…; nothing changed.") }
        return value
    }

    fileprivate func integer(_ name: String) throws -> Int {
        let value = try string(name)
        guard let number = Int(value) else { throw DesktopArgumentError("\(name)=\(value) is not an integer; nothing changed.") }
        return number
    }

    fileprivate func boolean(_ name: String) throws -> Bool? {
        guard let value = args[name] else { return nil }
        switch value.lowercased() {
        case "true", "on", "yes", "1": return true
        case "false", "off", "no", "0": return false
        default: throw DesktopArgumentError("\(name)=\(value) is not true or false; nothing changed.")
        }
    }

    fileprivate var addressed: (SessionsWorkspace, PaneState) {
        get throws {
            guard let workspace, let pane else { throw DesktopTargetError("Address a pane for this action; nothing changed.") }
            return (workspace, pane)
        }
    }

    fileprivate var chatTarget: (PaneState, SessionTranscriptKey, SessionsStore)? {
        guard let workspace, let pane else { return nil }
        let target = pane.sessionId == nil ? workspace.multiplexer.sessionPane : pane
        guard let target, let key = SessionTranscriptKey(pane: target, workspace: workspace),
              let sessions = workspaces.store(for: workspace),
              sessions.interactiveSession(in: target) != nil else { return nil }
        return (target, key, sessions)
    }

    fileprivate var chatModel: SessionChatModel? {
        guard let workspace, let pane, let key = SessionTranscriptKey(pane: pane, workspace: workspace),
              model.headlessSession(key.sessionId, in: workspace) != nil
                || workspaces.store(for: workspace)?.sessionMode(key, in: pane) == .chat else { return nil }
        return SessionTranscriptRegistry.shared.store(for: key)?.model
    }

    fileprivate var selectionForFind: String? {
        guard let pane, let workspace, let window, window.attachedSheet == nil,
              pane.id == workspace.multiplexer.focusedPaneId, workspace.multiplexer.isVisible(pane) else { return nil }
        let responder = window.firstResponder
        #if GHOSTTY_ENABLED
        if let terminal = responder as? GhosttyMetalView {
            return terminal.terminal == (try? self.terminal) ? terminal.selectionForFind : nil
        }
        let searchingTerminal = terminalFindBar?.terminal?.terminal == (try? terminal) && terminalFindBar != nil
        #else
        let searchingTerminal = false
        #endif
        guard searchingTerminal || chatModel != nil || readingFiles != nil else { return nil }
        if let editor = responder as? NSTextView {
            guard !editor.hasMarkedText() else { return nil }
            if let selection = editor.accessibilitySelectedText(), !selection.isEmpty { return selection }
        }
        return chatModel?.selectionForFind
    }

    #if GHOSTTY_ENABLED
    private var terminalFindBar: TerminalSearchBar? {
        let editor = window?.firstResponder as? NSTextView
        var parent = (editor?.delegate as? NSView)?.superview
        while let view = parent {
            if let bar = view as? TerminalSearchBar { return bar }
            parent = view.superview
        }
        return nil
    }
    #endif

    fileprivate func useSelectionForFind() throws {
        guard let selection = selectionForFind else { throw DesktopTargetError("Select text to use for Find.") }
        let pasteboard = SharedFindPasteboard.shared
        pasteboard.publish(selection)
        chatModel?.refreshFind(using: pasteboard)
        readingFiles?.find?.refresh(using: pasteboard)
        #if GHOSTTY_ENABLED
        let terminal = window?.firstResponder as? GhosttyMetalView
        (terminal?.searchBar ?? terminalFindBar)?.refreshFind(using: pasteboard)
        #endif
    }

    fileprivate var task: SessionsWorkspace {
        get throws {
            let (workspace, _) = try addressed
            guard workspace.key.taskId != nil else {
                throw DesktopTargetError("Shell and browser belong to Task workspaces; nothing changed.")
            }
            return workspace
        }
    }

    fileprivate var filesBrowser: TaskFilesStore? {
        guard let pane, let workspace, tab == nil || tab == pane.content.selectedTabID else { return nil }
        switch pane.content.selectedBrowserTab {
        case .files, .changes:
            let task = workspace.key.taskId.flatMap { model.task(id: $0)?.task }
            return try? workspace.files(for: pane.content, task: task, query: RegistryQueryLocal.shared)
        default: return nil
        }
    }

    fileprivate var readingFiles: TaskFilesStore? {
        guard let files = filesBrowser, let workspace,
              files.shownPage(hasTask: workspace.key.taskId.flatMap { model.task(id: $0)?.task } != nil) == .files else { return nil }
        return files
    }

    fileprivate var editableFile: TaskFilesStore? {
        guard let files = readingFiles, files.mode == .edit || files.selectedDocument?.canEdit == true else { return nil }
        return files
    }

    /// The addressed pane's terminal: a shell's addressed or selected tab, or the session.
    fileprivate var terminal: TerminalIdentity {
        get throws {
            let (workspace, pane) = try addressed
            if let tab, let shell = workspace.multiplexer.shell(tab), let terminal = shell.terminal { return terminal }
            guard let terminal = pane.terminal else {
                throw RegistryQueryError("The addressed pane is not a terminal; no input was sent.")
            }
            return terminal
        }
    }

    /// Scripts fence input with the surface they inspected; menus use the current one.
    fileprivate func surface(for terminal: TerminalIdentity) throws -> String {
        if let surface = args["surface"] { return surface }
        guard let surface = workspaces.surfaces.surfaceIncarnation(for: terminal) else {
            throw RegistryQueryError("The retained pane has no native surface; no input was sent.")
        }
        return surface
    }

    /// Another pane of the addressed workspace, by pane ID or designated kind.
    fileprivate func peer(_ name: String) throws -> PaneState {
        let (workspace, pane) = try addressed
        let selector = try string(name)
        let store = workspace.multiplexer
        let other = store.layout.pane(for: selector)
            ?? PaneContent.Kind(rawValue: selector).flatMap { store.layout.pane(of: $0) }
        guard let other, other.id != pane.id else {
            throw DesktopTargetError("Choose another pane of the same workspace for \(name)=\(selector); nothing changed.")
        }
        return other
    }
}

/// The pane and tab an action affected, when it addressed or created one.
struct DesktopActionOutcome: Equatable {
    var pane: String?
    var tab: String?
}

@MainActor
struct DesktopAction {
    let name: String
    let title: String
    let scope: DesktopActionScope
    let arguments: [DesktopActionArgument]
    let defaultKeys: [DesktopKeyBinding]
    var shortcuts: [DesktopShortcut] {
        defaultKeys.map { DesktopShortcut(table: .repository, action: name, title: title, scope: scope, defaultKey: $0) }
    }
    var keys: [DesktopKeyBinding] {
        let store = DesktopShortcutStore.shared
        return store.hasOverrides ? shortcuts.map { store.key(for: $0) } : defaultKeys
    }
    /// Keys and menus offer the action only where it can run.
    let available: (DesktopActionContext) -> Bool
    let run: (DesktopActionContext) throws -> DesktopActionOutcome?

    init(_ name: String, _ title: String, scope: DesktopActionScope = .window, arguments: [DesktopActionArgument] = [],
         keys: [DesktopKeyBinding] = [], available: ((DesktopActionContext) -> Bool)? = nil,
         run: @escaping (DesktopActionContext) throws -> DesktopActionOutcome?) {
        self.name = name; self.title = title; self.scope = scope; self.arguments = arguments; self.defaultKeys = keys
        self.available = available ?? { context in scope == .window || context.pane != nil }
        self.run = run
    }

    var descriptor: DesktopActionDescriptor {
        DesktopActionDescriptor(name: name, title: title, scope: scope, arguments: arguments, keys: keys.map(\.display))
    }

    /// Validate arguments, then run. A failure changes nothing.
    @discardableResult
    func perform(_ context: DesktopActionContext) throws -> DesktopActionOutcome {
        if let unknown = context.args.keys.sorted().first(where: { name in !arguments.contains { $0.name == name } }) {
            throw DesktopArgumentError("\(self.name) takes no argument \(unknown); see lf desktop actions. Nothing changed.")
        }
        if let missing = arguments.first(where: { $0.required && context.args[$0.name] == nil }) {
            throw DesktopArgumentError("\(name) requires \(missing.name)=…; nothing changed.")
        }
        // A view part named by `part` stands in for the pane.
        if scope == .pane, context.args["part"] == nil { _ = try context.addressed }
        let outcome = try run(context)
        return outcome ?? DesktopActionOutcome(pane: context.pane?.id, tab: context.tab ?? context.pane?.content.selectedTabID)
    }

    static func named(_ name: String) throws -> DesktopAction {
        guard let action = all.first(where: { $0.name == name }) else {
            throw DesktopArgumentError("Unknown action \(name); see lf desktop actions. Nothing changed.")
        }
        return action
    }

    static func shortcut(_ name: String, args: [String: String] = [:]) -> String? {
        (try? named(name))?.keys.first(where: { $0.args == args })?.display
    }

    /// The registry action and arguments a key press performs.
    static func binding(characters: String?, keyCode: UInt16 = 0, specialKey: NSEvent.SpecialKey? = nil,
                        modifiers: NSEvent.ModifierFlags,
                        context: @autoclosure () -> DesktopActionContext? = nil) -> (DesktopAction, [String: String])? {
        var resolved: DesktopActionContext??
        var windowBinding: (DesktopAction, [String: String])?
        for action in all {
            guard let binding = action.keys.first(where: {
                $0.matches(characters: characters, keyCode: keyCode, specialKey: specialKey, modifiers: modifiers)
            }) else { continue }
            let current = resolved ?? { let value = context(); resolved = .some(value); return value }()
            if let current {
                guard action.available(current.with(args: binding.args)) else { continue }
                if action.scope == .window {
                    windowBinding = (action, binding.args)
                    continue
                }
            }
            return (action, binding.args)
        }
        return windowBinding
    }

    /// The socket's entry: resolve the exact target, then perform.
    static func perform(_ request: DesktopActionRequest, model: WorkModel,
                        workspaces: SessionsWorkspaceRegistry, window: NSWindow? = nil) throws -> DesktopActionOutcome {
        let action = try named(request.action)
        var workspace: SessionsWorkspace?
        var pane: PaneState?
        if action.name == "use-selection-for-find" {
            if !model.navigation.showsSelection, model.navigation.startingTask == nil,
               let selected = workspaces.selectedWork, workspaces.visibleWork.contains(selected) {
                workspace = workspaces.retained(selected)
            }
            pane = workspace?.multiplexer.focusedPane
        } else if let target = request.pane {
            (workspace, pane, _) = try workspaces.retainedPane(for: target)
        }
        return try action.perform(DesktopActionContext(model: model, workspaces: workspaces, workspace: workspace,
            pane: pane, tab: request.pane?.tab, args: request.args, window: window))
    }

    // MARK: - Registry

    private static let taskTool: (DesktopActionContext) -> Bool = { $0.pane != nil && $0.workspace?.key.taskId != nil }

    static let all: [DesktopAction] = navigation + panes + tools + chat

    static func chatCommands(in context: DesktopActionContext) -> [SessionChatCommand] {
        chat.filter { $0.available(context) }.map { action in
            SessionChatCommand(id: action.name, title: action.title, keys: action.keys.map(\.display).joined(separator: " / ")) {
                do { try action.perform(context) }
                catch { context.model.navigation.notices.post(Notice(error.localizedDescription)) }
            }
        }
    }

    private static func chatAction(
        _ name: String, _ title: String, keys: [DesktopKeyBinding], run: @escaping (SessionChatModel) -> Void
    ) -> DesktopAction {
        DesktopAction("chat-" + name, title, scope: .pane, keys: keys, available: { $0.chatModel != nil }) { context in
            guard let chat = context.chatModel else {
                throw DesktopTargetError("Open Chat in the addressed Session pane first.")
            }
            run(chat)
            return nil
        }
    }

    private static let chat: [DesktopAction] = [
        chatAction("find", "Find in transcript", keys: [.init(.character("f"), .command)]) { $0.openFind(using: .shared) },
        chatAction("stash", "Stash or restore draft", keys: [.init(.character("s"), .command)]) { $0.toggleStash() },
        chatAction("activity", "Cycle activity", keys: [.init(.character("d"), [.command, .shift]), .init(.character("v"), [], alternate: "reading")]) { _ in
            UserDefaults.standard.cycleChatActivity()
        },
        chatAction("commands", "Show Chat commands", keys: [.init(.character("?"), .shift)]) { $0.openCommandList() },
        chatAction("next-turn", "Focus next turn", keys: [.init(.character("j"), [])]) { $0.focusTurn(1) },
        chatAction("previous-turn", "Focus previous turn", keys: [.init(.character("k"), [])]) { $0.focusTurn(-1) },
        chatAction("toggle-turn", "Toggle turn disclosures", keys: [.init(.character("o"), [])]) { $0.toggleFocusedTurnDisclosures() },
        chatAction("cite", "Cite agent reply", keys: [.init(.character("c"), [])]) { $0.citeFocusedTurn() },
        chatAction("copy-turn", "Copy turn as Markdown", keys: [.init(.character("y"), [])]) {
            guard let markdown = $0.focusedTurnMarkdown else { return }
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(markdown, forType: .string)
        },
        chatAction("latest", "Jump to latest", keys: [.init(.character("g"), .shift)]) { $0.jumpToLatest() },
        chatAction("compose", "Focus composer", keys: [.init(.character("/"), [])]) { $0.focusComposer() },
    ]

    private static let navigation: [DesktopAction] = [
        DesktopAction("back", "Back", keys: [.init(.character("["), .command)]) { context in
            guard !context.model.navigation.backStack.isEmpty else { throw DesktopTargetError("Nothing to go back to. Nothing changed.") }
            context.model.goBack()
            return nil
        },
        DesktopAction("forward", "Forward", keys: [.init(.character("]"), .command)]) { context in
            guard !context.model.navigation.forwardStack.isEmpty else { throw DesktopTargetError("Nothing to go forward to. Nothing changed.") }
            context.model.goForward()
            return nil
        },
        DesktopAction("goto", "Working Task", arguments: [.init(name: "index", kind: .integer, required: true)],
            keys: (1...9).map { .init(.character(Character(String($0))), .command, args: ["index": String($0)]) }) { context in
            let index = try context.integer("index")
            let ids = context.model.sidebarTaskIDs
            guard ids.indices.contains(index - 1) else {
                throw DesktopTargetError("The sidebar has no Task at position \(index); it has \(ids.count). Nothing changed.")
            }
            context.model.selectSidebarTask(slot: index - 1)
            return nil
        },
        DesktopAction("next", "Next Task", keys: [.init(.tab, .control)]) { try cycle($0, by: 1) },
        DesktopAction("previous", "Previous Task", keys: [.init(.tab, [.control, .shift])]) { try cycle($0, by: -1) },
        DesktopAction("new-task", "New Task", keys: [.init(.character("n"), .command)],
                      available: { $0.model.repoPath != nil }) { context in
            guard context.model.repoPath != nil else { throw DesktopTargetError("Open a repository first. Nothing changed.") }
            context.model.navigation.palette = .newTask
            return nil
        },
        DesktopAction("working-tasks", WorkNavigation.workingTasksTitle) { context in
            context.model.selectWorkingTasksDashboard()
            return nil
        },
        // lf resolves the tile as `-p` does and sends its full Work ID.
        DesktopAction("enter", "Enter Tile", arguments: [.init(name: "tile", kind: .string, required: true)]) { context in
            let model = context.model
            let id = try context.string("tile")
            let tiles: [WorkMemberRef]? = switch model.navigation.destination {
            case .workingTasks: model.boardTiles(.workingTasks)
            case .dashboard, .view: model.selectedViewPlan?.projection.visible
            case .work: model.navigation.waveView.map { model.boardTiles($0) }
            case .entered: nil
            }
            guard let tiles else { throw DesktopTargetError("This window shows no tiles. Nothing changed.") }
            guard let member = tiles.first(where: { $0.work.id == id }) else {
                throw DesktopTargetError("\(id) is not a tile here. Nothing changed.")
            }
            model.enterTile(member.work, origin: nil)
            return nil
        },
        DesktopAction("page", "Turn Wave Tasks to Page", arguments: [.init(name: "page", kind: .integer, required: true)],
                      available: { $0.model.navigation.waveView != nil }) { context in
            let model = context.model
            guard let wave = model.navigation.waveView, let plan = model.boardPlan(wave) else {
                throw DesktopTargetError("This window shows no Wave view. Nothing changed.")
            }
            let pages = plan.slots.pages(plan.taskTiles).count
            guard let page = Int(try context.string("page")), (1...pages).contains(page) else {
                throw DesktopArgumentError("page must be 1 to \(pages); nothing changed.")
            }
            model.turnPage(wave, to: page - 1)
            return nil
        },
    ]

    /// `lf desktop do hide|show -p backlog|tiles` names a Wave view part in place of a pane.
    private static let part = DesktopActionArgument(name: "part", kind: .string, required: false)

    /// The Wave view part `part=` names; nil when the action addresses a pane.
    private static func viewPart(_ context: DesktopActionContext) throws -> (WorkNavigation.Board, WaveViewPart)? {
        guard let name = context.args["part"] else { return nil }
        guard let view = context.model.navigation.waveView else {
            throw DesktopTargetError("This window shows no Wave view. Nothing changed.")
        }
        guard let part = WaveViewPart(rawValue: name) else {
            throw DesktopArgumentError("part=\(name) is not backlog, session or tiles; nothing changed.")
        }
        return (view, part)
    }

    /// Move the divider between `part` and `toward=` so `part` takes `ratio` of their split.
    private static func resizeViewPart(_ context: DesktopActionContext, view: WorkNavigation.Board,
                                       part: WaveViewPart, ratio: Double) throws {
        let value = try context.string("toward")
        guard let toward = WaveViewPart(rawValue: value), toward != part else {
            throw DesktopArgumentError("toward=\(value) must name another of backlog, session or tiles; nothing changed.")
        }
        var ratios = context.model.navigation.waveRatios[view] ?? WaveViewRatios()
        switch (part, toward) {
        case (.session, .backlog): ratios.session = ratio
        case (.backlog, .session): ratios.session = 1 - ratio
        case (.tiles, _): ratios.band = 1 - ratio
        case (_, .tiles): ratios.band = ratio
        default: return
        }
        context.model.navigation.waveRatios[view] = ratios
    }

    /// Hide or show the named Wave view part; false when the action addresses a pane.
    private static func setViewPart(_ context: DesktopActionContext, hidden: Bool) throws -> Bool {
        guard let (view, part) = try viewPart(context) else { return false }
        let name = part.rawValue
        guard context.model.isHidden(part, in: view) != hidden else {
            throw DesktopTargetError("\(name) is already \(hidden ? "hidden" : "shown"); nothing changed.")
        }
        context.model.setHidden(part, hidden, in: view)
        return true
    }

    private static func cycle(_ context: DesktopActionContext, by offset: Int) throws -> DesktopActionOutcome? {
        guard !context.model.sidebarTaskIDs.isEmpty else { throw DesktopTargetError("The sidebar shows no Tasks. Nothing changed.") }
        context.model.cycleSidebarTask(offset)
        return nil
    }

    private static let panes: [DesktopAction] = [
        DesktopAction("focus", "Focus Pane", scope: .pane, arguments: [.init(name: "direction", kind: .direction, required: false)],
            keys: [(DesktopKeyBinding.Key.left, "left"), (.right, "right"), (.up, "up"), (.down, "down")].map {
                .init($0.0, [.command, .option], args: ["direction": $0.1])
            }) { context in
            let (workspace, pane) = try context.addressed
            let store = workspace.multiplexer
            if let direction = context.args["direction"] {
                let directions: [String: SpatialDirection] = ["left": .left, "right": .right, "up": .up, "down": .down]
                guard let direction = directions[direction] else {
                    throw DesktopArgumentError("direction=\(direction) is not left, right, up or down; nothing changed.")
                }
                store.focus(direction)
                return DesktopActionOutcome(pane: store.focusedPaneId, tab: store.focusedPane.content.selectedTabID)
            }
            let model = context.model, workspaces = context.workspaces
            if let key = workspace.key.legacy {
                if model.navigation.showsSelection, workspaces.openWork.contains(key) { workspaces.focus(key) }
                else { model.select(key.reference) }
            }
            if let tab = context.tab, store.shell(tab) != nil { store.selectShell(tab) } else { store.setFocusedPane(pane.id) }
            if let terminal = try? context.terminal { workspaces.surfaces.focus(terminal) }
            return nil
        },
        DesktopAction("toggle-split-focus", "Toggle Split Focus", scope: .pane,
            keys: [.init(.character("l"), [.command, .option])],
            available: { splitPeer($0) != nil }) { context in
            let (workspace, _) = try context.addressed
            guard let peer = splitPeer(context) else {
                throw DesktopTargetError("No other pane is visible across the split; nothing changed.")
            }
            workspace.multiplexer.setFocusedPane(peer.id)
            return DesktopActionOutcome(pane: peer.id, tab: peer.content.selectedTabID)
        },
        DesktopAction("cycle-side-tab", "Cycle Browser Tab", scope: .pane,
            arguments: [.init(name: "direction", kind: .direction, required: true)],
            keys: [.init(.left, [.command, .control], args: ["direction": "left"]),
                   .init(.right, [.command, .control], args: ["direction": "right"])],
            available: { browserTabs($0).tabs.count > 1 }) { context in
            let (workspace, _) = try context.addressed
            let direction = try context.string("direction")
            guard direction == "left" || direction == "right" else {
                throw DesktopArgumentError("direction=\(direction) is not left or right; nothing changed.")
            }
            let (tabs, selected) = browserTabs(context)
            guard tabs.count > 1 else {
                throw DesktopTargetError("No other Browser tab is visible; nothing changed.")
            }
            let next: BrowserPaneTab
            if let index = tabs.firstIndex(where: { $0.id == selected }) {
                let offset = direction == "left" ? -1 : 1
                next = tabs[(index + offset + tabs.count) % tabs.count]
            } else {
                next = direction == "left" ? tabs[tabs.count - 1] : tabs[0]
            }
            workspace.selectBrowserTab(next, focus: false)
            return browserOutcome(workspace)
        },
        DesktopAction("zoom", "Zoom Pane", scope: .pane, arguments: [.init(name: "on", kind: .boolean, required: false), part],
            keys: [.init(.return, [.command, .shift])]) { context in
            if let (view, part) = try viewPart(context) {
                let on = try context.boolean("on") ?? (context.model.zoomedPart(in: view) != part)
                context.model.setZoomed(on ? part : nil, in: view)
                return nil
            }
            let (workspace, pane) = try context.addressed
            if let on = try context.boolean("on") { workspace.multiplexer.setZoom(pane.id, enabled: on) }
            else { workspace.toggleFocus(pane.id) }
            return nil
        },
        DesktopAction("hide", "Hide Pane", scope: .pane, arguments: [part]) { context in
            if try setViewPart(context, hidden: true) { return nil }
            let (workspace, pane) = try context.addressed
            workspace.setCollapsed(paneId: pane.id, collapsed: true)
            return nil
        },
        DesktopAction("close", "Close Tab", scope: .pane, keys: [.init(.character("w"), .command)]) { context in
            let (workspace, pane) = try context.addressed
            workspace.closePane(pane.id, tab: context.tab)
            return nil
        },
        DesktopAction("show", "Show Pane", scope: .pane, arguments: [part]) { context in
            if try setViewPart(context, hidden: false) { return nil }
            let (workspace, pane) = try context.addressed
            guard workspace.multiplexer.collapsedPaneIds.contains(pane.id) else {
                throw DesktopTargetError("\(pane.id) is already shown; nothing changed.")
            }
            workspace.setCollapsed(paneId: pane.id, collapsed: false)
            return nil
        },
        DesktopAction("reopen", "Undo Close", scope: .pane, keys: [.init(.character("t"), [.command, .shift])],
            available: { $0.workspace?.multiplexer.canUndoClose == true }) { context in
            let (workspace, _) = try context.addressed
            let store = workspace.multiplexer
            guard store.canUndoClose else { throw DesktopTargetError("Nothing was closed; nothing changed.") }
            store.undoClose()
            return DesktopActionOutcome(pane: store.focusedPaneId, tab: store.focusedPane.content.selectedTabID)
        },
        DesktopAction("move", "Move Pane", scope: .pane, arguments: [
            .init(name: "destination", kind: .pane, required: true), .init(name: "axis", kind: .axis, required: true),
        ]) { context in
            let (workspace, pane) = try context.addressed
            let destination = try context.peer("destination")
            let value = try context.string("axis")
            guard let axis = SplitAxis(rawValue: value) else {
                throw DesktopArgumentError("axis=\(value) is not horizontal or vertical; nothing changed.")
            }
            workspace.multiplexer.move(pane.id, beside: destination.id, axis: axis)
            return nil
        },
        DesktopAction("resize", "Resize Pane", scope: .pane, arguments: [
            .init(name: "toward", kind: .pane, required: true), .init(name: "ratio", kind: .ratio, required: true), part,
        ]) { context in
            let value = try context.string("ratio")
            guard let ratio = Double(value), ratio.isFinite, (0.1...0.9).contains(ratio) else {
                throw DesktopArgumentError("Split ratio must be between 0.1 and 0.9; nothing changed.")
            }
            if let (view, part) = try viewPart(context) {
                try resizeViewPart(context, view: view, part: part, ratio: ratio)
                return nil
            }
            let (workspace, pane) = try context.addressed
            let toward = try context.peer("toward")
            workspace.multiplexer.updateRatio(between: pane.id, and: toward.id, ratio: ratio)
            return nil
        },
        DesktopAction("send", "Send Text", scope: .pane, arguments: [
            .init(name: "text", kind: .string, required: true), .init(name: "surface", kind: .string, required: false),
        ]) { context in
            let terminal = try context.terminal
            try context.workspaces.surfaces.insertText(try context.string("text"), terminal: terminal,
                surface: try context.surface(for: terminal))
            return nil
        },
        DesktopAction("send-key", "Send Key", scope: .pane, arguments: [
            .init(name: "key", kind: .key, required: true), .init(name: "surface", kind: .string, required: false),
        ]) { context in
            let value = try context.string("key")
            guard let key = DesktopKey(rawValue: value) else {
                throw DesktopArgumentError("key=\(value) is not one of \(DesktopKey.allCases.map(\.rawValue).joined(separator: ", ")); nothing changed.")
            }
            let terminal = try context.terminal
            try context.workspaces.surfaces.sendKey(key, terminal: terminal, surface: try context.surface(for: terminal))
            return nil
        },
    ]

    private static func splitPeer(_ context: DesktopActionContext) -> PaneState? {
        guard let store = context.workspace?.multiplexer, let pane = context.pane,
              store.isVisible(pane), let session = store.sessionPane, store.isVisible(session) else { return nil }
        if pane.kind != .session { return session }
        return [store.browserPane, store.shellPane].compactMap { $0 }.first(where: store.isVisible)
    }

    private static func browserTabs(_ context: DesktopActionContext) -> (tabs: [BrowserPaneTab], selected: String?) {
        guard let workspace = context.workspace, let pane = workspace.multiplexer.browserPane,
              workspace.multiplexer.isVisible(pane), case .browser(let taskId, _, _, _) = pane.content else { return ([], nil) }
        return workspace.browserTabs(in: pane, task: context.model.task(id: taskId)?.task)
    }

    private static let tools: [DesktopAction] = [
        DesktopAction("use-selection-for-find", "Use Selection for Find", scope: .window,
            keys: [.init(.character("e"), .command)], available: { $0.selectionForFind != nil }) { context in
            try context.useSelectionForFind()
            return nil
        },
        // Scripts add a tab without moving focus; ⌘T focuses it.
        DesktopAction("run", "New Terminal", scope: .pane, arguments: [
            .init(name: "command", kind: .string, required: false), .init(name: "focus", kind: .boolean, required: false),
        ], keys: [.init(.character("t"), .command, args: ["focus": "true"])], available: taskTool) { context in
            let workspace = try context.task
            if let line = context.args["command"] { try validateDesktopLiteralText(line) }
            let shell = try workspace.newShell(focus: try context.boolean("focus") ?? false)
            // The line is typed into the tab's own shell, as a person would, so the
            // tab outlives the command and `wait` reads its finish.
            if let line = context.args["command"], let terminal = shell?.content.selectedShell?.terminal {
                try context.workspaces.surfaces.submit(line, terminal: terminal)
            }
            return DesktopActionOutcome(pane: shell?.id, tab: shell?.content.selectedShell?.id)
        },
        DesktopAction("toggle-shell", "Toggle Shell", scope: .pane, keys: [.init(.character("`"), .control)],
            available: taskTool) { context in
            let workspace = try context.task
            try workspace.toggleShell()
            return DesktopActionOutcome(pane: workspace.multiplexer.shellPane?.id, tab: workspace.multiplexer.shellPane?.content.selectedTabID)
        },
        DesktopAction("toggle-browser", "Toggle Browser", scope: .pane, keys: [.init(.character("e"), [.command, .shift])],
            available: taskTool) { context in
            let workspace = try context.task
            workspace.toggleBrowser()
            return browserOutcome(workspace)
        },
        DesktopAction("toggle-chat", "Toggle Chat", scope: .pane, keys: [.init(.character("g"), [.command, .shift])],
            available: { $0.chatTarget != nil }) { context in
            guard let workspace = context.workspace, let (pane, key, sessions) = context.chatTarget else {
                throw DesktopTargetError("Address an interactive Session pane to switch between Chat and TUI.")
            }
            let mode: SessionChatStateStore.Mode = sessions.sessionMode(key, in: pane) == .chat ? .tui : .chat
            sessions.showSessionMode(mode, in: pane, workspace: workspace)
            return DesktopActionOutcome(pane: pane.id, tab: nil)
        },
        DesktopAction("files", "Show Files", scope: .pane,
            arguments: [.init(name: "path", kind: .string, required: false), .init(name: "lines", kind: .string, required: false),
                        .init(name: "mode", kind: .string, required: false)], available: taskTool) { context in
            guard let path = context.args["path"] else { return try show(.files, context) }
            guard !path.isEmpty, !path.hasPrefix("/"), !path.split(separator: "/").contains("..") else {
                throw DesktopArgumentError("Files needs a path inside the checkout.")
            }
            let mode = context.args["mode"] ?? "read"
            guard ["read", "diff"].contains(mode) else { throw DesktopArgumentError("Expected read or diff mode.") }
            var lines: ClosedRange<Int>?
            if let address = context.args["lines"] {
                let ends = address.split(separator: "-", omittingEmptySubsequences: false)
                guard (1...2).contains(ends.count), let start = Int(ends[0]), let end = ends.last.flatMap({ Int($0) }),
                      start > 0, start <= end else { throw DesktopArgumentError("Expected LINE or LINE-END.") }
                lines = start...end
            }
            let request = FilesBrowserState.Presentation(path: path, lines: lines, mode: mode == "diff" ? .diff : .read)
            let workspace = try context.task
            let task = workspace.key.taskId.flatMap { context.model.task(id: $0)?.task }
            if let pane = workspace.multiplexer.browserPane, workspace.multiplexer.isVisible(pane) {
                switch pane.content.selectedBrowserTab {
                case .files, .changes:
                    let files = try workspace.files(for: pane.content, task: task, query: RegistryQueryLocal.shared)
                    if files.holdsPresentation {
                        files.browser.offer(request)
                        return browserOutcome(workspace)
                    }
                default: break
                }
            }
            let outcome = try show(.files, context)
            if let pane = workspace.multiplexer.browserPane {
                try workspace.files(for: pane.content, task: task, query: RegistryQueryLocal.shared).openPresentation(request)
            }
            return outcome
        },
        DesktopAction("files-find", "Find File in Checkout", scope: .pane,
            keys: [.init(.character("p"), .command)], available: { $0.filesBrowser != nil }) { context in
            guard let files = context.filesBrowser else { throw DesktopTargetError("Open the Task browser to find a file.") }
            files.chooseFile()
            return nil
        },
        DesktopAction("files-find-text", "Find in File", scope: .pane,
            keys: [.init(.character("f"), .command)], available: { $0.readingFiles?.selection != nil }) { context in
            guard let files = context.readingFiles, files.selection != nil else { throw DesktopTargetError("Open a file to find text.") }
            files.filePicker = nil
            let find = files.find ?? FileFind()
            find.open(using: .shared)
            files.find = find
            return nil
        },
        DesktopAction("files-grep", "Search Text in Checkout", scope: .pane,
            keys: [.init(.character("f"), [.shift, .command])], available: { $0.readingFiles != nil }) { context in
            guard let files = context.readingFiles else { throw DesktopTargetError("Open Files to search the checkout.") }
            files.chooseFile(.grep)
            return nil
        },
        DesktopAction("files-outline", "Show File Outline", scope: .pane,
            keys: [.init(.character("o"), [.command, .shift])], available: { $0.readingFiles?.selectedDocument != nil }) { context in
            guard let files = context.readingFiles, files.selectedDocument != nil else { throw DesktopTargetError("Open a file to see its outline.") }
            files.jumps.search(.outline, line: files.jumps.readingLine, in: files)
            return nil
        },
        DesktopAction("files-back", "Previous File Location", scope: .pane,
            keys: [.init(.character("["), .command)], available: { $0.readingFiles?.jumps.back.isEmpty == false }) { context in
            guard let files = context.readingFiles, !files.jumps.back.isEmpty else { throw DesktopTargetError("No previous file location.") }
            files.jumps.step(backwards: true, in: files)
            return nil
        },
        DesktopAction("files-forward", "Next File Location", scope: .pane,
            keys: [.init(.character("]"), .command)], available: { $0.readingFiles?.jumps.forward.isEmpty == false }) { context in
            guard let files = context.readingFiles, !files.jumps.forward.isEmpty else { throw DesktopTargetError("No next file location.") }
            files.jumps.step(backwards: false, in: files)
            return nil
        },
        DesktopAction("files-edit", "Toggle File Editing", scope: .pane,
            keys: [.init(.character("e"), [.control, .command])], available: { $0.editableFile != nil }) { context in
            guard let files = context.editableFile else { throw DesktopTargetError("Open a text file in Files to edit it.") }
            files.mode = files.mode == .edit ? .read : .edit
            return nil
        },
        DesktopAction("details", "Show Task Details", scope: .pane,
            arguments: [.init(name: "page", kind: .string, required: true)],
            keys: [(Character("1"), "brief"), (Character("2"), "diff"), (Character("3"), "files")].map {
                DesktopKeyBinding(.character($0.0), [.command, .option], args: ["page": $0.1])
            }, available: taskTool) { context in
            let value = try context.string("page")
            guard let page = TaskFilesStore.Page.allCases.first(where: { $0.rawValue.lowercased() == value }) else {
                throw DesktopArgumentError("page=\(value) is not brief, diff or files; nothing changed.")
            }
            let outcome = try show(.files, context)
            let workspace = try context.task
            if let browser = workspace.multiplexer.browserPane {
                let task = workspace.key.taskId.flatMap { context.model.task(id: $0)?.task }
                try workspace.files(for: browser.content, task: task, query: RegistryQueryLocal.shared).page = page
            }
            return outcome
        },
        DesktopAction("graph-log", "Show Graph Processes", scope: .pane, available: taskTool) { context in
            try show(.graphLog, context)
        },
        DesktopAction("browse", "Open Web Page", scope: .pane, arguments: [.init(name: "url", kind: .url, required: true)]) { context in
            let value = try context.string("url")
            guard let url = URL(string: value), let page = BrowserTab.page(url) else {
                throw DesktopArgumentError("url=\(value) is not an http or https address; nothing changed.")
            }
            return try show(page, context)
        },
        // ⌘[ and ⌘] stay Desktop navigation; the page's own Back and Forward are scriptable and in its toolbar.
        DesktopAction("page-back", "Web Page Back", scope: .pane, available: webPage) { context in
            let page = try page(context)
            guard page.canGoBack else { throw DesktopTargetError("The web page has nothing to go back to. Nothing changed.") }
            page.goBack()
            return nil
        },
        DesktopAction("page-forward", "Web Page Forward", scope: .pane, available: webPage) { context in
            let page = try page(context)
            guard page.canGoForward else { throw DesktopTargetError("The web page has nothing to go forward to. Nothing changed.") }
            page.goForward()
            return nil
        },
        DesktopAction("reload", "Reload Web Page", scope: .pane, keys: [.init(.character("r"), .command)],
            available: webPage) { context in
            try page(context).reload()
            return nil
        },
        DesktopAction("refresh-session", "Refresh Session", scope: .pane) { context in
            let (workspace, pane) = try context.addressed
            guard let id = pane.sessionId, context.model.headlessSession(id, in: workspace) == nil else {
                throw DesktopTargetError("Address an interactive Session pane to refresh its terminal; nothing changed.")
            }
            Perf.userAction(.reconnect, scenario: "refresh_to_typing", id: id,
                            repository: context.model.repoPath, liveSessions: context.model.liveSessionCount,
                            owner: workspace.performanceOwner) {
                Perf.acknowledged(.reconnect, id: id, owner: workspace.performanceOwner)
                Task { @MainActor in
                    await context.workspaces.refreshSession(id, in: workspace)
                    Perf.reconnected(id: id, owner: workspace.performanceOwner)
                }
            }
            return DesktopActionOutcome(pane: pane.id, tab: nil)
        },
        DesktopAction("switch", "Switch Conversation", scope: .pane,
            arguments: [.init(name: "session", kind: .string, required: true)]) { context in
            let (workspace, _) = try context.addressed
            let id = try context.string("session")
            let model = context.model
            let candidates = workspace.key.taskId.map { model.taskSessions($0) } ?? model.sessions.value ?? []
            guard let record = candidates.first(where: { $0.id == id }) else {
                throw DesktopTargetError("Session \(id) is not a conversation of this Work; nothing changed.")
            }
            context.workspaces.revealSession(record, in: workspace)
            return DesktopActionOutcome(pane: workspace.multiplexer.sessionPane?.id, tab: nil)
        },
    ]

    private static let webPage: (DesktopActionContext) -> Bool = { (try? webTab($0)) != nil }

    /// The addressed browser tab when it is a web page; Files and Graph processes are not.
    private static func webTab(_ context: DesktopActionContext) throws -> (SessionsWorkspace, id: String, url: URL) {
        let (workspace, pane) = try context.addressed
        guard case .browser(_, let tabs, let selected, _) = pane.content,
              case .url(let id, let url)? = tabs.first(where: { $0.id == (context.tab ?? selected) }) else {
            throw DesktopTargetError("The addressed tab is not a web page; nothing changed.")
        }
        return (workspace, id, url)
    }

    private static func page(_ context: DesktopActionContext) throws -> WKWebView {
        let (workspace, id, url) = try webTab(context)
        return workspace.pages.view(for: id, url: url)
    }

    private static func show(_ tab: BrowserTab, _ context: DesktopActionContext) throws -> DesktopActionOutcome {
        let workspace = try context.task
        workspace.showBrowser(tab, from: context.pane?.content.kind == .browser ? nil : context.pane, focus: false)
        return browserOutcome(workspace)
    }

    private static func browserOutcome(_ workspace: SessionsWorkspace) -> DesktopActionOutcome {
        let browser = workspace.multiplexer.browserPane
        return DesktopActionOutcome(pane: browser?.id, tab: browser?.content.selectedTabID)
    }
}

extension PaneContent {
    /// The selected shell or browser tab; a session pane has none.
    var selectedTabID: String? {
        switch self {
        case .shell: selectedShell?.id
        case .browser: selectedBrowserTab?.id
        case .session: nil
        }
    }
}

/// Intercepts registry keys before a retained terminal can consume them.
struct DesktopActionMonitor: NSViewRepresentable {
    /// The context a key press acts in, read at the moment of the press.
    let context: () -> DesktopActionContext
    let failed: (Error) -> Void

    func makeCoordinator() -> Coordinator { Coordinator(context: context, failed: failed) }

    func makeNSView(context: Context) -> NSView {
        let view = NSView(frame: .zero)
        context.coordinator.install(for: view)
        return view
    }

    func updateNSView(_ nsView: NSView, context: Context) {
        context.coordinator.view = nsView
        context.coordinator.context = self.context
        context.coordinator.failed = failed
    }

    static func dismantleNSView(_ nsView: NSView, coordinator: Coordinator) { coordinator.uninstall() }

    @MainActor
    final class Coordinator {
        weak var view: NSView?
        var context: () -> DesktopActionContext
        var failed: (Error) -> Void
        private var monitor: Any?
        private weak var chordTarget: FileJumps.Target?

        init(context: @escaping () -> DesktopActionContext, failed: @escaping (Error) -> Void) {
            self.context = context
            self.failed = failed
        }

        func install(for view: NSView) {
            self.view = view
            monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
                guard let self, let window = self.view?.window,
                      window.acceptsPaneEvent(from: event.window),
                      (window.firstResponder as? NSTextInputClient)?.hasMarkedText() != true else {
                    self?.chordTarget = nil
                    return event
                }
                return self.handle(event, in: window) ? nil : event
            }
        }

        func handle(_ event: NSEvent, in window: NSWindow) -> Bool {
            let firstResponder = window.firstResponder
            let modifiers = event.modifierFlags
            let key = event.charactersIgnoringModifiers
            let flags = modifiers.intersection([.command, .shift, .option, .control])
            lazy var current = context()
            lazy var chat = current.chatModel
            lazy var binding = DesktopAction.binding(characters: key, keyCode: event.keyCode,
                specialKey: event.specialKey, modifiers: modifiers, context: current)
            if let chat, chat.hasReadingOverlay {
                chordTarget = nil
                if flags.isEmpty, event.keyCode == 53 { return chat.dismissReadingLayer() }
                if chat.acceptsFindShortcuts, let (action, args) = binding,
                   action.name == "chat-find" || action.name == "use-selection-for-find" {
                    do { try action.perform(current.with(args: args)) } catch { failed(error) }
                    return true
                }
                // The in-pane overlay owns the keys before its field takes AppKit focus.
                if SessionChatModel.isComposerResponder(firstResponder) { return true }
                // Keep registry actions with menu equivalents off the background pane, too.
                return !flags.subtracting(.shift).isEmpty && binding != nil
            }
            if handleReadKey(key, modifiers: modifiers, firstResponder: firstResponder) { return true }

            if flags.subtracting(.shift).isEmpty {
                guard Self.isReading(firstResponder) else { return false }
                if flags.isEmpty, let chat {
                    if event.keyCode == 53, chat.dismissReadingLayer() { return true }
                    if chat.scrollTranscript(for: event.specialKey, in: window) { return true }
                }
            }

            guard let (action, args) = binding else { return false }
            do { try action.perform(current.with(args: args)) } catch { failed(error) }
            return true
        }

        private static func isReading(_ responder: NSResponder?) -> Bool {
            if let editor = responder as? NSTextView {
                let field = editor.isFieldEditor ? editor.delegate as? NSTextField : nil
                return !(field?.isEditable ?? editor.isEditable)
            }
            #if GHOSTTY_ENABLED
            if responder is GhosttyMetalView { return false }
            #endif
            return (responder as? NSTextField)?.isEditable != true
        }

        func handleReadKey(_ key: String?, modifiers: NSEvent.ModifierFlags, firstResponder: NSResponder?) -> Bool {
            let pending = chordTarget
            chordTarget = nil
            guard modifiers.intersection([.command, .shift, .option, .control]).isEmpty,
                  key == "g" || (pending != nil && (key == "d" || key == "r")),
                  Self.isReading(firstResponder),
                  let files = context().readingFiles, files.mode == .read, files.find == nil, files.filePicker == nil,
                  let target = files.jumps.target, target.path == files.selection else { return false }
            if key == "g" {
                chordTarget = target
                return true
            }
            guard pending === target else { return false }
            files.jumps.search(key == "d" ? .definition(target.word) : .references(target.word), line: target.line, in: files)
            return true
        }

        func uninstall() {
            if let monitor { NSEvent.removeMonitor(monitor) }
            monitor = nil
        }
    }
}
#endif
