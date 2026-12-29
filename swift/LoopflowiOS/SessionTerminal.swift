import LoopflowDesign
import Loopflow
import SwiftUI
import UIKit
import LoopflowMobile

/// The keys a provider's menus need that a reply field cannot type, in the
/// key row's order. The keys are Desktop's; the codes are this platform's.
extension DesktopKey {
    static let phoneRow: [DesktopKey] = [.escape, .tab, .up, .down, .left, .right, .enter]

    var title: String {
        switch self {
        case .escape: "Escape"
        case .tab: "Tab"
        case .up: "Up"
        case .down: "Down"
        case .left: "Left"
        case .right: "Right"
        case .enter: "Return"
        case .backspace: "Delete"
        case .delete: "Forward Delete"
        case .home: "Home"
        case .end: "End"
        }
    }

    var symbol: String {
        switch self {
        case .escape: "escape"
        case .tab: "arrow.right.to.line"
        case .up: "arrow.up"
        case .down: "arrow.down"
        case .left: "arrow.left"
        case .right: "arrow.right"
        case .enter: "return"
        case .backspace: "delete.left"
        case .delete: "delete.right"
        case .home: "arrow.up.to.line"
        case .end: "arrow.down.to.line"
        }
    }

    /// The key's USB keyboard usage, which is how the terminal names keys on iOS.
    var usage: UInt32 {
        switch self {
        case .escape: 0x29
        case .tab: 0x2B
        case .up: 0x52
        case .down: 0x51
        case .left: 0x50
        case .right: 0x4F
        case .enter: 0x28
        case .backspace: 0x2A
        case .delete: 0x4C
        case .home: 0x4A
        case .end: 0x4D
        }
    }
}

/// What the reply field and key row ask of the terminal on screen.
@MainActor
final class TerminalActions {
    fileprivate weak var controller: SessionTerminalController?
    func reply(_ text: String) -> Bool { controller?.reply(text) ?? false }
    func press(_ key: DesktopKey) { controller?.press(key) }
}

struct SessionTerminal: UIViewControllerRepresentable {
    let link: TerminalLink
    let actions: TerminalActions
    let chatModel: SessionChatModel?
    let openLink: (TerminalHyperlink) -> Void

    func makeUIViewController(context: Context) -> SessionTerminalController {
        let controller = SessionTerminalController(link: link)
        actions.controller = controller
        updateUIViewController(controller, context: context)
        controller.loadViewIfNeeded()
        return controller
    }

    func updateUIViewController(_ controller: SessionTerminalController, context: Context) {
        controller.chatModel = chatModel
        controller.onLink = openLink
        controller.hardwareKeyboardConnected = context.environment.hardwareKeyboardConnected
        controller.apply(context.environment.theme)
    }

    static func dismantleUIViewController(_ controller: SessionTerminalController, coordinator: ()) {
        controller.link.render = nil
        controller.link.prepareFrame = nil
        controller.terminal.close()
    }
}

/// The Session's terminal, drawn by Ghostty. The software keyboard never types
/// into it: replies go through the reply field, so a stray touch sends nothing.
/// A hardware keyboard types directly once the terminal is tapped.
final class SessionTerminalController: UIViewController, UIScrollViewDelegate {
    let link: TerminalLink
    let terminal = GhosttySurfaceView(frame: .zero)
    weak var chatModel: SessionChatModel?
    var onLink: ((TerminalHyperlink) -> Void)?
    var hardwareKeyboardConnected = false {
        didSet {
            if !hardwareKeyboardConnected && terminal.isFirstResponder { terminal.resignFirstResponder() }
        }
    }
    /// Carries the finger: native scrolling over the terminal's rows, which Ghostty draws.
    private let scroller = UIScrollView()
    private let latest = UIButton(type: .system)
    private var theme: ThemeDefinition?
    private var scroll = GhosttySurfaceView.Scroll()
    private var placing = false

    init(link: TerminalLink) {
        self.link = link
        super.init(nibName: nil, bundle: nil)
    }

    required init?(coder: NSCoder) { fatalError("Use init(link:)") }

