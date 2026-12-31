# Questions (`a7874d`)

Assumptions taken in the 2026-12-14 concept review of the plan. No code exists yet, so each is reversible by editing `plan.md`.

## Q1. A hold on the Machine replaces `lf server run --offline` and `lf install --no-start` (challenged direction)

Recorded direction named `lf server run --offline`, and the Task's second "Done when" says `lf install` "either stops before server start for this upgrade or the runbook replaces it with explicit steps; a test pins which."

Taken: `<LF_HOME>/verification-hold` decides how any server start comes up. `lf install --hold` writes it before the store advances and otherwise installs as usual; a server it or anything else starts is held (reads only, no effects). `lf server resume` ends it. The pinned test is "no starter brings up effects while the hold exists."

Why: launchd `KeepAlive`, Desktop, every agent launch, `lf ready --subscribe`, and another Machine's SSH dial all start the server through `ensure()`. A flag on one install run and one server process leaves the gaps between them open.

If the letter of the Task is required (install must leave no server process at all): keep the hold and add one line, skip `refresh_after_promotion` when held. Do not go back to the two flags.

## Q2. Should `Status` say the server is held? (wire shape)

Taken: no wire change. `lf machine doctor` shows the hold, refusals name `lf server resume`, and `lf server resume` proves the swap by a changed `instance`.

Cost of the other answer: `held: bool` on `Status` is a required key in Rust and Swift plus a fixture in `tests/fixtures/dto/`. It would let Desktop say "held for verification" instead of showing refused subscriptions. Not needed for the cutover, where Desktop stays quit.

## Q3. Desktop against a held server

Not observed: what Desktop does when every `Subscribe` is refused with `Unavailable` (quiet error, or a hot retry). The runbook keeps Desktop quit until resume. `resume_switch_app` can reopen an app the promotion quit; if that happens under `--hold`, check the retry behavior once on a temp home before the cutover, or skip the reopen while held.

## Q4. `LF_INSTALL_HOLD=1` through the released installer

Assumed the released `0.16.1+a9c2ac935` `lf install` passes its environment to `release/install.sh`. `probe_promoted_server` strips `LF_*` from the server probe, so some spawns do drop these. Confirm in `published.rs::run_release_installer`; if it is stripped, the runbook runs `install.sh --hold` directly.

## Pass 1 choices

- Resume starts a normal server even when stopped. Hold replaces a running server but leaves a stopped Machine stopped. Use EpochFence's stop under registration and admission to cover pre-listen and draining servers as well as an answering socket.
- Doctor warns while held. Limit it to store and hold checks to avoid spawning external diagnostic tools.
- Only admit the verification reads and diagnostics while held. Catalog reads include Git and harness commands and server operations opening a writable store. CLI commands can write a journal or reconnect a repository before they reach the server, so check CLI admission too. The no-server Machine state fallback also suppresses peer calls.
- Test ordinary startup via the cold server connect path to ensure(), without invoking install or promotion. Exercise real protocol requests as well as CLI reads since some CLI commands read directly.

## Pass 2 choices

- Q4 tested with `.lf/scratch/released-handoff.py`. The fixture extracts the release tag, newest release and green build selectors, promotion command, installer launcher and embedded shell from a9c2ac935. It uses fake CLI, network, DMG and signing tools. Stable/preview use the old embedded script. All three routes pass LF_INSTALL_HOLD=1 to the candidate with no hold flag. Only a candidate that understands that variable will honor it. The runbook calls the staged candidate directly.
- A matching running server can answer ensure() without rereading the marker. Explicit install holds therefore stop an existing server under the registration and admission locks, including on a same-build repair. Reuse those locks through selection. Do not restore the prior server on failure or reopen Desktop under the hold. Unrequested same-epoch updates retain their original behavior.
- Held promotion requires a settled installation. Recovering a different pinned switch before validating the new candidate could advance the store without the requested hold. Private installs only copy files, so direct them to server hold. A preview does not place a marker.

