Read when the change touches `lf page`, review-page actions or runtime, or a Skill that writes pages.

For Mark mode, run `uv run --with playwright python .lf/qa/review-marks.py` with
Chrome installed. It loads the checkout's runtime and CSS directly.

Build `target/debug/lf`, write fragments under `.lf/scratch/`, serve that folder with
`python3 -I -m http.server <port> --bind 127.0.0.1 --directory .lf/scratch`, and drive them in a browser:
tabs, node clicks, deep links on reload, cross-page links, dark scheme, a narrow window, comment gutters.

For confirmed actions, use a disposable Git repository with an initial commit and
a [private Machine](server.md). Run the debug binary with the same isolated
`HOME` and `LF_HOME` for the server, setup commands and page commands. From the
disposable checkout, run `lf page build review.page.html --base HEAD` and open
the URL from `lf page show review.html --print` in a fresh browser context.
Keep the URL private. Wait for the WebSocket welcome before clicking. Static
HTTP only exercises the offline reply path. Stop the private server by PID.

To run a page-writing Skill for real, use a throwaway `git clone` of the checkout (it has no local `main`)
with a temporary `LF_HOME`, `LF_*` unset, the debug build first on `PATH`, and
`lf -b -a <agent> <skill>`; the empty home has no default agent. The run leaves an
`lf server run` behind with its cwd in that home: stop it by PID.

## Wave Review read on a store copy

`sqlite3 ~/.lf/loopflow.db "VACUUM INTO '$QH/loopflow.db'"`, then run `target/debug/lf work review <wave> --json` with every `LF_*` unset and `LF_HOME=$QH`. Follow `landed_next` with `--after` until it is empty: windows must not repeat a Work. In zsh pipe the JSON with `printf '%s'`, not `echo` (PR bodies hold escapes `echo` expands).
