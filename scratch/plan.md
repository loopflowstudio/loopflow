# LOO-1237: A sandboxed install stays in its sandbox; no build goes behind the store

Nothing is built yet. `scratch/concept-review.html` reviewed the first plan and
this plan follows it: resolve the install target once at each front door, one
store rule, no downgrade engine. Its three questions are taken below (Q1, Q2
recommended; Q3 keeps the Task's text) and listed for ship-review.

## Root cause (confirmed 2026-12-03)

1. **Five locators, no install target.** `release/install.sh` takes its target
   from `$HOME` (`STREAM_CONFIG="$HOME/.lf/config.yaml"`, line 68, ignores
   `LF_HOME`) and from a literal `/Applications` (lines 267-272); the binary
   takes its own from the passwd entry (`installation::account_home()`,
   `getpwuid_r`), used by `installation::root()`, `install.rs:lf_bin_dir()`, the
   store path, the promotion lock and `refresh_after_promotion()` (which strips
   `LF_*` and restarts the real server). `LF_INSTALL_DIR` and
   `LF_APPLICATIONS_DIR` are two more. The 14:39 run: the script believed
   `$HOME`, `v0.16.0` believed the passwd entry, the app path believed neither.
2. **`--cli-only` was overridden** by line 272: an existing
   `/Applications/Loopflow.app` keeps the app in the update (LOO-723's rule), so
   the DMG downloaded and `--app-target /Applications/Loopflow.app` reached the
   candidate. `~/.local/bin/lf` symlinks into the bundle, so the CLI switched too.
3. **Why preview passed and stable refused.** stable = `v0.15.1` (2026-10-30),
   preview = `v0.16.0` (2026-11-15). `v0.15.1` predates #1830 and still read
   `reader_floor`, so it refused (`needs an lf that knows task_session_promotion`).
   #1830 deleted the reader floor and folded "behind" into
   `Compatibility::Current`, so `v0.16.0` called itself `Current { frontier:
   "work_memories" }` while printing `latest_known_migration:
   "account_capacity_revision"` in the same `preflight --json`. The candidate
   judges itself, and an old build can't know what newer builds learned.
4. **No downgrade check anywhere.** Nothing compares candidate to installed build.
5. **Shipped binaries can't be patched.** Any path that executes an old
   release's `install promote`/`recover-switch` in a sandbox reaches the real
   account, so the protection has to sit in the front door, before the candidate runs.

## Outcome

- **Private Home** — `LF_HOME` names a directory other than the account's
  `~/.lf`, or `$HOME` is not the account's home: `install.sh` verifies the
  archive, puts `lf` at `$install_dir/lf`, writes `stream:` into that home's
  `config.yaml` (`${LF_HOME:-$HOME/.lf}`), prints `Run it with
  LF_HOME=<home>/.lf`, and stops. No DMG, no `recover-switch`, no `promote`, no
  `schedule`; the candidate is copied, never executed for promotion. Same for
  `lf install` and `lf install promote` in Rust. `/Applications/Loopflow.app`,
  `~/.local/bin/lf`, `~/.lf`, `~/.lf-machine/install`, launchd/cron and the
  running server are untouched.
- **Main Machine**: today's path, plus: a build behind the store is refused on
  every path; an older build at the same store frontier installs with a line
  naming both builds; a release stream behind the installed build keeps the
  installed build and says so.
- **`--cli-only` / `LF_INSTALL_CLI_ONLY=1`** never downloads or replaces
  `Loopflow.app` (Q3, pending ruling).

## Design

### One install target per front door

- `install.sh`: early in `main()`, after argument parsing and before any
  download, decide `private` once. `account_home` via `id -un` and a validated
  `eval "acct=~$user"` (username allowlist `[A-Za-z0-9._-]`); empty when `id`
  or the passwd entry is missing, so Docker's `HOME=/root` stays main. `private`
  when `LF_HOME` is non-empty and differs from `$acct/.lf`, or `$HOME` differs
  from `$acct`. Compare after `cd -P` normalization (no `readlink -f`). Handle
  `env -i` with `${HOME:-}`. No `LF_INSTALL_DIR` heuristic: it says where the
  entry goes, not which Machine.
- Rust: the `lf install` / `lf install promote` front door turns "`$HOME` is
  not the account's home" into `LF_HOME=$HOME/.lf` for this process, so every
  later question is the existing `store::custom_home_selected()`.
  `published.rs:schedule()` drops its inline "disposable home" copy and asks
  `custom_home_selected()`. `published::install` reads and writes the stream
  under `lf_home_dir()`, not `account_home()/.lf`.
- `install::promote` gets one early return for a private Home: place the CLI at
  `--cli-target` atomically, ignore app arguments, touch no lock, receipt, bin
  store, server, link receiver or skill sync. It refuses nothing.
  `published::install` in a private Home downloads and verifies the CLI tarball
  straight into `directory/lf` and never runs a release's `install.sh`.
  `preflight` is unchanged.

### One store rule

- `loopflow_storage::migration_runner::unknown_applied_tail(conn)` lists
  applied migrations outside `MIGRATIONS`. `install.rs:classify_compatibility`
  returns `Incompatible { reason }` when it is non-empty, so `Current` means
  "at the frontier" again. Ordinary `open_sqlite` stays tolerant so live
  holders and Graphs survive additive upgrades.
- For candidates already shipped, `install.sh` (main path, before
  `recover-switch` and the DMG) runs `"$src" install preflight --json` and
  refuses when it fails, or when `compatibility.kind` is `current` and
  `frontier` differs from `candidate.latest_known_migration`. Two field reads
  in POSIX `awk`; no semver, no JSON parser. An absent store reports
  `ahead_pending` and passes.
- `lf install` on a release stream hands off to that release's own
  `install.sh`, so it compares the stream's tag with its own `package_version`
  before downloading anything; behind → keep the installed build, record the
  stream, print `<stream> <tag> is older than the installed <version>; keeping
  it`. The dev stream promotes through `promote_build`, which runs the new
  `classify_compatibility`.
- Older build at the same frontier (`install.sh --version X` on main): installs
  and prints `replacing <installed> with older <candidate>` read from both
  binaries' `--version`. No `--allow-downgrade`, no `source_committed_at`.
- `lf install` records `stream:` only after the install or the keep succeeds.

## Choices made for review

- **Q1 — `HOME` alone makes an install private (taken: a).** Task item 1 asks
  for it. It bends `docs/dev/environment.md` ("`LF_HOME` … the only Machine
  selector") at the installer's front door only, by translating `HOME` into
  that selector rather than adding a second one. Passed over (b): only
  `LF_HOME` counts, leaving the 14:39 command protected by the store rule alone.
- **Q2 — older build at the same store frontier installs and says so (taken:
  a).** Task item 3 says a downgrade "should not happen silently"; printing
  both builds meets that. Passed over (b) `--allow-downgrade`: a flag on
  `install.sh` ships with every release and `lf install` runs the target
  release's copy, so it becomes a cross-version protocol (adding later is
  easy, removing is not); commit time can't order branch builds; a launchd job
  can't pass a flag.
- **Q3 — `--cli-only` on the main Machine with Loopflow.app installed (kept:
  the Task's text, strict).** Task item 1: "`--cli-only`, LF_INSTALL_DIR and
  an isolated HOME/LF_HOME must keep install.sh and `lf install promote` away
  from /Applications/Loopflow.app". This reverses LOO-723 (an installed app
  stays part of the install). **The concept review recommends keeping LOO-723**:
  the private-Home branch already protects sandboxes, and strict `--cli-only`
  on the main Machine moves CLI + server to a build while Desktop and its
  bundled `lf` stay on the old one — a small version of this incident,
  reachable with a documented flag. Two stated directions collide; it is built
  last and alone (pass 3) so a ruling flips one pass.
- **Q4 — `LF_HOME` set without `LF_INSTALL_DIR` or alternate `HOME` (surfaced
  by `write-docs`).** `install.sh:resolve_install_dir` and
  `published.rs:install_dir` default to `$HOME/.local/bin` when `LF_INSTALL_DIR`
  is unset. Running `LF_HOME=/tmp/exp sh release/install.sh` or
  `LF_HOME=/tmp/exp lf install` with the real `HOME` enters the private-Home
  branch, yet copying `lf` to `$install_dir/lf` would still overwrite the real
  `~/.local/bin/lf`. Should a private-Home install with `LF_INSTALL_DIR` unset
  and `HOME == account_home` default `install_dir` to `$LF_HOME/bin` (keeping
  `~/.local/bin/lf` untouched), or require `LF_INSTALL_DIR`? Also note: the
  private-Home print should use `${LF_HOME:-$HOME/.lf}` verbatim
  (`Run it with LF_HOME=<private-home>`), not append `/.lf` when `LF_HOME` is
  already set.

## Passes

### Pass 1 — `install.sh` private Home, store check, isolated-home test

- `release/install.sh`: `account_home`, `private`, the private branch above,
  `STREAM_CONFIG="${LF_HOME:-${HOME:-}/.lf}/config.yaml"`, the two-field
  preflight check and the older-build line on the main path.
- `python/tests/test_shell_installer.py`: replay the 14:39 command (`HOME` +
  `LF_INSTALL_DIR`, `--channel preview --cli-only`), the 14:47 command (adds
  `LF_HOME`) and the same without `--cli-only`, using stubbed curl/tar and the
  real `id`. Assert `$tmp/bin/lf` placed, stream recorded inside the tmp home,
  `Loopflow.dmg` never requested, the candidate never run with
  `install promote`/`recover-switch`/`install schedule`, and a fixture app dir
  untouched. Main-path tests (stubbed `id` returning the fixture home): a
  candidate printing `current` with `frontier != latest_known_migration` is
  refused before `recover-switch` and the DMG; an absent store installs.
- **Teaches:** whether `id -un` + `~user` resolves reliably under `env -i` on
  macOS and in the Docker smoke image.

### Pass 2 — Rust front door and store rule

- `unknown_applied_tail` (storage) + re-export in
  `loopflow-execution/src/store/migrations.rs`; `classify_compatibility`
  refuses a non-empty tail. Replace #1830's
  `an_older_candidate_selects_a_store_a_newer_build_migrated` with a test that
  promotion refuses a store ahead of the candidate;
  `opening_frontier_tests.rs` and doctor tests keep passing.
- `HOME` → `LF_HOME` translation at the install front door;
  `promote` private-Home early return; `published::install` private path
  (direct tarball, no `install.sh`); `schedule()` and stream config on
  `lf_home_dir()` / `custom_home_selected()`.
- Release-stream tag vs own version before download; `record_stream` after
  success.
- Tests: `install.rs` unit tests; a real-binary test in
  `rust/loopflow/tests/one_machine_tests.rs` running `lf install promote
  --cli-target $tmp/bin/lf --app-target <fixture app>` with `HOME`/`LF_HOME`
  under the temp dir, asserting only `$tmp/bin/lf` changed; `published::tests`
  for the stream-behind keep.

### Pass 3 — `--cli-only` (Q3) and docs

- Strict `--cli-only` per the Task text: line 272 becomes `Darwin && cli_only
  != 1`; `published.rs:app_destination` returns `None` under
  `LF_INSTALL_CLI_ONLY=1`; delete `install.rs:include_installed_app` so
  `promote` changes the app only when a caller passes `--app-target` (both
  front doors already pass it when the app is part of the install). Replace `test_cli_only_keeps_an_existing_app_in_the_update`,
  `cli_only_skips_setup_but_keeps_an_existing_app`,
  `explicit_destination_wins_without_splitting_an_existing_cli_only_install`.
  Custom app destinations (`linked_app`, `LF_APPLICATIONS_DIR`) on ordinary
  updates must survive. If Q3 is ruled (a), this pass shrinks to printing
  "Loopflow.app is part of this install; updating it too" and those tests and `include_installed_app` stay.
- Docs (written ahead of implementation):
  - `docs/getting-started.md`
  - `release/README.md`
  - `docs/dev/machines.md`
  - `docs/dev/environment.md`
  Revisit the `--cli-only` lines in those files if Q3 is ruled to keep LOO-723, and update the default private-Home `bin` path if Q4 settles on `$LF_HOME/bin`.
- Run `lf security-review` (install and release surfaces).

## Review targets

The next concept-review passes when:

1. `env -i PATH=/usr/bin:/bin:/usr/sbin:/sbin HOME=$d/home LF_INSTALL_DIR=$d/bin sh release/install.sh --channel preview --cli-only`, the same with `LF_HOME=$d/home/.lf`, and the same without `--cli-only` each place only `$d/bin/lf` and `$d/home/.lf/config.yaml`, never request `Loopflow.dmg` and never execute the candidate's `install promote`/`recover-switch`/`install schedule` — shown by `uv run pytest python/tests/test_shell_installer.py`.
2. The private/main decision is made once per front door (one `private` in `install.sh`; `custom_home_selected()` in Rust), with no `is_disposable_home`, no second predicate and no `LF_INSTALL_DIR` heuristic; `schedule()` has no inline copy.
3. A candidate whose `preflight --json` says `current` with `frontier != latest_known_migration` is refused by `install.sh` before `recover-switch` or the DMG; a new build's `classify_compatibility` returns `Incompatible` on a store with an unknown applied tail.
4. No `--allow-downgrade` and no `source_committed_at` exist; an older same-frontier install prints both builds; `lf install` on a stream behind the installed build keeps it and says so.
5. Docker smoke (`HOME=/root`, no passwd mismatch) still takes the main path.

## Deferred findings

- **`Behind` variant instead of reusing `Incompatible`** (concept review: drop).
  Truer name, but a new variant breaks older readers of the preview JSON and
  nothing a person sees differs beyond the reason text.
- **Runtime `lf` honoring `HOME`** so a sandboxed binary run with only `HOME`
  set doesn't forward to the installed CLI. Reverses the stated `LF_HOME`-only
  principle; the private branch prints the `LF_HOME` to use instead.
- **`LF_INSTALL_DIR=/tmp/x` alone in the real home** is the main Machine with a
  moved entry; the store rule bounds the damage. No heuristic.
- **Store exists, no `lf` installed**: only the candidate's own check and the
  script's two-field check run. Acceptable.

## Done when

- The three replayed commands in review target 1 leave the real app, `~/.local/bin/lf`, `~/.lf`, `~/.lf-machine/install`, launchd/cron and the server untouched.
- `lf install promote` / `lf install` with an isolated `HOME` or `LF_HOME` place only the CLI in the given directory.
- A build behind the store is refused on every path, including a downloaded `v0.16.0`.
- A downgrade never happens silently: same-frontier older builds print both builds; behind-store builds are refused.
- Tests cover the isolated `install.sh` run with the real app target untouched, the real-binary private `promote`, and store-behind refusal; `lf security-review` passes.