    override func viewDidLoad() {
        super.viewDidLoad()
        terminal.isAccessibilityElement = true
        terminal.accessibilityLabel = "Session terminal"
        terminal.accessibilityIdentifier = "session-terminal"
        terminal.onWrite = { [weak link] in link?.send($0) }
        terminal.onGrid = { [weak link] in link?.fit(columns: $0, rows: $1) }
        terminal.onScroll = { [weak self] in self?.place($0) }
        registerForTraitChanges([UITraitPreferredContentSizeCategory.self]) { (controller: SessionTerminalController, _: UITraitCollection) in
            controller.applyAppearance()
        }
        link.render = { [weak self] bytes, reset in self?.render(bytes, reset: reset) }
        link.prepareFrame = { [weak self] in self?.terminal.prepareFrame() }

        scroller.delegate = self
        scroller.contentInsetAdjustmentBehavior = .never
        scroller.scrollsToTop = false
        scroller.showsHorizontalScrollIndicator = false
        scroller.alwaysBounceVertical = true
        scroller.keyboardDismissMode = .interactive
        let tap = UITapGestureRecognizer(target: self, action: #selector(tapped(_:)))
        tap.require(toFail: scroller.panGestureRecognizer)
        scroller.addGestureRecognizer(tap)

        var style = UIButton.Configuration.filled()
        style.title = "Latest"
        style.image = UIImage(systemName: "arrow.down")
        style.imagePadding = 6
        style.cornerStyle = .capsule
        latest.configuration = style
        latest.accessibilityLabel = "Scroll to latest output"
        latest.isHidden = true
        latest.addAction(UIAction { [weak self] _ in self?.showLatest() }, for: .touchUpInside)

        for subview in [terminal, scroller, latest] {
            subview.translatesAutoresizingMaskIntoConstraints = false
            view.addSubview(subview)
        }
        NSLayoutConstraint.activate([
            terminal.topAnchor.constraint(equalTo: view.topAnchor),
            terminal.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            terminal.leadingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.leadingAnchor, constant: Spacing.sm),
            terminal.trailingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.trailingAnchor, constant: -Spacing.sm),
            scroller.topAnchor.constraint(equalTo: terminal.topAnchor),
            scroller.bottomAnchor.constraint(equalTo: terminal.bottomAnchor),
            scroller.leadingAnchor.constraint(equalTo: terminal.leadingAnchor),
            scroller.trailingAnchor.constraint(equalTo: terminal.trailingAnchor),
            latest.centerXAnchor.constraint(equalTo: view.centerXAnchor),
            latest.bottomAnchor.constraint(equalTo: view.bottomAnchor, constant: -Spacing.sm),
            latest.heightAnchor.constraint(greaterThanOrEqualToConstant: HitTarget.touch),
        ])
        applyAppearance()
    }

    func apply(_ theme: ThemeDefinition) {
        guard self.theme != theme else { return }
        self.theme = theme
        applyAppearance()
    }

    /// Theme colours, and the ramp's terminal size scaled by Dynamic Type.
    private func applyAppearance() {
        guard let theme else { return }
        let size = UIFontMetrics(forTextStyle: .body).scaledValue(for: Typography.terminalSize, compatibleWith: traitCollection)
        GhosttyRuntime.shared.apply(theme, fontSize: Double(size))
        guard isViewLoaded else { return }
        view.backgroundColor = theme.terminal.background.uiColor
        scroller.indicatorStyle = theme.isDark ? .white : .black
        latest.configuration?.baseBackgroundColor = theme.palette.definition.surface.uiColor
        latest.configuration?.baseForegroundColor = UIColor(theme.palette.accentInk)
    }

    func reply(_ text: String) -> Bool {
        guard link.reply(text, bracketed: terminal.bracketedPaste) else { return false }
        showLatest()
        return true
    }

    func press(_ key: DesktopKey) { terminal.press(usage: key.usage) }

    @objc func tapped(_ tap: UITapGestureRecognizer) {
        guard !fingerScrolling else { return }
        // Ghostty draws the visible rows in place. Only the scroller's bounds move.
        let point = tap.location(in: terminal)
        let row = terminal.rowHeight
        for dy in row > 0 ? [0, -row, row] : [0] {
            let probe = CGPoint(x: point.x, y: point.y + dy)
            guard terminal.bounds.contains(probe), let target = terminal.linkTarget(at: probe) else { continue }
            onLink?(TerminalHyperlink(target: target, transcript: chatModel?.reading.value,
                                       reportedDirectory: terminal.reportedDirectory))
            return
        }
        if hardwareKeyboardConnected { terminal.becomeFirstResponder() }
    }

    private func render(_ bytes: Data, reset: Bool) {
        if reset {
            terminal.reportedDirectory = nil
            // RIS alone leaves earlier PWD actions queued for Ghostty's next tick.
            terminal.feed(Data("\u{1b}c\u{1b}]7;\u{7}".utf8))
        }
        terminal.feed(bytes)
    }

    // MARK: Scrolling

    private var fingerScrolling: Bool { scroller.isTracking || scroller.isDragging || scroller.isDecelerating }

    /// Ghostty reported its rows. Earlier lines stay put while output arrives
    /// because Ghostty holds the row it shows; only the length grows under the finger.
    private func place(_ next: GhosttySurfaceView.Scroll) {
        scroll = next
        let row = terminal.rowHeight
        placing = true
        scroller.contentSize = CGSize(width: scroller.bounds.width,
                                      height: CGFloat(next.lastOffset) * row + scroller.bounds.height)
        if !fingerScrolling { scroller.contentOffset.y = CGFloat(next.offset) * row }
        placing = false
        latest.isHidden = !next.readingEarlier
    }

    func scrollViewDidScroll(_ scrollView: UIScrollView) {
        let height = terminal.rowHeight
        guard !placing, fingerScrolling, height > 0 else { return }
        let row = min(max(0, Int((scrollView.contentOffset.y / height).rounded())), scroll.lastOffset)
        guard row != scroll.offset else { return }
        scroll.offset = row
        terminal.scroll(toRow: row)
        latest.isHidden = !scroll.readingEarlier
    }

    private func showLatest() {
        scroller.setContentOffset(scroller.contentOffset, animated: false)
        terminal.scrollToLatest()
    }
}
