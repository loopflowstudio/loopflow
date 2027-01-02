Opening a Session that is running in another terminal from Loopflow Mobile used to show "saved, but not running" with **Start it**, and offered **Take over…** only after that tap was refused. Now `session.attach` reports the unshared client, so the offer is the first screen. This also fixes **Start it again** and **New shell**, which did nothing after a terminal ended (a bug on `main` too).

## What changes

- **Mobile:** opening a Session running in another terminal shows **Take over…** immediately, with the same warning and cost as before. After a dropped connection, **Reconnect** asks for fresh confirmation if that client is still running. Ending a terminal keeps the grid, so **Start it again** and **New shell** can run.
- **Protocol 84:** `session.attach` by Session, with no held or pending terminal, returns `conflict` with `take_over_required` for a live or possibly live unshared interactive client, and `not_found` for a Session with no client. A missing or unreadable Machine store returns `unavailable`. Attach never starts a provider or settles an exit.
- **CLI:** `lf open` to a routed Session treats that conflict as the cue to continue to `session.open`, which still refuses without confirmation. Desktop's TUI panes use the same path and behave as before.
- **Server:** Session and Workspace shell attach share one answer path.
- **Docs:** the server, Sessions and surfaces guides describe the new flow. The Abandon release note no longer promises compatibility with revision 82.

## Model changes

No tables, columns, migrations or `-- leaving:` marks. `ops::session::attach_refusal` is a new read over the existing Session summary.

## Risks and limits

- Revision and minimum both move to 84, so Desktop, Mobile, the CLI and every connected Machine server must update together. Older clients receive `incompatible`.
- Phone transport was not exercised: the Mac firewall held the ad-hoc branch server, so pairing, TLS and the WebSocket were skipped, and no physical phone was used.
- A taken-over Claude conversation can reopen on the provider's directory trust prompt. It is visible and answerable on the phone.
- A refused **Start it** (a client appearing after the screen loads) is covered by a fixture test only.

## Verification

- All 27 Mobile terminal tests passed on the revision 84 build.
- The two real-PTY transport tests for attach (three tests in that run) and the routed-pane take-over test passed on revision 84.
- Before the final sync with `main` (then protocol 83), a private server and a real `lf -i` Claude conversation were driven by Mobile's client and terminal views in a Simulator over the server's Unix socket: the offer appeared on first open, dismissing and reconnecting sent no `session.open`, and confirming exited the Mac client and made the phone live. This was not repeated on 84.
- Repository rules, the architecture check and `cargo fmt --check` passed. CI covers the full suites.

## Check after merge

- On a real iPhone, confirm the offer appears on open without tapping **Start it**.
- End a terminal on Mobile, tap **Start it again** and expect a fresh grid.