## Pass 3 choices

- Use the default account entry at `$HOME/.local/bin/lf` in the staged promotion fixture and runbook. The selected app helper resolves through that entry. Keep the pre-cutover bundle immutable for the comparison. The rollback branch currently puts its standalone snapshot at `members/lf_home/loopflow.db`.
- Both sibling docs are present on their respective Task branches, absent here. The writer checklist expects `lf-binaries` and `strays` before resume, but held Doctor intentionally skips process inspection. Keep the manual PID inventory during the hold and run the two Doctor checks after resume. No sibling files changed.
- The rehearsal ledger is evidence, not a frozen target. Compare the applied version with the candidate's own known version, ordered by applied_at and rowid. The earlier five delivery tables are legacy receipts. Compare them and tracker_actions in both directions against the snapshot.

## Built review (decision pass 1, 9b7183598a)

- Q1 has no explicit ruling. Steer 235cd750 directs the work in the hold's terms: "The new candidate's **promote** path must honor LF_INSTALL_HOLD=1 itself, not just install.sh." Carried to ship-review as open, with the hold as built.
- Q2 gains a third option: a held line in `lf server status` printed from the local marker, no wire change.
- Q3: promotion no longer reopens Desktop under a hold (`resume_switch_app`). Desktop against refused subscriptions is still unobserved.
- Q4 is answered by `.lf/scratch/released-handoff.py` (Pass 2 choices).

## Compress

- Keep CLI and wire admission separate. Local commands can execute before dispatch and the wire exposes operations the CLI never sends. Parse once so the CLI checks exactly the command it runs.
- Keep the marker format, one-shot read set and installation handoff unchanged. Leave the deferred policy for other install subcommands to review.

## Ship review follow-up

