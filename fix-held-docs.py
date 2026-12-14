from pathlib import Path
p=Path('docs/dev/cutover-verification.md')
s=p.read_text()
a=s.index('## Example:')
b=s.index('## Scope')
s=s[:a]+'''## Hold, verify and resume

Use the staged candidate in step 2 on each Machine. Confirm the hold with
`lf machine doctor`, then match the server digest and protocol to that
candidate before the read checks. Keep both Machines held until both pass.
`lf server resume` starts recovery and external work immediately.

'''+s[b:]
s=s.replace('''Stop every superseded `lf` process before migrating and verify
  zero superseded binaries remain (`lf monitor ps`).''','''Follow the [process inventory and writer exclusion procedure](cutover-writers.md)
  before migration. Older binaries do not honor the hold.''').replace('protocol-35 ', 'local ').replace('config show, and server diagnostics.', 'config show and catalog, status and diagnostics.')
a=s.index('1. **Quit Loopflow Desktop**')
b=s.index('## 3. Held')
s=s[:a]+'''Quit Loopflow Desktop and keep it quit. Complete writer exclusion and the
paired backup. Use a terminal outside any running Session, with the default
Machine home. Keep the verified candidate files available until verification
finishes.

**Do not run the old `lf install` for this cutover.** At `a9c2ac935`, stable
and preview choose a stream release and use the script embedded in the old
CLI. Dev selects a main build. Neither pins the reviewed candidate.
`LF_INSTALL_HOLD=1` alone cannot select a build or make an old candidate
honor the hold.

Set `CANDIDATE` to the absolute path of the verified candidate CLI and
`CLI_TARGET` to the existing installed CLI entry. On macOS set
`CANDIDATE_APP` to the verified, staged Loopflow.app from the same build and
`APP_TARGET` to the existing Loopflow.app destination. Check the staged files
against the approved artifact digests before proceeding. Run in a fresh shell
and stop on any error.

```bash
set -eu
: "${CANDIDATE:?}" "${CLI_TARGET:?}"
test -z "${LF_HOME:-}"
test -x "$CANDIDATE"
test -x "$CLI_TARGET"
revision=$("$CANDIDATE" server describe --json | jq -er '."x-revision"')
set -- install promote --hold --cli-target "$CLI_TARGET" --sync-skills
expected_server="$CANDIDATE"
if [ "$(uname -s)" = Darwin ]; then
  : "${CANDIDATE_APP:?}" "${APP_TARGET:?}"
  expected_server="$CANDIDATE_APP/Contents/MacOS/lf"
  set -- "$@" --app-source "$CANDIDATE_APP" --app-target "$APP_TARGET"
fi
digest=$(shasum -a 256 "$expected_server" | awk '{print $1}')
test -n "$digest"
"$CANDIDATE" "$@"
test -f "$HOME/.lf/verification-hold"
test "$(command -v lf)" = "$CLI_TARGET"
lf machine doctor
```

Expect `store` to report `ok` and `verification-hold` to report `warn` with
the start time. If the Machine already runs the verified build, `lf server hold`
can place the hold without a promotion.

'''+s[b:]
s=s.replace('''It starts in held mode automatically because `<LF_HOME>/verification-hold` is
present.''','''Check the answering executable and protocol against the values captured
before promotion. A matching protocol alone cannot identify the candidate.

```bash
lf server status | jq -e --arg sha "$digest" --argjson rev "$revision" \\
  '.ready and .revision == $rev and .executable_sha256 == $sha'
```''')
s=s.replace('### Protocol-35 read checks','### Candidate protocol read checks')
a=s.index('### Confirm writes are refused')
b=s.index('## 4. What')
s=s[:a]+'''### Confirm the hold without writing

Ask for a subscription to a read. A held server refuses it with `unavailable`
and names `lf server resume`. The probe closes immediately on any other answer.
Stop verification if it fails.

```bash
python3 - "$revision" "$digest" <<'PYTHON'
import json, socket, subprocess, sys
revision, digest = int(sys.argv[1]), sys.argv[2]
status = json.loads(subprocess.check_output(["lf", "server", "status"]))
with socket.socket(socket.AF_UNIX) as sock:
    sock.settimeout(5)
    sock.connect(status["socket"])
    lines = sock.makefile("rb")
    def ask(**frame):
        sock.sendall(json.dumps(frame).encode() + b"\\n")
        return json.loads(lines.readline())
    welcome = ask(type="hello", revision=revision, min_revision=revision,
                  client=dict(kind="cli", platform=sys.platform, name="verify", version="1"))
    if (welcome.get("type"), welcome.get("revision"), welcome.get("executable_sha256")) != ("welcome", revision, digest):
        raise SystemExit("Unexpected server")
    reply = ask(type="subscribe", id="check", resume=None,
                operation=dict(kind="machines.state", status=None))
    if reply.get("code") != "unavailable" or "lf server resume" not in reply.get("message", ""):
        raise SystemExit("Verification hold not confirmed")
PYTHON
```

Record `shasum -a 256 "$HOME/.lf/loopflow.db" "$HOME/.lf/history.db"`.
Use the [writer inventory](cutover-writers.md) to identify the held server,
send it `SIGTERM` by PID and wait for exit. If the supervisor has not already
restarted it, run `lf install server`. Check the new instance, digest, revision
and hold again. Repeat the reads, stop it once more and compare checksums,
WAL frames, table contents and the history schema version to the baseline.
Expect no changes.

'''+s[b:]
p.write_text(s)
p=Path('docs/server.md')
s=p.read_text().replace('protocol-35 local reads succeed; writes are refused','check revision and executable against the candidate').replace('''or `LF_INSTALL_HOLD=1`
when invoking an older `lf install` or `install.sh --hold`. See''','''or promote the staged
candidate directly for a cutover to an exact build. See''')
p.write_text(s)
