# LOO-1237 open questions

Raised by `scratch/concept-review.html`; taken headless, flagged for ship-review.

1. **Does a different `HOME` alone make an install private?** Taken: yes, translated into `LF_HOME=$HOME/.lf` at the installer front door. Bends "LF_HOME is the only Machine selector" (`docs/dev/environment.md`) for the installer only.
2. **Older build at the same store frontier.** Taken: installs and prints both builds; release streams behind the installed build keep it. No `--allow-downgrade` (would ship with every release's `install.sh` and be hard to remove).
3. **`--cli-only` on the main Machine with Loopflow.app installed — needs a ruling.** Built as the Task text says (strict: the app is never touched), reversing LOO-723. The review recommends keeping LOO-723 (app stays paired with the CLI, script says so) because strict `--cli-only` leaves Desktop's bundled `lf` on an older build than the CLI and server. Isolated in plan pass 3.
4. **`LF_HOME` set alone without `LF_INSTALL_DIR` or alternate `HOME` (surfaced by `write-docs`).** Both `install.sh:resolve_install_dir` and `published.rs:install_dir` fall back to `$HOME/.local/bin`, which is the real `~/.local/bin/lf` when `HOME` is unchanged. Defaulting `install_dir` to `$LF_HOME/bin` in that case keeps `~/.local/bin/lf` untouched; the alternative is requiring `LF_INSTALL_DIR`.
