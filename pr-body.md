Opening a Session that is running in another terminal from Loopflow Mobile used to show "saved, but not running" with **Start it**, and offered **Take over…** only after that tap was refused. Now `session.attach` reports the unshared client, so the offer is the first screen. This also fixes **Start it again** and **New shell**, which did nothing after a terminal ended (a bug on `main` too).

<!-- loopflow:task-pr-context:start -->
> [!NOTE]
> **Task:** Distinguish live unshared clients in session.attach so Mobile offers Take over directly · dd771e
> **PR lifecycle:** The pull request is published for review; no Task settlement is requested.
<!-- loopflow:task-pr-context:end -->

## What changes

- **Mobile:** Opening a Session running in another terminal shows **Take over…** immediately, with the same warning and cost as before. Ending a terminal keeps the grid on screen so **Start it again** and **New shell** can run.
- **Protocol 83:** `session.attach` by Session returns `conflict` with `take_over_required` for a live, or possibly live, unshared interactive client. It returns `not_found` for a saved Session with no client and `unavailable` when the Machine store is missing or unreadable. Before, it returned `not_found` whenever no terminal was held. Revision 82 becomes 83 and requires an exact match, so Desktop, Mobile, the CLI and every connected Machine server must update together. Older clients receive `incompatible`.
- **CLI:** `lf open` to a routed Session treats the take-over conflict from attach as the cue to continue to `session.open`, which still refuses without confirmation.
- **Read-only attach:** `attach_refusal` reads the Machine store. It never starts a provider or settles an exit, so a dead client with no recorded exit stays as it was.
- Desktop's take-over flow is unchanged apart from the revision bump.

## Model changes

No tables, columns, migrations or `-- leaving:` marks change. The only new storage-facing function is `ops::session::attach_refusal`, which reads through the existing `session_summary`. I did not run `scripts/model_size.py`, so there are no before → after counts.

## Risks and limits

- The revision bump is a hard cutover. A Mobile or CLI build one revision behind gets `incompatible`, and an older CLI stops at the conflict before it can send a confirmed open.
- Phone transport was not exercised: the Mac firewall held the ad-hoc branch server, so pairing, TLS and the WebSocket were skipped, and no physical phone was used.
- A taken-over Claude conversation can reopen on the provider's directory trust prompt. It is visible and answerable on the phone.
- A refused **Start it** (a client appearing after the screen loads) is covered by a fixture test only.

## Verification

- Against a private protocol 83 server and a real `lf -i` Claude conversation, with Mobile's client and terminal views in a Simulator over the server's Unix socket: the offer appeared on first open, dismissing and reconnecting sent no `session.open`, and confirming exited the Mac client and made the phone live. Two restarts after `/exit` worked with the fix.
- All 27 Mobile terminal tests passed; the restart test failed before the fix.
- After merging `main`, the 63 `ops::session` Rust tests passed. The other Rust and iOS tests were run before the merge.

## Check after merge

- On a real iPhone, confirm the offer appears on open without tapping **Start it**.
- End a terminal on Mobile, then tap **Start it again** and expect a fresh grid.
