# Questions

- LOO-1128: assumed "Dev Apps" means a development-provenance `/Applications/Loopflow.app`
  (bundle id `com.loopflow.mac.dev`) parked flat before #2022, not `~/Applications/Loopflow Dev.app`.
  If the prompt came from a nested slot or from Loopflow Dev itself, the plan's cause is wrong:
  a screenshot of the prompt settles it (concept review Q1: permission prompt, System Settings
  list, or a session started after Nov 22).
- The two flat holders (pids 2409, 12922) were left as they are. Renaming by hand would fix
  today's prompts before the change ships.
- An interrupted promotion can leave a complete `promote.*` bundle. Convergence keeps
  those staging copies on the existing cleanup path and nests flat retirement slots.
- A temporary bundle with the installed app's plist displayed as `superseded.switch-fixture`
  before the rename and `Loopflow` after it in Foundation's `displayName(atPath:)`.
  The permission dialog from a real pre-upgrade session still needs the on-machine demo.
- A symlink in the hidden install directory can point outside it. Cleanup treats the link itself as the scratch entry.
