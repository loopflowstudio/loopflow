# Area 3 — Security & multi-Machine boundaries (Step 5E, HEAD 4b3d2384a5, revision 35)

Read-only static audit. Nothing was built, run, or queried; no live store was opened.
Every file:line below was read at HEAD. Pass 1 of the loop; the "Gaps" section names
what a second pass would cover.

Trust model as the code implements it (needed to read the findings):

- Local socket: `~/.lf/<private dir>/machine.sock`, mode 0600, accept checks
  `peer_cred().uid() == geteuid()`. Same-uid is full authority (`LocalAuthority`).
- SSH peer: `ssh … lf server connect` is a byte pipe into that same socket
  (`server/connect.rs:10-38`). "Peer" is a self-declared `hello.client.kind == "machine"`.
  SSH login as the user *is* the credential; `sender`, `selection.profile.origin`,
  and `secrets` are unauthenticated assertions by a party that already has a shell.
  A peer that omits the `machine` kind gets plain local authority. The peer rules
  are routing hygiene, not a security boundary.
- Mobile: HTTPS on tailnet addresses only; the credential is Tailscale `whois`
  (same user ID, untagged, different node). No per-device pairing secret exists.
- Page: loopback HTTP, 256-bit per-page token in the path, `Host`/`Origin` exact match.

## Findings

### [P1] `lf` still writes the committed `.lf/config.yaml` through three product paths
- Claim: the rewrite promises `.lf/config.yaml` is "strictly read-only to `lf`"
  (master-plan.md:63, :138). Desktop "Shared repository settings" (`config.edit`
  with `destination.kind = "shared_repo"`), Desktop "Move to Shared Repository…"
  (`config.promote`), and Linear `connect` each rewrite that file; the last also
  commits it. A released `lf` and the branch build both read this file, so an edit
  made by the new build lands in Git for the old one.
- Evidence:
  - Guard exists only on the plain CLI path: `engine/config.rs:431-434`
    `ensure!(!destination.is_shared() || !edit.is_write(), ".lf/config.yaml is read-only to lf…")`,
    and its own doc comment admits the hole: `engine/config.rs:421-422` "without the
    legacy Desktop checked-edit path that can still edit a shared file".
  - `engine/config.rs:34-43` `checked_edit` → `destination.resolve()` → `validate_edit`
    → `edit::Setting::…apply`; no `is_shared` check. `config/files/edit.rs:247-252`
    `apply` calls `super::update(&self.destination.path, …)`; `config/files.rs:231-233`
    resolves `SharedRepository` to `repository.join(".lf/config.yaml")`.
  - Served: `lf/commands/write.rs:732` `config.edit` → `checked_edit`; catalog row
    `write("config.edit")` is `Callers::CLIENT` (`server/catalog.rs:279`), so Desktop,
    Mobile over Tailscale, and the local socket all reach it.
  - `engine/config/promotion.rs:15-19` `broader(PersonalRepository) = SharedRepository`;
    `promotion.rs:402` `operation.install(&patches, …)`. Desktop offers it:
    `swift/LoopflowMac/Views/ScopedSettingRow.swift:124`, scope enum
    `swift/LoopflowMac/Services/ConfigurationScope.swift:8`.
  - `ops/linear.rs:1457-1496` `write_repository_linear_config` writes
    `repo.join(".lf/config.yaml")` ("The committed file takes no lock file beside it"),
    and `ops/linear.rs:630-633` commits it via `commit_authored(repo, [".lf/config.yaml"])`.
  - The pinning test covers only CLI spellings: `tests/config_tests.rs:20-86`
    (`task create`, `config set --local/--global`, `memory add`, `steer`, and refusal
    of `config set/unset --shared`). No served `config.edit`/`config.promote`, no tracker connect.
- Status: VERIFIED-BY-READING for `config.edit` and Linear connect (full path to the
  write). `config.promote`: verified the receiving destination and the install call;
  did not read `Move::install` line by line.