- Q1a and Q2a keep the persistent marker and Doctor warning. Q3b rejects a typed --hold before dispatch on every unsupported subcommand. The old installer passes LF_INSTALL_HOLD to all children, so only update and promote consume it. Preserve the preflight, schedule and bootstrap handoff.
- After sync to 5c070389a0 the rollback checklist and script are present. The ed2bc9 writer checklist is still a required checkout path. Use its manual inventory while held, then check lf-binaries and strays after resume. Use the staged x-revision for all protocol checks (35 on this base, 36 on #2193).
- On an isolated home, normal machine state and session ls can initialize history. Work ls leaves it alone. The held CLI must leave it absent or empty through all three commands.
- A missing file and a database with no schema can both represent new history. Preserve real schema errors on partial databases. A reader must see later initialization on the next open. Only the private stand-in accepts schema writes before query_only is enabled.

## Compress after review

Keep the hold marker, commands, startup ordering and Doctor results unchanged. Use the existing test environment lock for the released installer's inherited flag. Keep private history separate from real read-only attachments and treat only a completely empty schema as new.

## Compress after discovery fix

Keep the CLI and wire checks distinct. The server permits unfinished Session inventory only, which an operation-wide catalog flag cannot express on its own. Keep the installer lock order, pre-bind shell capture and read-only history initialization order. Use C.2.2 for the public name check and link it from the settings checklist.

## Reader checkout after 2b4d0a1ca1

Reuse a private schema only for a confirmed missing history.db. Reopen for an existing but uninitialized file, even at zero bytes. SQLite can initialize the file in place and commit into its WAL. Checking file identity on checkout keeps ordinary writes cheap without an extra SQL probe.

## Built review at 3cbaecc280

Treat the held private Doctor mismatch as a separate diagnostic follow-up. The pending private fixture cannot advance the ledger, the supported cutover selects the account home, and C.2.2 checks the frontier independently. No wire or migration change is required. This launcher exposes `lf page show` for the requested page presentation.

## Compress after reader checkout

Keep the held and normal startup policy unchanged. Use the same device and inode lookup for both files in a pool key. Preserve the distinction between a confirmed missing file and a failed stat, and keep the writer's pre-migration database identity through attachment. Keep the private Doctor follow-up separate.

## Held reader QA

The private Doctor discrepancy reproduces through the documented CLI on a disposable 165-entry ledger. Treat the incorrect success exit as a verification bug in this QA pass. Report the pending migration while held and retain normal private migration on read. Use the launcher's `lf page show` spelling for presentation. No installs, service changes or real store copies.

## Sync onto 3c1def20e6

Keep the CLI hold check above both offline repository repair and Task launch. A held Machine refuses both commands. The Personal replica QA walk uses the ordinary private server.

## CI follow-up on c9f9ace4dd

Apply the identity wait to both publication fixtures that reconnect immediately after restarting mini. Keep generic MachineServer status-only for tests with no Machine registry. Limit explicit Ghostty draws to the two offscreen scrollback tests. Leave the post-change Simulator run to CI while b998f9 uses the laptop. No production changes, longer timeouts or live operations.

## Built review at ff31d976f7

Read the writer checklist’s immediate freeze check as preceding the requested C.2.2 start and restart. The approved supervisor can replace the held instance during that test. Unexpected launches still stop verification. Leave a wording clarification for ship review. Used `lf page show` because this launcher rejects `lf page open`.

## Compress after the CI fixture fixes

Use the writer checklist shell for the held instance, Doctor and inventory checks across the requested restart. Keep the staged digest, protocol, hash baseline and subscription probe in the original shell. The shared Swift wait keeps the five-second deadline and only scrollback tests draw frames. The scoped test build passed without a Simulator run. Stubbed restart checks accepted a new matching instance and rejected the same instance, wrong digest, protocol or socket, missing hold warning, wrong ledger and failed inventory.

## QA of the combined writer checklist

Use a copied debug CLI and disposable private homes. Run the two shell checklists against the private paths, restricting the owner-lock scan to the fixture socket. Skip installation, service registration, live stores and further Simulator use. The Swift diff only changes tests. Use the installed launcher's page show command if page open is unavailable.

## Publication after sync with b104404262

Use the shared-plan upgrade procedure from #2203 before stopping the original pair. The held server refuses plan sync and config declarations. Run the settings source checks after resume. Distinguish unexpected launches after the switch from the requested restart in C.2.2.

## Sync onto 455993f73

Treat `lf server restart` under a hold as a replacement in the same mode. The new instance skips the login-shell and file-access probes and the PR resync worker. Exact release and revision installs pass the hold to the selected candidate's promotion. Main's lazy history creation applies to normal starts too.

## Sync onto 804718aae

Use the planned server fence as the reader-floor report source. Probe live binaries before taking the server install lock, and retain a verification hold through advancement without restarting a prior build. Run the new recovery watcher only on normal starts.

## Sync onto 252b3a047

A settled dev or pinned build can skip the download and still honor an explicit hold. Use the same store path to check the active selection and drain the server before returning success.

## Owned sync onto main

Keep the branch timeout diagnostic and main’s repository-scoped fixture lookup. Run only the terminal-close test that exercises the combined helper, using a disposable Simulator and local Xcode package caches.

## Sync onto 123bd0fe12

The footprint scan reads filesystem metadata only. Include its required report and check during verification while keeping the hold check ahead of it and skipping the existing process, Git and file-access probes.

## Sync onto 125b524c86

Share schema validation by store identity and reuse attachments only while history identity matches. Register the reader-floor shutdown signal before either server mode reads the store. The callback adds no store writes or background workers to a held start.

## Sync conflict verification

Use a disposable iOS 26.2 simulator to match local Xcode and keep the booted simulator untouched. Run only testClosingWhileTheHolderIsStillAttachingClosesTheByteStream, which exercises both the Work fixture rename and the diagnostic waits.

## Sync onto 8cc1ba896a

Use main’s shared XCTest wait with an optional lazy timeout message. Keep the branch’s five-second deadline and offscreen redraws. Run the scrollback position test once on a disposable iOS 26.2 Simulator.
