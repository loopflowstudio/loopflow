# Private Machine & Server QA

Run destructive or branch-server QA against a disposable `LF_HOME` with inherited `LF_*`/`CLAUDE_CODE*` cleared:

```bash
QA_HOME=$(mktemp -d /tmp/lf-qa.XXXXXX)
env -u LF_HOME -u LF_BIN -u LF_SERVER -u CLAUDECODE LF_HOME="$QA_HOME" target/debug/lf server run &
SERVER_PID=$!
```

- Read the store read-only while the server runs: `sqlite3 "file:$QA_HOME/loopflow.db?mode=ro"`.
- Replacing a binary a live server runs on macOS: `rm` the old binary before copying the new one (overwriting in place triggers SIGKILL / exit 137), then restart the private server.
- Stop `$SERVER_PID` on teardown and verify no test process remains before deleting `$QA_HOME`.