- Smallest check: extend `git_config_stays_byte_unchanged_across_mutating_cli` with one
  served request `{"kind":"config.edit","destination":{"kind":"shared_repo","repo":<repo>},"key":"agent","expected":[…],"change":{"kind":"set","value":"codex"}}`
  and assert the file bytes are unchanged; today it should fail.
- Tension to decide rather than patch: `ops/linear.rs:1456` says it writes "in the
  released layout" on purpose. Either the guarantee is "never rewritten except tracker
  connect", or connect must stop writing. The plan text allows neither exception.

### [P1] The cutover's "audited import of `~/.lf/config.yaml`" has no implementation at HEAD
- Claim: subplan-cutover.md:11 requires, on both Machines, an import with an
  "idempotent source manifest, per-key conflict report, zero secret transfer". No code,
  script, doc, or release note in the tree carries a source manifest, a
  `config-migration-backups` directory, or an import of personal global keys into
  `work_settings`. The step would be run by hand with nothing to make it idempotent.
- Evidence: `grep -rl "source manifest|source_manifest|conflict report|audited import|config-migration-backups"`
  over `rust scripts docs release` returns nothing. The only cutover machinery is the
  older DB→file export, `config/migrate.rs` (journal `settings-cutover.json`), bound to
  the `settings_authority` migration (`migration_runner.rs:896`), which moves settings
  *out of* SQLite into `~/.lf/config.yaml` and `.lf/config.local.yaml` — the opposite
  direction. Global keys reach `work_settings` only lazily through
  `engine/config.rs:438-` `global_declaration` on the next `lf config set --global`.
- What that older cutover does and does not give (for whoever reuses it):
  idempotent by content (`migrate.rs:454-477`: same `source` → re-apply or no-op;
  changed inputs → bail keeping the journal); `apply_edit` refuses a file that is
  neither `before` nor `after` (`migrate.rs:383-397`); conflicts are reported **per file,
  not per key** (`migrate.rs:478-515`, message lists paths only); `settings-cutover.json`
  stores whole before/after documents of `~/.lf/config.yaml` and is written by
  `atomic_write` with no explicit mode — whatever secrets-by-reference or `forward.env`
  names live in that file are copied into the journal.
- Status: VERIFIED-BY-READING that nothing by those names exists; INFERRED that no
  differently named import exists (searched `config/`, `engine/config.rs`,
  `sqlite/work_records.rs` for import/seed/adopt functions; none).
- Smallest check: ask the rehearsal owner which command performs step 11's import. If
  the answer is "none", the cutover plan needs the step removed or the tool written.

### [P2] Mobile admission is "any untagged device of the same Tailscale user": a process on mini-heart gets an unsandboxed shell on the laptop
- Claim: with mobile access enabled on Machine A, any process on any other same-user
  tailnet node (mini-heart, including a sandboxed agent with network access there) can
  open `wss://A.ts.net:<port>/v1/machine`, be welcomed as an ordinary client, and run
  every `Callers::CLIENT` operation: `workspace.shell.start` + attach ticket (a shell as
  the user), `workspace.file.save`, `config.edit`, `flow.run`, `run.answer`. It also
  drives A's SSH forwarding with A's forwarded secrets, because a mobile connection is
  `Origin::Local`.
- Evidence: `server/mobile/tailscale.rs:124-143` `permits_peer` checks only user ID,
  untagged, and `node != owner.node`; "Network identity belongs to the device, not its
  local OS accounts". `server/remote.rs:336-341` handshake needs only `permitted`, no
  `Origin`, no query. `remote.rs:367-369` → `service::session(…, None, admission, None, …)`.
  `service.rs:1201-1208`: any non-`machine` client is `Origin::Local { peers, … }`;
  `service.rs:2320-2331` forwards its writes through `peers.save`. There is no pairing
  code, device allowlist, or per-device token anywhere under `server/mobile*` or
  `machine/mobile.rs` (`Configuration` is `enabled`, `endpoint`, `owner` only).
- Status: VERIFIED-BY-READING for admission and authority. INFERRED that an agent
  sandbox on mini-heart permits outbound tailnet TCP.
