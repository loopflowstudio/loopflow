A normal server start can restart Runs, end Sessions, send queued tracker actions and exchange Hub data before anyone checks the migration. A verification hold keeps those workers off across restarts until `lf server resume`.

## How to verify a store

1. Follow [C.2.2](https://github.com/loopflowstudio/loopflow/blob/ec3ab42137b1df34359809be8389e3dd64ad2648/docs/dev/cutover-verification.md) on both Machines. Finish shared plan uploads on the original builds, stop old writers, record the day-of counts and verify both rollback bundles.
2. Promote the exact staged candidate with `install promote --hold`. The installer drains the server and writes `verification-hold` beside the store before migration. If advancement fails, the marker stays in place. Keep Desktop closed.
3. If the server is down, run `lf install server` under the hold. A held server can report `ready`. Match the staged build and protocol, check the Doctor warning and use the subscription probe to confirm refusal without writing.
4. Check both stores across a requested restart. Require the [writer checks](https://github.com/loopflowstudio/loopflow/blob/ec3ab42137b1df34359809be8389e3dd64ad2648/docs/dev/cutover-writers.md) and verification checks on both Machines before approval. The first resume ends the paired rollback window.

Older binaries and direct SQLite writers ignore the marker. Keep them stopped. The released `lf install` cannot pin the reviewed candidate.

## Commands and storage

- On supporting builds, `lf install --hold` requests a held stream update. The shell installer accepts `--hold` or `LF_INSTALL_HOLD=1`. Private installs reject the flag.
- `lf server hold` replaces a running server and leaves a stopped server stopped. A held server accepts local verification reads and diagnostics. It refuses writes, subscriptions, plan sync and peer requests. Registered peers appear unreachable.
- `lf machine doctor` warns about the hold and fails on a pending migration. A held start alone does not prove the ledger is current.
- Readers attach existing history read-only. Missing or empty history gets a private schema before query-only access. Readers pick up subsequent initialization, replacement and removal without rebuilding the schema on idle reads.

## Verification

On the synced branch, both Hub publication tests, CLI discovery, three served-read tests, four stubbed installer checks, formatting, architecture and repository rules passed. The synthetic 158 → 166 replay rejected the incomplete ledger at 165 and preserved the database hash across two held starts at 166.

Earlier disposable checks covered 84 concurrent reads and a normal resume that admitted a write. The reader regression returned from 37 SQL statements to one on idle checkout.

The Hub fixtures now wait for peer identity before syncing. The two offscreen iOS scrollback tests draw frames and wait for the fitted grid within the existing deadline. The revised tests compiled locally. Simulator execution is left to CI.

No live installation, promotion or real-size migrated store rehearsal was performed for this review.

## Model changes

| Measure | main | PR |
|---|---:|---:|
| Tables | 134 | 134 |
| Columns | 1198 | 1198 |
| Storage `pub fn`s outside tests | 1271 | 1274 |
| SQL calls outside storage | 55 in 15 files | 55 in 15 files |

No new migrations or `-- leaving:` marks.
