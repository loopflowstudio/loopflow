# b06c34 open choices (taken the simpler way; reversible)

- `TaskNotStarted` → `WorkNotStarted`. Its message is "No Workspace yet."; `NoWorkspaceYet` would name the condition more exactly. Took `WorkNotStarted` to mirror `ServerError.notStarted`.
- Argument labels move `task:` → `work:` on Mobile methods (not only the type). Shared Loopflow chat types and `ServerOperation` keep `task:` — renaming those touches Desktop and the wire and belongs to its own Task.
- `TerminalReplies` keeps `task: String` because its `Record` is a persisted cache file; conversion happens in `terminalReplies(for:)`.
