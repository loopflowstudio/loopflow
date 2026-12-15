A normal server start can restart Runs, end Sessions, deliver queued tracker actions and exchange Hub data before anyone checks the migration. A verification hold keeps those workers off across restarts until `lf server resume`.

## How it works

- `lf install --hold` and `lf install promote --hold` drain the old server and write `verification-hold` beside the store before migration. A failure after that point leaves the marker in place. The shell installer accepts `--hold` or `LF_INSTALL_HOLD=1` and passes the flag to the candidate.
- For an installed build, `lf server hold` replaces a running server and leaves a stopped server stopped. A held server admits local verification reads and diagnostics. It rejects writes, subscriptions, peer requests and plan sync. Registered peers appear unreachable.
- A held server can report `ready`. Check the `verification-hold` warning in `lf machine doctor` and the subscription refusal. Doctor fails on a pending migration while held.
- Readers attach existing history read-only. When history is missing or empty they build a private schema before enabling query-only access. Pool keys include file identity so readers see history appear, change in place or get replaced without rebuilding the schema on idle reads.

## Verification

On disposable fixtures, 13 focused storage tests passed, including the regression from 37 SQL statements back to one on idle checkout and after ordinary writes. Three served-read tests, CLI discovery, offline repository repair, four stubbed installer checks, formatting, repository rules and architecture checks passed.

A synthetic replay from migration 158 to 166 passed two held starts with unchanged hashes. Doctor refused the incomplete ledger at 165. A separate walk covered 84 concurrent reads with missing, empty and populated history, then verified that resume started a new instance and admitted a write.

## Cutover limits

Follow [C.2.2](docs/dev/cutover-verification.md) with the exact staged candidate. Older binaries and direct SQLite writers ignore the marker. Keep them stopped and require both Machines to pass the writer and store checks before approval to resume. The first resume ends the paired rollback window.

Private installs reject `--hold`. The [disposable QA walk](.lf/qa/server.md) uses `lf server hold` and starts the copied binary directly. No live install, promotion or real-size migrated store rehearsal was performed for this review.

## Model changes

- Tables: 134 → 134
- Columns: 1198 → 1198
- Storage `pub fn`s (non-test): 1260 → 1263
- SQL call sites outside `loopflow-storage`: 55 in 15 files → 55 in 15 files
- No `-- leaving:` marks and no migration file in this diff.
