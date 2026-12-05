## Title

Start work session providers directly in the terminal holder

## Body

Opening a work session used to run a second `lf resume` inside its terminal and resolve the Session again. The Machine now resolves the Session under one launch lock and starts the provider directly in the holder, where it stays across server restarts.

- `lf resume`, Desktop, and phone display server startup progress and failures before attaching to the terminal. Recovery and idle wake use the same launch path.
- Work sessions always use the owning Machine server's environment: home, a `PATH` that finds providers and common tools, nothing from shell startup files. A key exported in `.zshrc` no longer reaches a work session opened from that shell. Chats keep the shell's environment.
- The holder and viewer share the frame codec. Chat and work session exits use the same settlement code, and provider launch settings no longer carry the launch lock.
- The chat path still passes an owned `Option<File>` through six functions between opening and spawning. Collapsing that path is deferred to LOO-1263.

Run `lf resume --task <ID>` and watch startup progress before the provider appears. Open the same Session in a second terminal to attach to the running provider.
