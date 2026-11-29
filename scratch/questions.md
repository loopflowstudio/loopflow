# Questions

- LOO-1128: assumed "Dev Apps" means a development-provenance `/Applications/Loopflow.app`
  (bundle id `com.loopflow.mac.dev`) parked flat before #2022, not `~/Applications/Loopflow Dev.app`.
  If the prompt came from a nested slot or from Loopflow Dev itself, the plan's cause is wrong:
  a screenshot of the prompt settles it (concept review Q1: permission prompt, System Settings
  list, or a session started after Nov 22).
- The two flat holders (pids 2409, 12922) were left as they are. Renaming by hand would fix
  today's prompts before the change ships.
