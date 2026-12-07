# Terminal state

```bash
cargo test -p loopflow-terminal --lib
```

Pure Rust, zero FFI, zero `unsafe`, and no build script or native archive download.
Held terminals stream raw PTY bytes straight to native Ghostty clients (Desktop,
iOS, or an attaching terminal) so only the viewer runs a VT emulator.

## What lives here

- **Bounded raw byte ring (`2 MiB`):** grows lazily per terminal and evicts old
  bytes at ground + UTF-8 character boundaries while a trailing `ModeScanner`
  tracks modes active at the ring start (`Start::Origin` → `Start::Tracked`;
  `Start::Unknown` after a holder gap or adopting a wrapped holder ring).
- **Zero-alloc-hot-path byte scanner:** tracks OSC `7` (cwd), OSC `0`/`2` (title),
  OSC `133;A`/`P` (prompt boundary), validated OSC `7501` (Program Status), raw
  OSC `7577` (resume hint), unfinished-sequence length, and essential terminal
  modes (alt-screen `?1049`/`?1047`/`?47`, bracketed paste `?2004`, focus `?1004`,
  mouse reporting, app cursor/keypad, cursor visibility, autowrap, origin, Kitty
  keyboard stacks, `modifyOtherKeys`). `observe_aside` updates metadata for
  lf-synthesized reports without writing them into the ring.
- **Detached-only query responder:** answers queries that stall detached TUIs
  (`CSI 6n`/`5n`, `CSI c`/`>c`, OSC `10;?`/`11;?`/`7501;?`, Kitty `CSI ?u`,
  DECRQM `CSI ?mode$p`) only when no viewer is attached (`CSI 6n` returns a
  line-feed-based row estimate at column 1).
- **Replay filter & infallible snapshots (`replay`, `repaint`):** builds a fresh
  viewer snapshot (reset preamble + active mode header when `Start::Tracked` +
  filtered complete ring + current lf OSC state + unfinished tail) and a bounded
  `256 KiB` exit snapshot (`lf-terminal-screen/1`). Filtering strips questions
  (CSI queries, OSC `?`, DCS/APC), one-shot effects (`BEL`, OSC `52`/`9`/`99`/`777`),
  and stale OSC `0`/`2`/`7`/`7501` so replaying history never triggers stale
  viewer replies or repeated clipboard/notification side effects.

Session ownership, sockets, input control, screen-file I/O (`screens/<session>.screen`),
and exit settlement remain in [transport](../loopflow-execution/src/transport/README.md).
The unit tests exercise split escape/UTF-8 boundaries, wrapped alt-screen mode
retention, detached vs. attached queries, replay-filter round-trips, and adversarial
input bounds.
