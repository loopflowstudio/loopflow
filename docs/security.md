---
layout: default
title: Security
---

# Security

Run trusted work directly on your laptop:

```bash
lf implement
```

Put unattended or untrusted work behind an OS boundary you control:

```bash
lf --machine build-vm implement
```

`lf --machine <machine>` runs inside an existing remote environment (SSH host, container,
or VM). That OS user, filesystem, network, and credential boundary determines
what the agent can reach.

## Choose the execution boundary first

Loopflow runs coding agents and subprocesses with the authority of the OS user
running `lf`. A Git worktree isolates branches, not security: interactive
Claude and Codex worktree sessions also get write access to the main repo's
`.git` metadata so Git commands work.

Four separate controls answer four different questions:

1. **Execution boundary:** which files, processes, and networks the OS permits.
2. **Action policy:** which vendor tools run automatically or ask first.
3. **Identity:** which accounts and external systems the process tree can use.
4. **Flow checkpoints** let you review a finished step before the Flow continues.

Only the first is general containment. Review steps and approval workflows make
work legible; they do not contain hostile code, skills, hooks, or MCP servers.

## Effective action policy

Agents act without asking permission by default: Claude, Codex, OpenCode and
Antigravity skip every prompt, and Pi uses its own unsandboxed tools.
`yolo: false` brings back the vendor's own config and prompts in conversations
you attend. Unattended runs (`lf -b`, Task steps, auto, commit and PR text)
never ask, whatever `yolo` says. Either way the agent can reach anything the OS
user can; the execution boundary above is the only containment. See
[Configuration](config.md#permissions-yolo-and-worktree-access).

## macOS file access (TCC)

**Full Disk Access is optional.** With it off, macOS asks separately for
Desktop, Documents, and Downloads on first access. Enabling it for Loopflow
also lets agent commands read protected data such as Mail, Messages, and
Safari history. See [how to restore access to one folder](troubleshooting.md#macos-file-access).

The installed app starts each holder with its own process responsibility.
macOS attributes its agents to **Loopflow** whether Desktop, `launchd`, or
the CLI started the server. That attribution survives a server restart.
A standalone build can inherit the launching terminal’s permissions.

```text
$ lf machine doctor --json | jq .file_access
{
  "subject": {
    "kind": "app",
    "name": "Loopflow",
    "bundle_path": "/Applications/Loopflow.app"
  },
  "full_disk": "not_granted",
  "sentence": "macOS asks before agents open Desktop, Documents, or Downloads, and lists them as Loopflow. Full Disk Access is off.",
  "warning": false,
  "settings_url": "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_AllFiles"
}
```

Like **Settings → Machines**, `lf machine doctor` asks the server for
`LF_HOME` to probe a new holder. Even a standalone CLI or a command over SSH
reports the server’s attribution. If no server is listening, doctor probes
locally. If the server rejects the request or fails to answer within five
seconds, `subject.kind` and `full_disk` are `unknown`. The `file-access`
warning includes the cause.

The probe opens the account’s TCC database read-only and closes it without
reading records or triggering folder prompts. `subject` identifies the
responsible app or binary. `full_disk` reports the grant. Doctor and Settings
warn if the subject is a bare binary or either result is unknown. Only app
readings include a System Settings link. Off macOS, `file_access` is `null`.

## Credentials over SSH

```bash
lf machine add mini
lf set --global forward.env '[CLAUDE_CODE_OAUTH_TOKEN]'
lf machine auth login codex mini
lf machine auth login github mini
lf machine auth login linear mini
lf --machine mini -a codex implement
```

- **Native logins:** Codex signs in on the destination through its own
  device login, run there over SSH with no terminal; only the approval page
  opens here ([Sign in on any Machine](subscriptions.md#sign-in-on-any-machine)).
  The login, and every refresh of it, stays on the destination. Claude reaches
  the destination as the `claude setup-token` you keep in Doppler and name in
  `forward.env`: it travels on SSH stdin with each launch, is set for that run
  only, and is never written there. Anyone who can read that launch's
  environment on the destination can use the token until it expires; trust the
  destination OS user with it. Loopflow does not choose a login, store a Claude
  or Codex token or refresh one. A Machine with no login is refused before
  launch with what fixes it. Only variables and home files named in personal
  `forward` settings are sent. Existing destination files are retained.
- **Service transfer and peer identity:** OpenSSH verifies the host key and
  Loopflow checks the saved Machine identity before transfer. The same check
  runs at the handshake of every SSH peer connection (reads, writes, Run
  admissions, terminal bridges), refusing missing or mismatched identities
  without dispatching work. Credential bytes travel through SSH stdin, never in
  command arguments or logs, and land with owner-only
  permissions (`0600`). Loopflow encrypts SQLite service tokens with AES-256-GCM.
  On macOS and Linux the key lives in `~/.lf/provider-token.key` (mode `0600`).
  `LF_HOME` changes the directory and `LF_PROVIDER_TOKEN_KEY_PATH` selects an
  explicit file. Anyone with both the database and the key can decrypt the
  tokens, including processes running as the Machine's OS user over SSH.
  After a macOS upgrade from `v0.16.1`, Loopflow can recover the login Keychain
  item `loopflow.provider-token-key` for the default home when no explicit key
  path is set. If encrypted credentials remain and the key file is missing,
  Loopflow reads the item and saves the recovered key to the file.
- **SSH agent forwarding:** SSH agent forwarding remains opt-in with
  `forward.agent`, which lists the saved Machines `lf --machine` reaches with this Machine's agent forwarded.

## Local client server

The local Loopflow server listens on a private Unix socket accessible only to
your OS user, plus a loopback-only HTTP/WebSocket listener (`127.0.0.1`) for
[browser review pages](surfaces.md#review-pages). Anyone admitted to the Unix
socket or a held terminal acts with your OS user's local Machine authority;
loopback browser pages receive a per-page scoped capability instead.

- **Loopback admission:** each `lf page show` mints a per-page 32-byte random
  token in memory (capped at 256 active grants per server lifetime, never
  written to disk or printed by `lf server status`, and cleared on server
  restart). Every request checks `Host: 127.0.0.1:<port>` (preventing DNS
  rebinding) and looks up the token in constant time. WebSocket upgrades and
  uploads also require `Origin: http://127.0.0.1:<port>`. Failed admission
  returns an empty `404` without CORS headers.
- **Page isolation.** Open only trusted pages with `lf page show`. Anyone with
  the URL can use the grant until eviction or server restart. Pages connect
  only to their own origin. The server blocks framing and form submissions
  and sends `Referrer-Policy: no-referrer` and `Cache-Control: no-store`.
  - `GET /<token>/f/<path>` serves the original document and the PNG/JPEG
    captures listed in its `#lf-page` stamp under `.lf/scratch/`. The server
    checks canonical paths, opens with `O_NOFOLLOW`, and verifies SHA-256 on
    each read. Changed files and unstamped siblings return `404`.
  - `POST /<token>/attachments` requires a steer grant and a document inside a
    Git checkout (derived by the server from the served file's canonical path on
    disk, never from `#lf-page`). The server checks PNG/JPEG content types and
    file signatures, limits uploads to 20 MiB each and 64 saves per grant, and
    creates new files exclusively under `<checkout>/.lf/scratch/attachments/`
    with symlink checks. Page scripts can exercise this grant directly.
  - The WebSocket at `/<token>/machine` permits only the stamped dock steer
    target and declared `data-lf` operations (`work.create` without `run`,
    `work.update`, `steer.send`, `memory.*`) confined to that checkout's
    repository. Other requests, including reads, subscriptions, and WebSocket
    upload tickets, return `invalid`. For unstamped HTML or files outside a Git
    checkout, the token grants access only to the document itself.
- **Native review.** Inline Chat cards render only the stamp's `controls` as
  plain text. Full pages in Desktop and Mobile load their supplied HTML once on
  `about:blank` (with no `file:` origin), block network requests, and require
  native confirmation for `data-lf` operations. Links in any frame follow
  [Loopflow's link policy](surfaces.md#links-in-chat-and-terminal-panes).
  Only same-document anchors in the main frame and inline frames
  (`about:blank` or `about:srcdoc`) can load in place. Desktop and Mobile
  silently cancel script redirects, `<meta>` refreshes, reloads, form submissions,
  and attempts to load files or remote pages in frames. The bridge verifies
  stamped scratch paths and SHA-256 before returning capture bytes. When
  retaining pages at merge or checkout removal, Loopflow reads only regular
  files listed in `#lf-page` under `.lf/scratch/` with `O_NOFOLLOW`, verifies
  PNG/JPEG headers and SHA-256 before inlining them as `data:` URIs within the
  8 MiB per-page (64 MiB per-Work) limit, and opens landed pages with no
  bridge. Marked PNGs stay in memory until Chat saves them as Session
  attachments on send.
- **Local-socket and peer-only operations:** minting a page URL (`page.url`),
  reading runtime counters (`server.diagnostics`), managing phone access
  (`server.mobile.*`), and triggering local sync or Session hooks (`plan.sync`,
  `tracker.sync`, `session.boundary`, `session.status`) are permitted only over
  the local Unix socket. Hub replication
  (`plan.{apply,changes,tracker,watch,replica}`, `repo.checkout`) requires an
  SSH peer. `rental.*` requires a local or peer connection. Requests outside
  their permitted carriers return `invalid`.
- **Peer frames** require a `machine` client over SSH with local socket
  authority. `peer_read` and `peer_subscribe` accept only a repository ID as
  context. Their schemas reject `sender`, `selection`, and `secrets`.
  Only writes can use `peer_request`. Loopflow forwards `forward.env` secrets
  for `run.admit`, `run.continue`, and `work.auto` with `auto: true`. A peer's
  plain `request` or `subscribe` can run only resident operations.
- **Checkpoint replies:** `addressee` controls routing and Ready notifications
  rather than locking who may advance a checkpoint. `run.answer` accepts an
  optional `session_id` on any carrier and records it in `answered_by` as
  provenance only (never as proof of authority), while `answered_from` names
  the Machine that received the reply (carried over SSH when forwarded).
- **Remote access:** do not expose the Unix socket or loopback port over a
  network proxy; use `lf server mobile` (Tailscale) for authenticated phone
  access. See [Connect clients](server.md).

## Stored and transmitted data

- Prompts, context, and tool output go to your configured model provider (and
  to GitHub, Linear, Asana, or MCP servers when invoked).
- Local captures under `$LF_HOME/runs/` are owner-only (`0700` directories,
  `0600` files) and never uploaded to Linear, GitHub, or other Machines.
- Turn snapshots stay local under `refs/lf/turns/<session_id>/<seq>` and are
  never pushed. They capture tracked files and untracked files Git does
  not ignore, including files under `.lf/`. Loopflow uses `.git/info/exclude`
  for local state such as `.lf/scratch/`, `.lf/prompts/`, `.lf/journal/`,
  `.lf/tmp/`, and `.lf/config.local.yaml`. Keep manually created local files
  ignored too. Snapshots leave the working tree and index untouched.
  Loopflow retains up to 64 snapshots per Session for up to 14 days.
- `loopflow://` file links (`?path=<repo-relative>&line=<n>`) are
  validated in Rust (rejecting `..`, absolute paths, control characters, and
  `line=0`) and resolved inside the target checkout on the owning Machine.
- Loopflow skips [untrusted local settings files](config.md#untrusted-local-settings-files)
  for all keys in local and standalone launches, Machine placement, and remote
  profiles. It refuses edits when Git tracks `.lf/config.local.yaml`, tracking
  cannot be verified, or the file or its `.lf` directory is a symlink.
- Recursive Markdown under `.lf/scratch/` enters descendant agent prompts
  automatically. Task moves, Session transfers, and rentals carry untracked notes
  directly. `lf worktree prune` snapshots untracked regular files under
  `.lf/scratch/` locally to `refs/lf/pruned-scratch/<branch>` without requiring
  `scratch.backup`; those refs never leave the Machine (never pushed, fetched,
  or synced over the hub) and are deleted by `lf worktree rm <branch>`, Task
  abandonment, and completed Task retirement. The personal `scratch.backup`
  setting lets `lf` branch pushes publish untracked notes to
  `refs/lf/scratch/<branch>` on `origin`.
  Shared repository settings, untrusted `.lf/config.local.yaml` files, and
  forwarded launch profiles cannot enable this Machine's backup.
  Anyone who can read the repository can fetch those refs. Public repositories
  make the refs available to everyone. Remotes or mirrors can cache history
  after Loopflow deletes the ref when the checkout retires. Any clone can
  restore a backup into an empty `.lf/scratch/`. Loopflow writes regular files
  only, skips symlinks and submodules, rejects traversal and `.git` paths, and
  leaves tracked files untouched. Backup and restore preserve file bytes,
  including line endings. Keep secrets and private notes out of `.lf/scratch/`.
- [Work memory](work.md#memory) enters descendant agent prompts automatically
  and travels only through a configured hub (never Git refs, Linear, or Asana)
  on both trackerless and Linear/Asana repositories. Earlier text can remain on
  the hub and peer Machines, and retiring an entry stops future inclusion
  without erasing history. Keep secrets out of memory.
- [Modal rentals](ops.md#ssh-machines-pools-and-on-demand-rentals) in the same
  account share a writable compiler cache. Loopflow keeps credentials, checkouts,
  and SSH keys off the Volume. Untrusted code can still replace a cached artifact
  that a later rental links, potentially exposing that rental's secrets.
  Clear the cache with `modal volume delete loopflow-build-cache`.