- Smallest check: with mobile enabled on the laptop, from mini-heart run a WebSocket
  client against the laptop endpoint, send `hello`, then `{"kind":"server.status"}`; a
  `welcome` proves it. Decide whether the mobile listener should admit only nodes whose
  StableID was approved at setup (the QR scan is the natural moment).

### [P2] A forwarded unpinned `run.answer` is not owner-checked on arrival, and its carrier can be re-forwarded over SSH
- Claim: `lf run <step>` (CLI) always sends `machine: null`. Machine A forwards it to
  the Machine A believes owns the Work. B checks only that the Task is in the sender's
  repository, then starts a detached `lf run --generation=G --work=W -- <step>`. That
  process goes through ordinary CLI routing; if B's replica says W runs elsewhere, it
  SSHes onward. This breaks "a peer never forwards an incoming operation"
  (`server/README.md` "Operation catalog & authority") and drops `answered_from`.
  With two Machines and split ownership views the result is A→B→A and a "reconcile
  its planning/location" error, not a loop.
- Evidence:
  - Origin: `lf/commands/graph.rs:545-548` `Write::RunAnswer { work_id: work, machine: None, … }.run()`.
  - Forward: `write.rs:857-873` (`pin = None` → `remote_task(work)` → `save(&peer, Some(sender), self)`;
    the write is sent unchanged, so still unpinned).
  - Arrival: `write.rs:129-131, 147-149` require work and `require_peer_task`;
    `write.rs:165-170` runs the ownership check only `if let Some(expected) = machine`.
  - Carrier: `write.rs:1226-1246` `launch::start_with(&directory, ["run","--json","--generation=…","--work=…","--",step], [(LF_ANSWERED_FROM, from)])`.
  - Re-route: `bin/lf.rs:2526` `work_route::dispatch` runs before `TaskCommand::Reply`
    (`lf.rs:1095`); `work_route.rs:744-762` forwards when `route.machine_id != local`
    unless `LF_EXPECTED_MACHINE_ID` is set, and a server-spawned carrier does not have it.
  - Attribution: `LF_ANSWERED_FROM` is passed only to the local carrier; the SSH hop
    does not carry it, and the far side answers via `Write::RunAnswer.run()` →
    `execute(None)` → `from = ""` (`write.rs:1241`), recorded as the person on that Machine.
- Status: INFERRED. Traced statically end to end, but not: whether `run_target::resolve`
  or `launch_task` drops the Work for a `Reply` before `forward()` (I read
  `work_route.rs:553-601`; `Reply` falls to the default arm returning `cli.task`), and
  whether the server process can inherit `LF_EXPECTED_MACHINE_ID` when started by
  `ensure()` from an SSH `lf server connect` on a private `LF_HOME`.
- Two explanations kept alive: (a) the hop happens as described; (b) `answer_target`
  (`write.rs:1183-1196`) fails first with `not_found` because B holds no such checkpoint
  and the CLI sent a generation — it does not: `Err` + `Some(generation)` passes through
  "for the carrier to refuse" (`write.rs:1192-1195`). The separating check is the test below.
- Smallest check: a `write.rs` test beside `pinned_reply` (line 1716): store where the
  Task's execution route names a third Machine, call
  `Write::RunAnswer{work_id: Some(w), machine: None, …}.run_here(&sender, …)` and assert
  a `conflict`/`moved` refusal before any launch. Fix shape: `run_here` requires
  `machine` for `OnPinnedWork`, and the forwarder fills it with the destination it chose
  (as `run_admission` already does at `write.rs:990`).

### [P2] Same class, untraced: other peer-side writes that start a detached carrier
- Claim: `run.admit` with `machine: null` from a peer (`write.rs:121-128` checks the pin
  only when present), `run.continue`, and `work.auto` on arrival start `lf` carriers too.
  If those carriers also pass `work_route::dispatch`, a peer can re-forward them, now
  with the sender's secrets in the environment of the first hop only.
- Evidence: `write.rs:121-128, 132-149, 174-177`; forwarders pin `run.admit`
  (`write.rs:990`) but nothing forces a peer to.
