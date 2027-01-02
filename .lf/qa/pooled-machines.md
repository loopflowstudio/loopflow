Read when the change touches pool placement, remote Task launches, forwarded writes, or machine capacity.

# Two private Machines over SSH

Use the branch debug binary, two disposable Homes, and a loopback OpenSSH
daemon. No remote login, provider credentials, or paid rental is needed.
Run the setup in a fresh Bash shell from the repository root.

```bash
qa=$(mktemp -d /private/tmp/lf-pool.XXXXXX)
mkdir -p "$qa"/{caller,worker}/repos "$qa/bin"
cp target/debug/lf "$qa/bin/lf"
qa_port=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')
ssh-keygen -qt ed25519 -N '' -f "$qa/host"
ssh-keygen -qt ed25519 -N '' -f "$qa/client"
printf '[127.0.0.1]:%s %s\n' "$qa_port" "$(cat "$qa/host.pub")" > "$qa/known_hosts"
for machine in caller worker; do
  mkdir -p "$qa/$machine/lf"
  printf 'repo_root: %s/%s/repos\n' "$qa" "$machine" > "$qa/$machine/lf/config.yaml"
done
cat > "$qa/remote" <<REMOTE
#!/bin/sh
cd "$qa/worker" || exit 1
exec env -i HOME="$qa/worker" LF_HOME="$qa/worker/lf" LF_BIN="$qa/bin/lf" \\
  LF_USER_NAME="Pool QA" PATH="$qa/bin:/usr/bin:/bin" /bin/bash -c "\$SSH_ORIGINAL_COMMAND"
REMOTE
cat > "$qa/bin/ssh" <<CLIENT
#!/bin/sh
exec /usr/bin/ssh -F /dev/null -o ControlPath=none -o IdentitiesOnly=yes \\
  -o StrictHostKeyChecking=yes -o UserKnownHostsFile="$qa/known_hosts" \\
  -i "$qa/client" "\$@"
CLIENT
chmod 700 "$qa/remote" "$qa/bin/ssh"
cat > "$qa/sshd.conf" <<SERVER
Port $qa_port
ListenAddress 127.0.0.1
HostKey $qa/host
AuthorizedKeysFile $qa/client.pub
StrictModes no
PasswordAuthentication no
KbdInteractiveAuthentication no
UsePAM no
DisableForwarding yes
PidFile $qa/sshd.pid
ForceCommand $qa/remote
SERVER
/usr/sbin/sshd -D -e -f "$qa/sshd.conf" > "$qa/sshd.log" 2>&1 &
sshd_pid=$!
qa_exec() {
  local machine=$1
  shift
  exec env -i HOME="$qa/$machine" LF_HOME="$qa/$machine/lf" LF_BIN="$qa/bin/lf" \
    LF_USER_NAME="Pool QA" PATH="$qa/bin:/usr/bin:/bin" "$qa/bin/lf" "$@"
}
qa_lf() ( qa_exec "$@" )
qa_lf worker machine id
qa_lf caller machine id
qa_exec worker server run > "$qa/worker.log" 2>&1 &
worker_pid=$!
qa_exec caller server run > "$qa/caller.log" 2>&1 &
caller_pid=$!
qa_route="ssh://$(id -un)@127.0.0.1:$qa_port"
```

To make the caller the hub instead, start a second `sshd` whose config
differs in `Port`, `PidFile` and `ForceCommand` (a copy of `$qa/remote` that
enters the caller's Home), add its port to `$qa/known_hosts`, then on the
worker run `machine add <that route> --label laptop`, `machine hub laptop`.
Claims are yours by Git `user.email`, so change it in a clone to act as a
teammate.

Use `qa_lf caller server status` and `qa_lf worker server status` to check
readiness. In the caller's `repos/`, clone a private bare origin and push a
`main` with `planning: {provider: git, personal: true}` in `.lf/config.yaml`.
Clone the same origin into the worker's `repos/` with the same directory
name. Set Git author name and email in both clones. From the caller clone,
run `qa_lf caller repo`, `qa_lf caller pool add lab`,
`qa_lf caller machine add "$qa_route" --label mini --pool lab`, then
`qa_lf caller machine hub mini` and `qa_lf caller machine hub sync`.

If both clones already have repository IDs, run `qa_lf worker repo` in
the worker clone, then `qa_lf caller repo --bind <worker-repo-id>` in the
caller clone before creating Work. To route a write without launching a
provider, create and claim Work in the worker clone and sync from the caller.
Use `qa_lf caller machine hub --clear` to pause plan exchange while measuring
the write. Sync can copy the same comment into both stores.

To lose a reply after a save, relay stdout from the forced command in
`$qa/remote`. Pass the welcome and other frames through immediately. Close
the pipe when the first response bearing `result.steer_id` arrives. Arm this
once per send and leave the worker server running. Use the [served
protocol](served-launches.md#speaking-the-served-protocol-directly) to
repeat the same operation and key through the caller.

Use a command-only Graph with a named breakpoint to keep a Task unfinished
without an agent login. Launch without `-b` to stop at the breakpoint. A
command-only batch run reaches `end`, completes the Task, and frees its slot
once completion syncs. Stop the SSH listener to cut new connections. The
client wrapper just supplies isolated keys and disables connection reuse.

Stop the services with `kill "$sshd_pid" "$worker_pid" "$caller_pid"`.
Before deleting `$qa`, check for detached processes with
`ps -axo pid=,command= | rg -F "$qa/"` and stop any that remain by PID.
