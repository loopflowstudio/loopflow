Read when the change touches `lf page build`, review-page tags or runtime, or a Skill that writes pages.

Build `target/debug/lf`, write fragments under `.lf/scratch/`, serve that folder with
`python3 -I -m http.server <port> --bind 127.0.0.1 --directory .lf/scratch`, and drive them in a browser:
tabs, node clicks, deep links on reload, cross-page links, dark scheme, a narrow window, comment gutters.

To run a page-writing Skill for real, use a throwaway `git clone` of the checkout (it has no local `main`)
with a temporary `LF_HOME`, `LF_*` unset, the debug build first on `PATH`, and
`lf -b -a <agent> <skill>`; the empty home has no default agent. The run leaves an
`lf server run` behind with its cwd in that home: stop it by PID.