- Status: INFERRED by resemblance; `task::admit`, `ops::run::continue_` not read.
- Smallest check: grep the carriers `task::admit` and `run::continue` start, and confirm
  each either sets `LF_EXPECTED_MACHINE_ID` or checks local ownership before launching.

### [P3] Settings cutover reports conflicts per file and journals whole documents
- Claim/Evidence: see the second P1's "what it does give" paragraph
  (`config/migrate.rs:478-515` conflict list is paths; `:517-526` journal holds full
  before/after text; no chmod on the journal, unlike `protect_private_file` for
  `.lf/config.local.yaml` at `:393-395`).
- Status: VERIFIED-BY-READING.
- Smallest check: `stat -f %Lp ~/.lf/settings-cutover.json` on a rehearsal home.

### [P3] Token ciphertext is not bound to its row; key sits beside the database
- Claim: `encrypt_token` uses AES-256-GCM with a random 96-bit nonce and no associated
  data (`loopflow-storage/src/token_crypto.rs:29-45`), so a ciphertext can be moved
  between `provider_tokens` rows by anyone who can write the DB. The key file is
  `~/.lf/provider-token.key` (`store/token_key.rs:121-123`), created 0600 through
  `NamedTempFile` + `persist_noclobber` (`:49-64`). Same-user threat only.
- Status: VERIFIED-BY-READING. Not cutover-relevant.
- Smallest check: none needed; record as accepted.

## Verified sound

Each line: invariant — where enforced — test that pins it.

1. Every request is admitted by its catalog row before dispatch; there is one check
   site — `service.rs:1195-1212` (`start.spec()` → `admit`), `service.rs:910-946` — 
   `a_restricted_operation_is_refused_outside_its_callers` (`service.rs:3630`),
   `restricted_operations_name_their_callers` (`catalog.rs:411`),
   `operations_and_catalog_rows_are_in_bijection` (`schema.rs:933`). Uploaded
   (ticketed) requests re-enter the same loop (`service.rs:1048-1054`, `:2006-2014`) —
   `uploaded_peer_reads_keep_the_issuing_connections_authority_and_repository` (`:3859`).
   Measurement wrappers take the wrapped row (`wire.rs:35-41`).
2. `server.diagnostics`, `page.url`, `server.mobile.*`, `session.boundary`,
   `session.status`, `plan.sync` run only with `LocalAuthority` and a non-peer origin —
   `service.rs:914-930`; Tailscale and page carriers pass `None`
   (`remote.rs:368`, `loopback.rs:356-365`) — same tests as (1).
3. A network or page client cannot send peer frames or claim to be a Machine —
   `service.rs:1188-1194` — `a_network_client_cannot_claim_to_be_a_peer_machine`
   (`remote.rs:985`), `only_owner_identity_reaches_shared_operations_on_one_connection`
   (`remote.rs:853`).
4. Peer frames need the context their operation declares; reads never carry a sender;
   plain frames never carry `sender`/`select` — `service.rs:931-945`, `wire.rs` (execution)
   `deny_unknown_fields` on `ClientMessage` (`machine/wire.rs:43`) —
   `peer_frames_require_the_context_of_the_wrapped_operation` (`service.rs:3732`),
   `peer_reads_and_watches_carry_only_repository_scope` (`server/wire.rs:182`),
   `plain_frames_never_name_a_sender_or_selection` (`:212`), `reads_never_require_a_sender` (`catalog.rs:396`).
5. The server's own handling of a peer operation never forwards: `Origin::Peer` carries
   no pool (`service.rs:898-907`), writes go to `run_here`/`run_resident`
   (`service.rs:2332-2338`), reads to `read_here_until` (`:2687-2688`),
   `place_server_operation` returns `Here` when `peers` is `None` (`:2573-2581`) —
   `machine_connections_execute_target_reads_here` (`service.rs:5171`). (The exception is
   the detached-carrier path in the P2 above, which is outside the server.)
