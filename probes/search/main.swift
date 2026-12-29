import AppKit

@MainActor func pump() { RunLoop.main.run(until: Date().addingTimeInterval(0.05)) }
@MainActor func flags(_ e: NSTextView) -> String {
    "repl=\(e.isAutomaticTextReplacementEnabled) spell=\(e.isAutomaticSpellingCorrectionEnabled) quote=\(e.isAutomaticQuoteSubstitutionEnabled) dash=\(e.isAutomaticDashSubstitutionEnabled) contSpell=\(e.isContinuousSpellCheckingEnabled)"
}

@MainActor final class Delegate: NSObject, NSSearchFieldDelegate {
    var clear = false
    var began = 0
    func controlTextDidBeginEditing(_ n: Notification) {
        began += 1
        let field = n.object as! NSSearchField
        let e = field.currentEditor() as! NSTextView
        print("  didBeginEditing #\(began): text=\(field.stringValue.debugDescription)", flags(e))
        if clear {
            e.isAutomaticQuoteSubstitutionEnabled = false
            e.isAutomaticDashSubstitutionEnabled = false
            e.isAutomaticTextReplacementEnabled = false
            e.isAutomaticSpellingCorrectionEnabled = false
        }
    }
}

@MainActor func run() {
    NSApplication.shared.setActivationPolicy(.accessory)
    UserDefaults.standard.setVolatileDomain([
        "NSAutomaticQuoteSubstitutionEnabled": true, "NSAutomaticDashSubstitutionEnabled": true,
        "NSAutomaticTextReplacementEnabled": true, "NSAutomaticSpellingCorrectionEnabled": true,
    ], forName: UserDefaults.argumentDomain)
    let w = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 300, height: 120), styleMask: [.titled], backing: .buffered, defer: false)
    let field = NSSearchField(frame: NSRect(x: 10, y: 10, width: 200, height: 24))
    let other = NSSearchField(frame: NSRect(x: 10, y: 50, width: 200, height: 24))
    let d = Delegate(); field.delegate = d
    w.contentView?.addSubview(field); w.contentView?.addSubview(other)

    print("focus", w.makeFirstResponder(field)); pump()
    let e = field.currentEditor() as! NSTextView
    print("after focus, began=\(d.began)", flags(e), "isWindowEditor:", e === w.fieldEditor(false, for: nil))

    for clear in [false, true] {
        d.clear = clear; d.began = 0
        w.makeFirstResponder(nil); pump()
        field.stringValue = ""
        w.makeFirstResponder(field); pump()
        let e = field.currentEditor() as! NSTextView
        print("clear=\(clear) refocused, began=\(d.began)", flags(e))
        for ch in #""auth probe" --stack"# { e.insertText(String(ch), replacementRange: e.selectedRange()); pump() }
        print("clear=\(clear) typed ->", field.stringValue.debugDescription, flags(e))
    }
    // Does the cleared state survive resign + refocus, and a different field in the same window?
    w.makeFirstResponder(nil); pump(); d.clear = false
    w.makeFirstResponder(field); pump()
    print("refocus after clear:", flags(field.currentEditor() as! NSTextView))
    w.makeFirstResponder(other); pump()
    print("other field same window:", flags(other.currentEditor() as! NSTextView))
}
MainActor.assumeIsolated { run() }
