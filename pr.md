## Title

Start work session providers directly in the terminal holder

## Body

Opening a work session used to run a second `lf resume` inside its terminal and resolve the Session again. The Machine now resolves the Session under one launch lock and starts the provider directly in the holder, where it stays across server restarts.

- `lf resume`, Desktop, and phone display server startup progress and failures before attaching to the terminal. Recovery and Antigravity's in-place idle restart use the same launch path.
- Work sessions use the owning Machine server's environment on every start. The login-managed server has the home directory and a repaired `PATH` for providers and common tools. Settings exported only by `.zshrc` reach chats opened from that shell.
- The holder and viewer share the frame codec. Chat and work session exits use the same settlement code. LOO-1263 tracks simplifying how the chat launch path passes the lock.
- Antigravity work sessions that were already open at upgrade resume idle wake when reopened. Until then, steers arrive after a tool call or on the next turn.

Run `lf resume --task <ID>` and watch startup progress before the provider appears. Open the same Session in a second terminal to attach to the running provider.
