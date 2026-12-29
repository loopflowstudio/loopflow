# Held terminal replay

The viewer renders the PTY stream. On the server, `Terminal` keeps up to 2 MiB
of raw output. One scanner tracks current modes and OSC metadata. A second
scans evicted bytes so replay can begin at a complete character or control
sequence with the modes active at that position. After a holder gap those
starting modes are unknown, so `Terminal` marks history truncated and the
transport asks the program to redraw once viewed.

A fresh viewer receives filtered history, current directory, title and Program
Status, then any unfinished sequence that live output will complete. The filter
drops queries, clipboard writes, bells and notifications from completed history.
An exit preview uses the same filter and fits its complete sequences, mode
header and state into 256 KiB.

The server answers terminal queries while the sizing viewer is absent or still
catching up. Its cursor-position reply estimates the row from line feeds and
uses column one. OSC 7577 is retained as a resume hint.

Run `cargo test -p loopflow-terminal --lib` for scanner and replay tests.
The [transport](../loopflow-execution/src/transport/README.md) owns viewer
connections, redraws and exit preview files.
