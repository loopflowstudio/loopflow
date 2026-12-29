# Assumptions & passed-over options (headless)

Nothing here is irreversible; each can change before or after shipping.

1. **Schedule on bare-host `lf machine add`:** `install_bare` runs `lf install schedule` as its own SSH command after promotion and warns on failure, matching `release/install.sh`. Passed over: a `schedule` toggle inside the shared `PROMOTE` script (touches three callers, needs stderr `warning:` parsing); skipping scheduling (no 1-minute `lf machine cleanup` on the new host).
2. **Server startup:** stays lazy; first `lf server connect` starts it. Passed over: `lf install server` during add (fails on Macs awaiting Login Items approval).
3. **Non-interactive `MissingLf` hint:** unchanged; it still names the `curl …/latest/…` installer. Options are in `plan.md` → Deferred findings.
4. **Bare-host destination is fixed:** `$HOME/.local/bin/lf`, and on a Mac `${LF_APPLICATIONS_DIR:-/Applications}/Loopflow.app`. Passed over (concept review): mirroring `install.sh`'s `LF_INSTALL_DIR`, `LF_INSTALL_CLI_ONLY`, and private-Home detection in the probe. The candidate's `install promote` still decides private vs main Home.
5. **Real promotion is tested on Linux CI only**, per `AGENTS.md`. On a Mac the confirmed-install path is covered by unit tests with a stub candidate plus a failed-probe CLI test. Passed over: running the real `CARGO_BIN_EXE_lf install promote` under a temporary `HOME` in `machine_commands.rs`.

6. The Mac has an executable /opt/homebrew/bin/lf. Isolate simulated SSH by stripping host-wide tool paths in the fixture. Run the bare probe shell body with a controlled PATH in unit tests. Keep the rental's unprobed HOME expansion in promotion_script.

7. Keep the verified Machine ID with the install destination. Return the observed version separately for the update decision. Rentals still expand HOME remotely without an extra probe.
