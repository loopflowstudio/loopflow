# Plan: Follow in-place Claude session copies and skip wakes on org mismatch

LOO-1248 (`bb55d1`). QA with real Claude 2.1.336 (2026-12-04) passed the follow and found `.claude.json` `oauthAccount` reads the profile rather than the active stored login. The active organization comes from `claudeAiOauth.organizationUuid` in Claude's credential store (macOS Keychain `Claude Code-credentials[-<hash>]` / `<claude_dir>/.credentials.json`). Claude 2.1.337 adds a remembered move that keeps the original ID. Auto stays off until QA confirms the real login check, both move paths, and `ship-review` completes.

## Done when

- A Claude hook (`UserPromptSubmit`, `PostToolUse`, `PostToolUseFailure`, `PreCompact`, `Stop`) naming a conversation that the Session's own live Claude process record (`<claude_dir>/sessions/<agent_pid>.json`) names as its `sessionId` moves `agent_sessions.provider_thread`, transition history and the `provider-session:` resume reference to it. The server-recorded path follows on every listed hook; the bare/offline hook path follows on every listed hook except `Stop`, which stays a no-op offline for every harness. Subagent and child-process callbacks naming a foreign `session_id` still fail with `InvalidAuthority`.
- `lf server` sends no `<cross-session-message>` wake, and claims no steer, for an idle Claude conversation whose owning organization differs from the active Claude login's. Wakes are unchanged when either side is unknown or Claude remembers approval of the unrestricted login-to-login move. An approval for a different pair or a restricted owner does not release the wake.
- `lf steer` receipts and `lf session steers` say why such a steer waits, instead of "is set to wake".
- Tests cover both, as listed under each pass.

## Review targets

The 2026-12-05 review of `b28af03580` (`scratch/concept-review.html`) met all Pass 6 targets and found that lf and Claude read different owner lines. Pass 7 must make true:

- `conversation_owner` (`rust/loopflow-execution/src/harness/claude.rs:1404`) reads the **latest** `session-owner` entry within a bounded tail of the transcript (64 KiB), matching Claude 2.1.337's `"session-owner":"last-wins"`. A transcript whose first owner line lacks `via` but whose latest is an unrestricted `via: login` owner wakes when the exact move is approved. A transcript with no owner line in the first eight lines but one near the end yields a known owner. Replaces `the_claude_organization_is_read_from_the_bounded_transcript_header`; the head constants and the 2.9 MB exception go.
- The `unreachable!` text in `observe::claude_account_config` (`observe.rs:1249`) says it returns approvals, not "the profile and approvals".
- `docs/subscriptions.md` says "account", not "organizations", in "After you switch Claude organizations", matching the receipt, `docs/sessions.md` and Claude's prompt.

## Facts this rests on

Measured on this Machine (2026-12-04, concept review and earlier probes):

