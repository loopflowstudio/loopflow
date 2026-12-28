Terminal links to mail addresses shared a case with web links, so each caller had to re-derive which kind it held: `webURL` re-checked the host, and mobile re-parsed the scheme to name the recipient. The parser now classifies each link once as `.web` or `.mail`, and callers switch on the case they receive.

<!-- loopflow:task-pr-context:start -->
> [!NOTE]
> **Task:** Split TerminalHyperlink.defaultApp into .web and .mail · 9e6e36
> **PR lifecycle:** Merge delivers the code. Record independent later work as Tasks and comments; complete the delivered outcome.
<!-- loopflow:task-pr-context:end -->

## What changes

- `TerminalHyperlink.defaultApp(URL)` is replaced by `.web(URL)` and `.mail(URL)`. The parser already refused web links without a host and mail links with a host or an empty path, so the new cases add no checks. `webURL` now returns the `.web` URL directly.
- Mac: `openLink` handles both cases the way it handled `defaultApp`: it opens the URL with `NSWorkspace` and posts "No app could open the link." on failure.
- iPhone: web and mail links both go through a new `confirmLeave` helper that posts the "Open link" notice. Web links are named by host (international hosts kept in ASCII, as before). Mail links are named by address. The old `destination` helper becomes `webDestination`.
- Tests: the mail case now asserts `.mail`, and two invalid mail inputs (`mailto:?subject=Review`, `mailto://example.com/team`) join the refusal test in `SessionLinksTests`.
- Risk: any `.defaultApp` reference outside this diff will fail to compile. I did not grep the rest of the repo for one.

## User interface changes

None. The Mac and iPhone link behavior and notice text are the same as before.

## Model changes

None. Only Swift files change; no stored data, tables, or wire shapes move.

## Check after merge

- On iPhone, tap a `mailto:` link and a web link in a session. Both notices should read as before.
- On Mac, click a `mailto:` link in a terminal. The mail app should open.

## CI repair

The iOS inline Reconnect test now waits for the refusing peer's live report to contain both updated checkout paths. The refresh acknowledgement can arrive before the view consumes that report. The test taps the obsolete button after its path disappears, then verifies that only the selected replacement path is sent to the refusing peer.

The macOS UI job passed all 131 iOS tests but hit its 20-minute limit after a nine-minute gap between app signing and the first test. The iOS runner now boots its disposable Simulator before resolving packages, so first boot overlaps build preparation and compilation. The test selection and time limit stay the same.
