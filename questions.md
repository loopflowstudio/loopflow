# Reversible choices recorded during headless kickoff

1. **`lf machine update <label>` takes one required Machine name** (matching `rename`, `remove`, `end`, `forward`) rather than an optional/variadic list, so running `lf machine update` with no arguments never updates all Machines unexpectedly.
2. **Same-OS/arch CLI-only local fallback:** if the driving Machine is a local or >14-day-old dev build whose `Packages (main)` CI artifact is absent and the remote is CLI-only on the same OS/arch, `lf machine update` streams `current_exe()` and lets remote `install promote` enforce store/migration safety. macOS remotes with `Loopflow.app` always require a signed `Loopflow.dmg` from a GitHub Release or CI run (no unsigned `.app` streaming).
3. **`lf install --version` / `--revision` leaves `~/.lf/config.yaml`'s `stream` unchanged** so pinning one build does not silently switch scheduled updates.
4. **Protocol window lowered by one minor step (`MIN_REVISION = 17`, `REVISION = 18`) in both Rust and Swift** (required by `ServerProtocolTests.theMirrorSpeaksTheDescribedRevision`), without adding `#[serde(default)]` or rev-15/16 compatibility shims.