- 42 open interactive Claude Sessions with a live `sessions/<pid>.json`; 11 of them name a different conversation than the Session selects; 9 of those 11 carry the selected ID in `formerNames`. 264 "this Session selects" refusals in `~/.lf/logs/lf.log`. So `formerNames` is not required for the follow.
- Stored `agent_pid` equals the pid in the Session's inbox key name in 38 of 38 Sessions.
- `formerNames` is an array of objects (`{"name","until","sessionId"}`). `startedAt` (ms) keeps the original process start across in-place copies, within `START_SLACK` of `agent_os_started_at`.
- 12,956 transcripts carry `session-owner` entries; every one has exactly one account, one organization and one conversation ID. 4,959 have none (older Claude, subagents).
- **Claude trusts the latest owner line (review, 2026-12-05).** Claude re-stamps `session-owner` as the transcript grows (median six per transcript); 2.1.337's bundled reader lists `"session-owner":"last-wins"`. `via` appears from about 2.1.333. Of 30 live conversations, 6 have a `via`-less first line (held forever after "Don't ask again" under a head read) and 3 have no owner in the top eight lines. In all 2,669 transcripts touched in four days, the latest owner line sits within 36,200 bytes of the end (median 13,616), including the 2.9 MB outlier. `loopflow-harness/src/transcript/live.rs` has a bounded tail reader to borrow from.
- With `CLAUDE_CONFIG_DIR` unset, `$HOME/.claude/.claude.json` can exist without `oauthAccount`; `$HOME/.claude.json` holds `oauthAccount.organizationUuid`. Hence the `_config_path` rule.
- **`oauthAccount` is not the login (QA, 2026-12-04).** `session-owner` carries the stored credential's `claudeAiOauth.organizationUuid` (Keychain item `Claude Code-credentials`, `-<sha256(config dir)[:8]>` suffix under `CLAUDE_CONFIG_DIR`; `<config dir>/.credentials.json` where there is no Keychain). `claude auth status --json` reports it as `storedLoginOrganizationUuid` beside `orgId` (the profile). On this Machine the two are different accounts: the Keychain holds one login and `.claude.json` keeps the other's profile, and every conversation started today is owned by the Keychain org. `claude auth status` takes ~8 s (network), too slow for a wake.
- **A wake during Claude's account prompt is kept (QA).** A resumed other-account conversation shows "This session belongs to another account" at once; a wake sent then shows as "Message from @Loopflow" and is answered after "Copy to … and continue". The refusal quoted above was seen for a conversation already idle at its prompt.
- Claude's own refusal: "This session belongs to another account, so nothing was sent. Send a message to choose which account to use." The server has already marked the steer delivered by then; the inbox gives no acknowledgement.
- `wake.rs` already gives up when Claude has moved on and expects the conversation's own boundary to record the move; the boundary refuses it because only `SessionStart` selects. The follow closes exactly that gap.

## Design

**Account check (Pass 2).** A conversation belongs to one organization for its whole life; a copy to another account is a new conversation in the same process.

- `conversation_owner` reads the latest `session-owner` entry in the last 64 KiB (Pass 7; the first eight lines / 16 KiB before). It extracts the owner account and organization, sign-in method, and whether restrictions are present.
- Read the current OAuth identity from the credential store associated with the inbox directory. On macOS Claude reads the default or hashed Keychain item first and uses the file store when no item is readable. Elsewhere it reads `.credentials.json`. Only the account and organization reach `observe`. A stored login without an organization is unknown even when `oauthAccount` has one.
- Compare organizations case-insensitively. For an unrestricted owner with `via: login`, an exact true entry in `approvedAccountMoves` for the owner-to-active identity pair allows the wake on the original ID. Read only approvals through the existing Claude config-path resolver. Wake scans read the login once for a Claude home per reading, and served reads use the observation interval so a Keychain update does not depend on a file change.
- `wake.rs`: after `record.session_id == thread` and before connecting or claiming, a mismatch logs at debug and returns `Ok(None)`.
- `rust/loopflow-execution/src/engine/steer.rs`: `Delivery::AccountMismatch` for `Reach::Inbox(Inbox::Claude(key))` through the same predicate. `sentence` and `waiting` are existing plain strings; no wire or Swift change.

**Absent and error states.** Missing/stale/dead process record → no follow; boundary refuses as today. Missing OAuth credentials, a stored login without an organization, missing transcript or no owner in the tail → no mismatch; wake as today. A held wake is not a `start_failure` and not a warning.

## Choices made for review

