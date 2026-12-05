---
layout: default
title: Architecture
---

# Architecture

Loopflow is built from two internal primitives — **`Work`** (one recursive tree
of intent and context) and **`Session`** (a durable agent conversation) — plus
**External Connections** that project Linear, Asana, docs, and chat onto
`Work` without importing their taxonomies into Loopflow.

Everything else — Skills, Graphs, workspaces, multi-Machine routing, and
Desktop views — composes on top of those primitives without adding a second
authority store. Current transitional SQLite table names and cutover status
live in [Cutover status](reference-cutover.md#cutover-status) and the checked
[Architecture Reference](reference.md).

## Work: one recursive tree

Inside Loopflow there is no `Wave`, no `Project`, and no `Task`. There is only
one recursive tree of **`Work`** rooted at a repository. Every node has the
same shape regardless of depth:

- **Identity:** an immutable UUID (`id`) stamped at creation time so any
  Machine or external connector can recover the same node without matching by
  title.
- **Hierarchy:** `parent_id` pointing up to the repository root (`parent_id` is
  absent only on the root). Any `Work` can contain child `Work` to any depth.
- **Optional address (`name`):** a mutable, sibling-unique slug. Naming a node
  makes it a human-addressable area (`platform/sync`, or bare `sync` preferring
  direct root children). Unnamed nodes address by short ID prefix so every
  printed path resolves uniquely.
- **Intent:** a short `title` and an optional Markdown `description`.
- **Lifecycle:** a single ended state (`ended_at`, `end_reason`,
  `superseded_by`). Retiring a node lifts open children to its parent;
  abandoning keeps them in place.

```text
repo (root Work)                default Settings + repository Memory
├── platform                    name="platform" · Connection: Linear Project
│   ├── platform/sync           name="sync" · Settings: agent=codex · local Pin
│   │   └── unify-work-tree     Connection: Linear Issue · lazy Workspace + Graph cursor
│   └── platform/8f4c12         unnamed child · inherits platform Settings, Memory, and Project
└── fix-ssh-timeout             direct child of root · no named area required
```

### Inheritance and local execution

Context flows **down** the tree; telemetry rolls **up**:

- **Inherited down (synced across your Machines):** `Memory` (durable notes
  attached to any node, read root-to-leaf) and `Settings` (personal agent,
  model, Graph, and Machine preferences). `Comments` attach to a `Work` as a
  synced planning timeline.
- **Rolled up:** spend, turn history, and activity aggregate over any node's
  descendant subtree, returning `None` when nothing is recorded rather than
  `0.0`.
- **Acquired lazily (local to one Machine):** any `Work` can be run. Running it
  lazily attaches a **Workspace** (sibling Git worktree + branch, backed by Git
  and GitHub delivery authority), a frozen **Graph cursor**, **Steers**
  (Machine-local ordered imperatives delivered to active or idle sessions), an
  **Ownership** claim, and optional UI **Pins**. Nothing converts a "Wave" into
  a "Task", and planning edits never kill running execution or delete a
  workspace.

### Personal Hub sync

Loopflow is personal across your own Machines; team collaboration happens
through connected external tools. Between your Machines, the Hub syncs only the
pure planning graph (`PLAN_PROTOCOL_VERSION = 2`):

- **Synced across your Machines:** `Work`, `Connection`, `Memory`, `Settings`,
  and `Comments`.
- **Machine-local only:** `Workspace` paths and branches, `Graph` cursors,
  `Steers`, `Ownership` claims, UI `Pins`, and live OS processes.

[Follow planning and Hub sync →](planning.md)

## External connections

Concepts like **Project**, **Issue**, **Task**, **Initiative**, **Document**,
and **Thread** do not exist inside Loopflow's core model. They belong to
external tools and attach to `Work` through one thin seam: a typed
**Connection** (`domain`, `provider`, `kind`, `external_id`, `identifier`,
`url`, `config`) across three domains (`tracker`, `docs`, `chat`). Git and
GitHub are core Workspace delivery authority (branches, commits, Pull Requests,
checks, and merge settlement), not External Connections.

| Domain | Providers | External shapes mapped onto `Work` |
| --- | --- | --- |
| **Tracker** (`tracker`) | Linear, Asana | Initiatives, Portfolios, Projects, Issues, Tasks, comments, reorders |
| **Docs** (`docs`) | Notion, Git side refs | Pages, folders, long-form specs attached to any `Work` |
| **Chat** (`chat`) | Discord, Slack | Channels and threads linked to a `Work` |

### Why connectors live outside the core

- **Zero taxonomy lock-in:** A `Work` needs zero connections to exist or run,
  and one `Work` can hold several connections (for example, a Linear Project, a
  Notion spec, and a Slack thread) without changing the `Work` schema.
- **Anti-flattening tracker projection:** Trackers like Linear and Asana have
  fixed two-level hierarchies (Project → Issue/Task). When creating a remote
  item, the connector looks up the nearest ancestor `Work` linked to a Project
  for that tracker. Inbound tracker deltas confirming that Project preserve
  Loopflow's deeper local nesting instead of flattening the tree.
- **UUID round-trip without title matching:** New Work stamps its UUID onto the
  external object at filing time (Linear issue ID, Asana external GID), so
  another Machine syncing from the tracker recovers the exact same `Work` ID.
- **Strict module wall:** Core `Work` storage never imports tracker or provider
  types; every external system stays behind its connector boundary.

## Session and runtime primitives

Execution centers on one durable primitive — **`Session`** — supported by three
thin, strictly separated OS runtime owners. None of them borrows authority from
another:

| Primitive | Represents | Owns | Does not own |
| --- | --- | --- | --- |
| **`Session`** | One durable conversation across terminals, reconnects, upgrades, and provider restarts | Stable ID, name, `interactive` flag, prospective write-once `Work` bind, provider thread ID, captured turn history | Live OS PID or kill authority |
| **`Step / Hook`** | A Graph step or managed command | Owner row carries its own PID, OS birth time, and exit directly; ordinary CLI reads write no journal row | Control authority over sibling or shared provider processes |
| **`Provider`** | One live agent OS process (Claude Code, Codex, OpenCode, Antigravity) | Birth-validated PID and live terminal/RPC attachment via CAS token + OS lock | Conversation identity; shared providers are never killed for one thread |
| **`GraphRun`** | One running Graph process | Compiled graph and cursor in memory; spawns plain `Command` steps | Continuity after exit — a stopped Graph is history |

### Session contracts

- **Attachment and takeover:** Live attachment uses compare-and-swap opaque
  tokens plus Session-scoped OS locks (database locks are released before
  provider I/O; live lock files are never unlinked). Taking over revokes the
  old viewer's input and steer authority without replacing the live `Provider`
  or interrupting a turn. Passive viewing acquires no claim.
- **Prospective write-once binding:** A freestanding `Session` can bind to a
  `Work` once (`lf session bind`). Binding cannot clear or move an owner,
  cannot alter Graph membership, and never rewrites earlier recorded usage;
  uncertain mid-turn allocation stays unknown.
- **Liveness vs cleanup:** Silence, terminal visibility, causal ancestry, or
  stale status rows never authorize killing a process. Unknown liveness never
  ages into replacement or cleanup authority.
- **Idle vs retired:** Idle does not mean closed. Unbound interactive chats
  retire on exit; Work and review sessions stay open. After Work completes, an
  unviewed session closes ~15 minutes after live work settles (wall-clock
  `SystemTime`); abandoning Work stops unviewed sessions immediately.

[Read core model contracts and APIs →](reference-models.md#core-models-and-apis)

## What runs on a Machine

Three processes stay resident on a Machine; every other `lf` invocation runs
and exits:

| Process | One per | Holds | Restarts |
| --- | --- | --- | --- |
| **Machine server** (`lf server run`) | Machine | Client sockets (terminal, Desktop, paired phone), `libghostty-vt` screens, active sizing view, hook boundaries, steer delivery | On every `lf install`; OS supervisor keeps it up |
| **Terminal holder** (`lf holder run`) | `lf` build with live terminals | Held PTYs, child agents, 2 MiB output ring per PTY, crash receipts. Zero database, zero async runtime | Never; exits 60 s after its last terminal ends |
| **Graph runner** (`lf … graph run`) | Active Graph | Compiled graph, in-memory cursor, step child commands | Never; a stopped Graph is history and `lf work run` launches a fresh one |

### Four launch modes

Every launch is defined by two choices — **interactive vs headless** and
**managed by the Machine server vs bare**:

| Mode | Interactive | Managed | Lifetime & environment |
| --- | --- | --- | --- |
| **Work session** | Yes | Yes | Held PTY inside a holder, independent of viewers; survives `lf install` and window closes; drops terminal-host vars |
| **Worker** | No | Yes | Headless step process under a Graph runner; reports turn hooks and reads steers; keeps running if the server stops |
| **Chat** | Yes | No | Direct child of caller's terminal (`lf <skill>`); keeps terminal-host vars; ends with the terminal |
| **Batch** | No | No | Headless child of caller (`lf -b <skill>`); prints output and exits |

### What survives what

| Event | Running agents | Open views | Recovery |
| --- | --- | --- | --- |
| Closing a view or tab | Keep running | Closed view detaches; others stay live | Reattach anytime with `lf resume --work` |
| `lf install` or server crash | Keep running in their build's holder | Pause briefly, then repaint from holder's 2 MiB ring | New server greets surviving holders; nothing is resent |
| Provider process killed | That agent ends | Report exit | Work's primary session restarts on its saved thread |
| Holder killed or OS reboot | End | Close / reconnect | Sessions and Graph history remain; Work sessions and runs restart |
| Server unreachable during hook | Turn continues | Unaffected | Hook logs a `RecordingGap`; server never blocks an agent's byte path |

The [transport README](../../rust/loopflow-execution/src/transport/README.md)
owns holder and view protocols; the
[server README](../../rust/loopflow/src/server/README.md) owns client
operations and hook boundaries.

## Composition: Skills, Graphs, Workspaces, and Machines

A single `lf implement` needs neither `Work` nor a server: it parses the
command, discovers and freezes the Skill, assembles context with full file
indexes, selects a provider, reserves a `Session` before spawn, runs the
harness, and records evidence.

The layering rule is strict: **`Work` never imports the Graph runner, and the
execution kernel never loads `Work`.** Callers at the CLI or server edge
resolve `Work` ancestry, inherited `Settings`, and `Memory`, then pass ordinary
launch inputs into execution.

- **Graphs:** Taking up a Graph freezes its compiled steps on the `Work`.
  `lf work run` advances from the saved cursor to the next `interactive:` step
  (such as `ship-review`) unless `auto` is enabled. Mechanical steps create no
  `Session`; routing steps read structured answers from their step `Session`.
- **Steers:** `lf steer <work> "…"` appends Machine-local ordered imperatives
  delivered to active workers and conversations after a tool call or before the
  next turn, waking idle sessions. Receipts report exact reach (`owner`,
  `shared`, or `here`).
- **Workspaces & delivery:** Checkout placement (warm `<repo>.ready` worktree,
  `lf sync` stacking), PR publication (`lf publish`), submission (`lf submit`),
  landing (`lf land`), and Work completion (`lf work complete`) are separate
  facts backed by Git and GitHub authority. Multiple Sessions can coexist in
  one workspace; sync locks serialize merge, push, and PR writes only.
- **Machines:** One Machine is one OS user plus one data directory (`LF_HOME`;
  `~/.lf` is main). Reads are local by default; cross Machines explicitly with
  `lf --machine <name>`. Owned Machines are never deleted; rented Machines rely
  on provider TTL or an on-host guardian.

[Execution](execution.md) · [Delivery](delivery.md) · [Machines and processes](machines.md)

## Persistence and evidence boundaries

Local persistence splits into two stores plus immutable payload files on disk:

- **Live state store (`act now`):** the `Work` tree, Connections, Settings,
  Memory, Comments, Machine-local Steers, Workspaces, Graph cursors, Pins, and
  live runtime owner rows.
- **History store + payload files (`read later`):** append-heavy turn logs and
  usage on a separate write lock, with large prompts and transcripts stored as
  immutable files on disk. Deleting history never breaks running Graphs or
  Session lists; write failures degrade explicitly to a `RecordingGap`.

Three cross-seam invariants hold everywhere:

1. **Admission before spawn:** Agent launches publish their reservation before
   spawning a provider; file publication and database commit are distinct crash
   boundaries.
2. **No cross-system transactions:** Local stores, filesystem, Git, trackers,
   GitHub, and providers never share a distributed transaction; each seam uses
   the smallest proving boundary and records uncertainty explicitly.
3. **Distinct absence states:** Readers keep `empty`, `truncated`,
   `unavailable`, `stale`, and `unknown` distinct. Missing telemetry stays
   missing; caches are never mutation authority.

[Read data and persistence →](data.md)

## Subsystem guides and cutover

Start with the area that owns the behavior, then follow the typed value passed
to the next area. Transitional SQLite table names (`tasks`, `task_checkouts`,
`task_graphs`, etc.) and the live inventory live in the reference pages below.

| If you are changing… | Read |
| --- | --- |
| `Work` tree, Connections, Hub v2, tracker sync, Graphs, Steer | [Planning](planning.md) |
| Skill discovery, prompts, provider routing, harnesses, `Session` recording | [Execution](execution.md) |
| `Session`, `Command`, `Provider`, `GraphRun`, binding, and liveness | [Core models and APIs](reference-models.md#core-models-and-apis) |
| Held PTYs, `lf holder run`, `libghostty-vt` screens, view protocol | [Transport](../../rust/loopflow-execution/src/transport/README.md) |
| Client admission, Desktop/phone subscriptions, hook boundaries | [Server](../../rust/loopflow/src/server/README.md) and [Client API server](server.md) |
| Workspaces, commits, sole PR, checks, stacking, and landing | [Delivery](delivery.md) |
| Machine routing, SSH, ownership, installation, and promotion | [Machines and processes](machines.md) |
| Environment variable authority at launch and transport edges | [Environment](environment.md) |
| Live state vs history store, migrations, projections, and DTOs | [Data and persistence](data.md) |
| Crate layout, binaries, and architecture guardrails | [Codebase map](codebase.md) |
| Transitional SQLite tables and cutover progress | [Cutover status](reference-cutover.md#cutover-status) |
| Checked inventory of tables, CLI commands, processes, shims, and vocabulary | [Architecture Reference](reference.md) |

## Research

[Session experience comparison](https://github.com/loopflowstudio/loopflow/blob/7232e533e14be764951b8eb35bfef8262086e5a5/docs/dev/research/session-experience.html)
reviews T3 Code, Paradev, and Paseo commit history and tests alongside Loopflow
transport and recovery findings.
