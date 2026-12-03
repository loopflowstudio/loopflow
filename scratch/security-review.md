# LOO-1237 installer security review

Reviewed pass 2 (`ab0e642ed`) through `e2052cbb03` against the Task base and the
local `v0.16.0` tag. The tagged source includes a test at
`rust/loopflow/src/lf/commands/install.rs:771` that expects `Current` and
`Promote` when a newer build has migrated the store. That historical verdict
is the input to the remaining paths below.

## Findings

1. **Main-Machine release installs can bypass the store check.**
   `rust/loopflow/src/lf/commands/install/published.rs:181` either promotes the
   installed executable after `is_current` accepts its verdict, or runs the
   verified script from the requested release. The `v0.16.0` script at
   `release/install.sh:255` goes from recovery and app selection to promotion
   without checking the preflight frontier. The version comparison at
   `published.rs:115` is an update policy. It allows an equal release for
   repair and a newer release for upgrade. Neither case establishes store
   compatibility when the installed version label lags the applied migrations.
   Enforce the candidate's store compatibility in the current install code
   before authorizing a legacy promotion or repair.
2. **Recovery can reactivate a pre-fix candidate.** `install.rs:2556` reads
   the retained candidate's `Promote` verdict as proof of an exact store.
   `install.rs:2394` can also delegate directly to the receipt-pinned binary,
   whose v0.16.0 recovery uses that same verdict. The receipt and digest
   establish which bytes to run. Once store advance has started, recovery
   must establish that those bytes can still serve the store before it
   delegates activation or commits a selection. Keep the abort path for
   receipts whose store advance never started.
3. **Legacy rollback can repoint the CLI to a build behind the store.**
   `install.rs:3141` verifies the retained file's content address and then reads
   its verdict through `BinaryPreflight` at `install.rs:1555`, which drops
   the compatibility frontier. `validate_rollback_verdict` accepts `Promote`
   and `activate_rollback` replaces the link. Receipt-managed installs already
   reject this legacy command. Use the same current-frontier requirement for
   legacy rollback and the retained published fallback at `install.rs:2202`.
4. **The proposed strict `--cli-only` changes miss released installers.**
   `published.rs:699` passes `LF_INSTALL_CLI_ONLY=1` to the tagged installer
   when there is no app destination. The v0.16.0 installer at
   `release/install.sh:263` still downloads the DMG if an app exists. Its
   binary also fills in an installed app when passed a CLI-only promotion
   (`v0.16.0:rust/loopflow/src/lf/commands/install.rs:2918`). Editing the
   current flag check and removing the current implicit app cannot enforce
   the strict behavior for this release. Settle the main-Machine policy
   before changing the flag or publishing its docs.

## Safeguards and checks

- The current shell installer verifies the CLI archive before placement and
  reaches neither app discovery nor candidate promotion on the private path.
  Rust's private path stages the CLI beside its destination before renaming
  it, with install receipt handling and scheduling confined to main installs.
- The current shell main path rejects the historical `Current` frontier
  mismatch before requesting the DMG. New candidates also reject an unknown
  applied migration tail. Keep both checks while tagged installers can run
  old candidates.
- Add isolated fixtures that present the legacy preflight shape with a
  `Current` frontier beyond the candidate's registry. Assert refusal before a
  release installer runs, before a recovery owner takes over an advancing
  switch, and before a rollback replaces the public link. Cover an exact
  frontier and a recovery that only clears an unstarted switch.
- This pass traced the tagged source and call sites. Pass 2 reported 37 shell
  and 13 focused Rust checks passing. Docker smoke remains with CI.
