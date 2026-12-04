Read when the change touches `lf memory`, work memory in launch context, or how memory travels between Machines.

# Work memory

Use the [two-Machine hub setup](tracker.md). Add a Wave, Task and note on
the spoke, run `lf task sync`, and read the note on the hub. Disconnect the
route and edit the note on both Machines. The spoke's edit stays local until
its server reconnects. Both copies then show the last text the hub accepted.
Retiring the note on one Machine and editing its text on the other should
leave both copies retired with the edited text.

Sub-Waves are named by slug path: `--wave design/mobile`, never `--wave
mobile`. `lf wave remove design/mobile --preview` prints "Work memory follows
design."; after the removal `lf memory show <id>` reads `Owner: design` on both
Machines.

A Linear-connected repository carries memory and Wave registrations the same
way: `lf config set --shared repo.tracker.linear.team TEAMQA`, commit and push.
Without a Linear login `lf wave create` errors on the Linear Project but still
registers the Wave, and its notes reach the other Machine.

To read what a launch delivers, put a stand-in `claude` on `PATH` that answers
`--version` and `auth status`, finds `--settings` in its argv, runs the
`SessionStart` hook whose matcher contains `startup` with
`{"session_id":…,"hook_event_name":"SessionStart","source":"startup","cwd":…}`
on stdin, saves the output, then reads one line of stdin (the seed turn;
without that read the launch fails with "failed to write claude seed message:
… Broken pipe"). Then from the Task checkout (`lf checkout <task>`), or any
repository with `--wave <name>`: `perl -e 'alarm 40; exec @ARGV' lf -b -a
claude default probe`. Memory arrives in the hook's `additionalContext` under
`Memory (Wave <name>, source cli)`, one body per note, and in the
`.lf/prompts/*-context-manifest.md` `memory` array; not in
`--append-system-prompt-file`. `--docs` / `context.docs` bodies ride the seed
turn on stdin instead. `scripts/check_context_launch.py --prepare-only` builds
such a repository (Wave `context-probe` with one marker note). Running
`lf __context-block --moment start` by hand without the launch's environment
fails with "Provider callback has no launch context".

`lf memory list --json --subscribe` reads stdin; hold it open with a FIFO
(`exec 7> fifo`), add a note, close it: one frame before and one after.
