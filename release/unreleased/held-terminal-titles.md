# Held-terminal viewer protocol revision 5

Update the CLI and Loopflow Desktop with `lf install`, update Loopflow Mobile,
and run `lf machine update <name>` for each connected Machine. Remote viewers
and servers need matching builds. Older Mobile builds can disconnect when
they receive a title event.

Running agents stay alive during the upgrade. Open local views restart once
with the installed `lf` and repaint. The protocol change is irreversible and
requires no SQLite migration.

The server now sends live titles to local and remote Rex, cmux, and tmux
viewers. Detach and exit messages follow `lf session rename`.
