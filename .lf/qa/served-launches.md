Read when the change touches Task creation, `--run` launches, served `task.create` or what a launched conversation receives.

# Served launches on a private Machine

Use the branch `lf` copied out of `target/` so a rebuild never replaces a running binary:

```bash
mkdir -p /tmp/lfqa/bin && cp target/debug/lf /tmp/lfqa/bin/lf
cp .lf/qa/claude-standin.py /tmp/lfqa/bin/claude   # stand-in provider; logs to $CLAUDE_QA_LOG
cat > /tmp/lfqa/env.sh <<'EOF'
for v in $(env | grep -E '^(LF_|CLAUDECODE|CLAUDE_CODE)' | cut -d= -f1); do unset $v; done
unfunction lf 2>/dev/null   # the zsh `lf` wrapper function shadows PATH and adds noise under `set -x`
export LF_HOME=/tmp/lfqa/home PATH=/tmp/lfqa/bin:$PATH
export CLAUDE_CONFIG_DIR=/tmp/lfqa/claudecfg CLAUDE_QA_LOG=/tmp/lfqa/claude.log
cd /tmp/lfqa/repo
EOF
```

Give `repo` a bare `origin` and push `main`, plus `.lf/graphs/qa.yaml` (`- cmd: help task`, `- interactive: demo`) and `graph: qa` in `.lf/config.yaml`.

- **Settings inherit into launches.** An `agent` set on any ancestor Work (`lf --work platform config set agent codex`) picks the provider for a child's conversation. That launched a real `codex` once. Set `agent claude` on the area (or the root) before `--run` so the stand-in answers.
- The first CLI call that needs the server starts `lf server run` under the private Home, plus `lf holder run` once a conversation is held. Find both with `ps -axo pid,ppid,command | grep -F /tmp/lfqa` and stop them by PID at the end.
- `lf work wait <id> --until` takes `submitted` or `terminal`. `lf machine ready` lists the waiting checkpoint once setup and the preceding Flow steps are done.
- What the conversation received: `<checkout>/.lf/prompts/*-context-manifest.md` (JSON: `memory`, `wave`, `files`). `lf usage <id> --context` counts tokens, but memory delivered through the manifest shows under MEMORY as 0.
- `lf work abandon` while the conversation is still live cancels the Work but keeps the checkout ("retained checkout/PR: Session … has live or unresolved execution").

## Speaking the served protocol directly

`lf server connect` pipes newline-delimited JSON to the server, starting it if needed. Keep stdin open long enough to read the answers:

```bash
(cat requests.jsonl; perl -e 'select(undef,undef,undef,8)') | lf server connect > answers.jsonl
```

The first line is a hello at the build's revision (`lf server describe` names it):
`{"type":"hello","revision":17,"min_revision":17,"client":{"kind":"desktop","platform":"macos","name":"qa","version":"0"}}`.
Each request carries the whole envelope: `{"type":"request","id":"1","operation":{…},"select":null,"sender":null,"idempotency_key":null}`. A creation names itself inside the operation (`creation_id` on `work.create`, `request_id` on the legacy `task.create`) and takes no envelope key. Operation shapes are in `tests/fixtures/dto/server_schema.json` under `$defs.Read` / `$defs.Write` (every key is required, null ones included). Replaying a creation with the same ID returns the first answer and files nothing new. A hello below the oldest revision gets `{"type":"error","code":"incompatible",…}`.