6. `run.answer` attribution: no client can put `answered_from`/`answered_by` on the wire;
   a pinned reply is refused with `conflict`/`moved` when the owner differs; a forwarded
   reply must name Work — `write.rs:289-301` (`deny_unknown_fields` + flatten),
   `:129-131`, `:165-170`, `work_route.rs:165-196` —
   `checkpoint_reply_requires_work_and_takes_attribution_from_the_transport`
   (`server/wire.rs:138`), `pinned_reply` block (`write.rs:1716`). `LF_ANSWERED_FROM` is
   always set explicitly, empty for local (`write.rs:1241-1246`), so an inherited value
   cannot leak in.
7. `machines.state` is local-only and each peer is asked only `machine.state` —
   `service.rs:935`, `machines.rs:66-76`. A peer's Welcome identity must match the
   registered `MachineId`; mismatch is `unreachable`, never cached —
   `machines.rs:104-113` (`wrong_machine`).
8. Remote read failure never becomes a default on the Rust side: `resolve`
   (`machines.rs:99-113`) yields `Live`, held `Cached`, or `Unreachable{reason}`; a
   watch with no answer yet reports `unreachable("Connecting…")` (`machines.rs:231`);
   routed reads propagate the error (`read.rs:788-819`). No `unwrap_or_default` on a
   remote result in `server/{machines,peers,connect,remote}.rs` or
   `machine/{client,task}.rs` (grep; the three hits in `ops/machine_state.rs:51,64,135`
   are local map removals). Swift decodes the three-way union without a fallback
   (`swift/Loopflow/Models/Contract/SystemContract.swift:31-76`) and
   `WorkTreeProjection.status(for:)` counts only live reports (`:258-262`), so the
   Stopped/Idle filters (`:395-400`) cannot match an unreachable Machine's Work.
9. Mobile listener binds only addresses Tailscale reports, re-verifies owner and DNS
   every 5 s and stops on mismatch, refuses any request carrying `Origin` or a query —
   `remote.rs:225-247, 249-254, 272-275, 336-341` —
   `admission_requires_a_different_user_owned_device_of_the_saved_owner`
   (`tailscale.rs:295`). Same-host connections need `~/.lf/mobile-same-device`.
10. Tickets are single-use, bound to the issuing admission (node + user for Mobile),
    expire by wall clock; a foreign attempt burns a terminal ticket; page connections
    cannot redeem or request one — `ticket.rs:175-198`, `service.rs:754-757`,
    `loopback.rs:356-357` — `ticket_endpoint_bridges_one_terminal_and_any_foreign_attempt_spends_it`
    (`remote.rs:1141`), `an_unknown_ticket_is_refused_before_any_bridge` (`service.rs:4865`).
11. Loopback pages: GET only; `Host` must equal `127.0.0.1:<port>` (DNS rebinding);
    WebSocket `Origin` must equal `http://127.0.0.1:<port>`; token compared in constant
    time against every grant; one canonical file per grant, re-hashed on every serve;
    `O_NOFOLLOW`; CSP `connect-src 'self'`, `frame-ancestors 'none'`, `no-store`,
    `no-referrer`; tokens in memory only, 256 max, gone on restart; a page session may
    send only non-peer `request` frames its own stamp declares, limited to
    `work.create(run:false)`, `work.update`, `memory.*` in its directory, and an
    immediate steer to its one target, all confined to the page's repository —
    `loopback.rs:247-270, 277-286, 369-408`, `service.rs:1170-1185`,
    `page_grant.rs:71-116, 181-215` —
    `loopback_serves_html_with_security_headers_and_enforces_websocket_admission`
    (`loopback.rs:625`), `a_page_is_granted_nothing_it_did_not_stamp_or_may_not_stamp`
    (`page_grant.rs:228`).
12. SSH: `-a -x -T`, `BatchMode=yes`, `StrictHostKeyChecking=yes` on every call
    (`machine_route.rs:14-45`). `-A` only for interactive `lf <machine> …` when
    `forward.agent` in `~/.lf/config.yaml` names that Machine (`lf.rs:1466`,
    `commands/ssh.rs:31-50`); agent-forwarding masters live in a separate 0700 control
    directory keyed by `SSH_AUTH_SOCK`, so a non-agent call cannot reuse one
    (`machine_route.rs:57-95`). Server peer pool, credentials, forward, and rental calls
    pass `false`.
