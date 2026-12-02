# LOO-1145 Work memory

"dont worry about old data" and "we just have this machine and my mac mini and the mini can just follow us" (Jack, 2026-12-01).

Record memory in the Machine's SQLite planning store. Every repository carries its Wave registrations, Task issue links and memory through `refs/loopflow/plan/<machine>` and the configured hub. Trackerless repositories also carry their Projects, Tasks and comments. A follower adopts the sender's Wave ID and address. Renames keep the ID. The mini follows this Machine.

## Pass 1

Built in `069105f7ad`. A fresh Linear follower received nested Wave registrations and the same note and source. Sibling worktrees, child-Task context and the start hook, Wave removal, and Task issue linkage also passed.

## Pass 2

Add `show`, `search`, `edit`, `retire`, `promote` and `sync`. Search defaults to all entries in the repository. Title and body are one stamped field. Owner and retirement change independently. Verify concurrent adds, edits, promotions and retirement. Show carrier status for connected repositories and exchange memory beside tracker sync. Expose the memory destination in the Wave removal preview.

## Pass 3

Keep the hook under 10,000 bytes with complete memory references in the context manifest. Verify provenance and delivered versus referenced entries in launch receipts. Curate via `lf memory` in the Wave and Task skills.

## Pass 4

Add memory subscriptions and writes to the server, shared wire fixtures, and Desktop's Task, Wave and Repository views. Show local and inherited entries, where they travel and what remains unresolved.
