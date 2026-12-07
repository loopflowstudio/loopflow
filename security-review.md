# OSC 7577 emission review

The normal Machine SSH preflight inherited the pane token even when the
viewer transport scrubbed it. An OpenSSH configuration that forwards the
variable could send it to the peer. Machine probes, command pipes, credential
and rental SSH now use the same token-scrubbing constructor in
`rust/loopflow-execution/src/machine/ssh.rs`. The generic viewer command also
removes the token in `transport/relay.rs`. The Machine attach fixture rejects
an SSH child with the token present. An explicit `forward.env` entry would
also carry it on SSH stdin, so `machine/forward.rs` excludes the pane token
before reading forwarded values and exercises that case in its unit test.

The native provider environment is stripped while building `ProviderLaunch`
in `harness/provider_launch.rs`, before Codex can start its app-server. The
driver environment and held/detached launches also remove it. Tracked
provider and held-server fixtures check presence using a synthetic token.
Standalone interactive launch deliberately gives the pane token to its
provider, which can report on its own behalf.

`transport/program_resume.rs` retains the original stdout as a
close-on-exec descriptor. The token stays in memory and is excluded from
Debug. Protocol output contains the MAC and typed Session ID and goes to the
original TTY while process stdout points at diagnostics. JSON and bridge
entry points suppress it. There is no inbound command execution in this
slice. Exact local Session replay and the explicit Machine move are covered
by separate fixtures.
