# Open questions (headless assumptions)

- **macOS `.prose()` is a no-op.** Assumed: the brief says "align Mobile with macOS", and macOS keeps
  automatic correction off everywhere. Alternative: `.prose()` re-enables macOS autocorrection on the
  same four fields (plus macOS-only prose like the Steer composer and memory note editor). Not taken —
  widens scope and changes Desktop behavior nobody asked about.
- **Prose capitalization = `.sentences`.** Matches UIKit's default, so prose fields see no change from today.
- **ChatComposerInputIOS** (native `UITextView`, not `InputField`) is out of scope; it keeps whatever
  `keepTypedText()` sets today.