- **Wait for the person; no automatic carry.** When news arrives for a conversation on the other account, it waits until someone opens it and sends a message; a Task running on its own stops there until visited. Passed over: lf copying the conversation to the new login itself, which needs a way to make Claude's copy without a person answering its account prompt (none observed). Would be its own Task. (Review question 1, recommended option.)
- **Receipt wording:** `is on another Claude account and reads this when you send it a message` (summary `on another Claude account`). Passed over: `belongs to another Claude account; waiting for its next turn or a login switch`, whose second way out (switching back) is rarely wanted by someone who just switched, and which doesn't match Claude's own instruction "Send a message to choose which account to use." (Review question 2.)
- **No offline Stop follow** (Pass 4). "Done when" narrowed: offline, only prompt, tool and compact hooks follow a copy. Passed over: keeping ~20 lines so a Stop can follow while the server is down, a case that needs server down + login switch + the copy's first hook being a Stop. The server path still follows on Stop.
- **Compare `organizationUuid` only.** Claude 2.1.336's bundled code (read, not run) compares the owner as an account + organization pair, organization case-insensitively. Two logins inside one organization are therefore a mismatch for Claude but not for lf: woken and refused as before this branch. A personal and a work account are two organizations, so the served use is covered. Comparing the pair is about ten lines if same-organization switching turns out to be real.
- **Don't require `formerNames`.** 2 of 11 detached Sessions lack the entry.
- **Don't record the account on the Session.** Needs a column and migration for a value Claude already keeps; account tables are leaving (LOO-928).
- **Transition source `"in-place"`.** lf's word beside Claude's `startup`/`resume`/`clear`/`compact`.

## Passes

Pass 1 committed in `652b985b3`. Server and offline hooks follow a confirmed copy through selection, transition history, and resume. The wake path shares the typed process record. All 36 focused checks passed.

Pass 2 committed in `ee5c8a9c8`. The inbox wake and both receipts use the same organization check. All 69 focused checks passed, including the held steer, its delivery to the copy, and wakes with matching or unknown organizations. Architecture checks passed.

Pass 3 committed in `b0ec0c82c`. Receipts and wakes share inbox-based login lookup, and the transcript reader is named `conversation_org`. The override regression, wake, boundary and context checks passed (54 passed, 1 live Claude fixture ignored).

Pass 4 committed in `db983fd68` and `9b0ff3e19`. Stop recording stays with the server, and legacy config selection uses the existing byte observation. All four focused suites passed (55 passed, 1 live fixture ignored). The first wake run exposed a nonblocking inbox read and an `LF_HOME` restoration race in the fixtures. The context filter ran directly from the boundary suite's binary to avoid recompiling it.

Pass 5 committed in `00f22c9cdb`. Reads the stored identity and honors exact, unrestricted remembered moves. All 12 focused behavior and documented-command checks passed. Real Claude 2.1.337 QA remains.

Pass 6 committed in `b28af03580`. Removed the profile fallback, renamed the refusal check, and isolated the Keychain test so it cannot clobber sibling tests' PATH. All four Acceptance filters passed (56 tests, 1 live fixture ignored). The new regression failed against the old profile fallback before the fix.

**Pass 7 (next): read the owner Claude reads.** Switch `conversation_owner` to the latest owner line in a 64 KiB tail, fix the `unreachable!` text and the `docs/subscriptions.md` wording, then run the four Acceptance filters. Teaches whether any test fixture depended on head-only reading. After it, real Claude 2.1.337 QA and `ship-review`.

### Acceptance

```bash
cargo test -p loopflow-execution --lib harness::claude::
cargo test -p loopflow --lib server::boundary::
cargo test -p loopflow --lib server::wake::
cargo test -p loopflow --lib lf::commands::context::
```

In real QA, follow `.lf/qa/held-sessions.md#a-conversation-from-another-claude-account` for the held receipt and copy, and for the remembered approval. The stand-ins write the process record before the hook, so QA still checks when Claude writes it.

On real Claude 2.1.337, check the hashed Keychain service under a custom `CLAUDE_CONFIG_DIR` and that the server finds `security` on its PATH. Verify "Don't ask again" wakes other idle conversations for the same account pair. Check what owner entry an approved in-place continue appends; after Pass 7 lf reads whatever Claude last wrote, so this is observation, not a risk.

For QA builds in this shallow checkout, set `LOOPFLOW_MIGRATION_ORDER=$PWD/target/loo-1248-migration-order.txt`. The list contains all 52 slugs at the checkout base, using the packaged order followed by first-parent additions.

## Deferred findings

