# LOO-1237 open questions

Raised by `scratch/concept-review.html`; taken headless, flagged for ship-review.

1. **Does a different `HOME` alone make an install private?** Taken: yes, translated into `LF_HOME=$HOME/.lf` at the installer front door. Bends "LF_HOME is the only Machine selector" (`docs/dev/environment.md`) for the installer only.
2. **Older build at the same store frontier.** Taken: installs and prints `replacing A with B` (no ordering in awk); release streams not newer than the installed build keep it. No `--allow-downgrade` (would ship with every release's `install.sh` and be hard to remove).
3. **`--cli-only` on the main Machine with Loopflow.app installed.** Taken (concept review Q1, option a): keep LOO-723's pairing, print `Loopflow.app is part of this install; updating it too`, correct the three strict doc passages. Collides with Task item 1's wording; for ship-review. Passed over (b): strict with a recorded CLI-only Machine setting; still can't bind shipped releases.
4. **`LF_HOME` set alone.** The shell installer defaults to `$LF_HOME/bin` when the account's usual `HOME` is set and `LF_INSTALL_DIR` is absent. An alternate `HOME` defaults to its own `.local/bin`. Apply the same defaults at the Rust front door.
5. **Different builds with the same package version.** The shell prints both build labels without claiming an order. This covers a release replacing a dev build stamped with the same package version.
6. **Dev build vs a stream at the release it was cut after** (`0.16.0+rev` running `lf install --preview` at v0.16.0). Taken: keep the dev build, record the stream, print one line. Passed over: install the release and go back some commits.
7. **Which CLI does the release stream compare?** Taken: the main Machine's installed CLI, with the target entry as fallback. For a private Home use its target entry so an empty Home can fetch a release from a newer invoking build. A keep records the requested stream without scheduling an update at a target it did not install.
8. **Which installer does `curl loopflow.studio/install.sh` serve?** Concept review Q2 recommends the newest release's script, as its own Task. Deferred in the plan; not decided here.
9. **Runtime `lf` with only an alternate `HOME`** (concept review Q3). Taken: (a) the installer alone treats `HOME` as private and prints the `LF_HOME` to use; runtime `lf` still forwards to the installed CLI, so `lf task create` in a HOME-only sandbox reaches the real plan. Passed over (b): `HOME` selects a private Home everywhere, reversing "LF_HOME is the only Machine selector"; its own outcome if wanted.

10. **Private installs with no stream flag.** Follow the recorded stream, defaulting to stable. Only an explicit selection writes the setting, as on the main Machine.