13. Secrets in a `peer_request` never reach `Debug` or `lf.log`; write telemetry keeps
    setting values and authored text out — `machine/wire.rs:183-200`, `service.rs:2894-` —
    `a_request_another_machine_sent_carries_its_secrets_and_never_prints_them`
    (`server/wire.rs:164`), `a_machine_request_writes_its_secrets_nowhere_in_lf_log`
    (`service.rs:3808`), `telemetry_keeps_authored_text_out_of_the_log` (`:3557`).
14. Revision gate fails closed both ways: `REVISION = MIN_REVISION = 35`
    (`machine/wire.rs:23-29`); client 34 → `incompatible`/update client; client with
    `min_revision` 36 → `incompatible`/update server; revision-1 length framing is
    answered in its own framing — `service.rs:784-808, 854-872` —
    `no_common_revision_names_the_side_to_update_then_closes` (`service.rs:4397`),
    `revision_one_frame_gets_a_revision_one_refusal` (`:4429`).
15. Unknown properties and absent required-nullable keys are `invalid`: every operation
    arm's schema has `additionalProperties: false` (`schema.rs:939`); `Read`, `Write`,
    `ServerOperation`, `ClientMessage`, `Hello`, `Sender`, `Selection`, `RunAdmitRequest`,
    `CheckpointReplyRequest`, `FlowSelector`, `SteerTarget`, `SessionBoundary`,
    `Destination` all derive `deny_unknown_fields`; routing keys use
    `Option::deserialize` — `target_routing_requires_explicit_nullable_keys`
    (`server/wire.rs:67`), `shared_client_fixtures_decode_and_round_trip_without_defaults` (`:237`).
    A non-null `idempotency_key` on a `Replay::Body`/`Never` row is refused before
    dispatch (`service.rs:1196-1200`).
16. Local socket: 0600 after bind inside a private directory, stale path removed first,
    uid check on every accept — `service.rs:361-364, 654-666`.

## Gaps

1. Swift decoders and views were sampled, not swept. Not established: what a Work row
   shows when its owning Machine is `unreachable` on first read and Desktop holds no
   earlier state (`MachineReport.init`, `MachineReport.swift:45-50`, leaves `state` nil,
   so the Work gets no report at all — `WorkTreeProjection.swift:198-199` `continue`).
   It cannot match Stopped/Idle, but whether the row reads as "unreachable" or simply
   blank needs the outliner (`WorkOutlinerView.swift:159`) and Mobile
   (`MobileTaskList.swift:187`, `RemoteMobileClient.swift:149`) read end to end, plus a
   `??` sweep of `swift/Loopflow/Models/Contract/*`. Also unread: a Machine with a blank
   route is dropped from the roster entirely (`machines.rs:40-41`), so Work it owns has
   no Machine reading of any kind.
2. `peer_subscribe` lifecycle in `subscriptions.rs` (1,823 lines) and `peers.rs` pooled
   reuse were not read; I verified admission and scope only.
3. `plan.apply`/`plan.changes`/`plan.replica` bodies (`plan_sync.rs`) — what a peer can
   write into the plan — belong to the Hub-serialization audit; not read here.
4. `task::admit` and `ops::run::checkpoint` were not read, so "a checkpoint can only be
   answered on the Machine holding its row" rests on the `(run_step_id, generation)`
   CAS described in the README, not on my trace.
5. `session.boundary` takes a caller-named `delivery` path that the server loads and
   rewrites (`boundary.rs:71-81`). It is local-socket only, so same-uid; noted, not chased.
6. Nested argument structs beyond those listed in (15) were not individually checked
   for `deny_unknown_fields`; the schema test asserts it only at the arm level.
7. Linux paths (`linux.rs`, systemd socket, `/var/run/tailscale`) not read.
8. Nothing here was executed; every "test pins it" is by reading the test, not running it.

## Open questions

1. Is Linear `connect` writing and committing `.lf/config.yaml` an accepted exception to
   read-only, or a leftover?
2. Should Mobile admit every same-user tailnet node, or only nodes approved at setup?
3. Who performs subplan-cutover step 11's audited import, and with what?
