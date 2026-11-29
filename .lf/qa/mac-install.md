Read when the change touches how `lf install` places, retires or cleans up `Loopflow.app` bundles on macOS.

# What a branch `lf install` touches

A branch `lf install` cannot be sandboxed by `HOME` or `LF_HOME`. Install
authority follows the OS account (`installation::account_home`, `getpwuid`):
the receipt lives in `~/.lf-machine/install`, the lock in `~/.lf/promotion.lock`,
and `in_applications_folder` registers with Launch Services for `/Applications`
and the account's `~/Applications`. Running it switches this Machine's real
install and `/Applications/Loopflow.app`, which needs a yes from the person.
`lf install` on the published stream runs the *installed* release's
`install promote`, so it never runs branch code unless the branch build is the
candidate.

# Real bundles without the live install

Convergence on the real signed app, with a real `lf` process, stays inside `/tmp`:

```bash
Q=/tmp/lf-qa-install; S=$Q/Applications/.Loopflow.app.noindex
mkdir -p $S/superseded.switch-live $S/superseded.switch-idle $Q/lfhome
cp -cR /Applications/Loopflow.app $Q/Applications/Loopflow.app      # APFS clone, instant
cp -cR /Applications/Loopflow.app/Contents $S/superseded.switch-live/Contents   # pre-#2022 flat slot
env -u LF_... HOME=$Q/home LF_HOME=$Q/lfhome $S/superseded.switch-live/Contents/MacOS/lf server run &
```

Drive `converge_release_app` through a temporary `#[ignore]` test in
`app_process_tests` that reads the target from an env var; run the test binary
with `--ignored --exact lf::commands::install::app_process_tests::<name>`, then
delete the test. Outside `/Applications` nothing is registered, so
`lsregister` output (`-10814`) is not reachable this way.

Read the result with `lsof -p <pid> | awk '$4=="txt"'` (where the running text
lives now; `ps` keeps the launch spelling) and Foundation's display name, which
is what permission prompts use:

```bash
osascript -l JavaScript -e "ObjC.import('Foundation'); \$.NSFileManager.defaultManager.displayNameAtPath('<bundle>').js"
```

`mdls` answers nothing inside `.noindex`. `/tmp` resolves to `/private/tmp`,
which is how a symlinked target spelling once let convergence delete a bundle
under a live process. Stop the `lf server run` by its PID.