- **Read Claude's answer instead of only predicting it** (2026-12-05 review, finding 3; separate outcome). The wake stamps a steer delivered when bytes reach the inbox socket. In three days of transcripts on this Machine: 588 lf wakes, 39 Claude refusals (`isApiErrorMessage`, "This session belongs to another account, so nothing was sent"), 15 directly after lf's message. A refusal entry after the wake would return the steer to pending. Takes: one probe of which hook (if any) follows a refused wake, a pending-again store transition for a delivered steer, and a mark so the next scan doesn't resend before a hook. Covers every case the predictor reads as unknown and every rule Claude adds later (it changed between 2.1.336 and 2.1.337). Headless choice for review question 1: **(b) file it as its own Task, keep the predictor as the net's front**; passed over (c) deleting the predictor, which loses the immediate "why" in receipts and rests on the unprobed hook question. `ship-review` files the Task.
- **Mirror cost** (review notes C, D, E): one `security` spawn per wake attempt and receipt, cached ~1 s; `~/.claude.json` (~934 KB, rewritten often) reparsed for approvals; ~20 lines reproducing Claude's Keychain account name; `$HOME/.claude` compared by path, so a symlinked home misses the default service and wakes as before. Each runs only for a mismatched idle conversation. No change.
- **Account vs organization** (note A): unchanged, see Choices made for review.

- **`ProviderSessionProcess` beside `ConversationCandidate`** (finding 4): two shapes over the same columns. Reusing the candidate read would put wake conditions on hook authority. No change.

- **Merge the event→`NativeBoundary` mappings** in `boundary.rs` and `context.rs` (today `Turn` vs `Activate` for an ordinary hook). Changes behavior for OpenCode and Pi; needs per-harness tests. Separate Task.
- **Sessions that stopped while detached** resume their old conversation and Claude asks again; the process record is gone, so the copy's ID is unrecoverable. No fix.
- **Claude before 2.1.318** keeps no process record; a mismatched hook is refused as today.
- **Held conversations are listed nowhere but receipts** (separate outcome, weaker since 2.1.337). One "Don't ask again" ends holding for a whole account pair, so a list serves only the stretch before that click or someone who always copies. Headless choice for review question 2: **(a) no Task now**; worth one only if holding still shows up after a week on 2.1.337.
- **Ambiguous Keychain service** (review note E): an inbox directory cannot distinguish a default home from an explicit override naming the same path. Pass 5 uses the standard default service for that path and the hashed service for an ordinary custom directory.
- **`follow_process` on every non-start hook** (note C): one keyed row read, no write lock. "Follow only when the boundary would refuse" needs a retry at both callers. Left as is.
- **Pi half of the server's follow guard** (note D) is redundant with `follow_process`'s Claude check. Harmless.
- **Detached Session receipt** (review note C): the receipt checks the conversation the Session still selects; for a Session whose process already moved to a copy it says "on another Claude account" about the old one. The advice (send a message) still fixes it. Waking the copy from the process record is excluded.
- **Session ends right after one offline Stop** after a switch (given up by Pass 4): it resumes the old conversation and Claude asks again, as for Sessions that stopped while detached.

## Exclusions

No change to Claude's account-copy UX or login switching. No proactive `provider_thread` move from `wake.rs`. No migration, no wire DTO change.

## Docs written

- `docs/sessions.md` — `Steer and wake idle conversations` (`lf steer` account-mismatch receipt example and Claude login-switch behavior)
- `docs/subscriptions.md` — `Homes and conversation history` (effect of switching Claude logins on open Claude conversations)
- 2026-12-05 realign (review finding 2): both pages now say that choosing "Don't ask again" at Claude's account prompt once wakes every other idle conversation from that account.

## Sync onto main

- Resolved the owned merge at `b27f2b964d` onto `3ba7c6859a`. The focused post-sync test `server::wake::tests::an_idle_claude_conversation_on_another_account_waits_for_its_copy` passed. No push from the resolver.
- For the next QA build in this shallow checkout, use `target/loo-1248-sync-migration-order.txt` if present. It adds main's `unify_work_tree` after the prior list.
- In the relocated QA probe, read the latest provider transition with `lf session card <id> --json` (`.session.transition`). The old guide's `lf session show` is not a command.
