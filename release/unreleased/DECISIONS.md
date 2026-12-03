# Moving plan sync to a hub

Development builds that shared a plan through Git refs move to an SSH hub.

1. If you used Git refs to share the plan, let all Machines exchange with
   the old build before upgrading. Make sure the Machine that will become
   the hub has the latest plan.
2. For the laptop and mini cutover (LOO-1187), stop both Machine servers and
   their agents before starting the new build. On each Machine, run this
   from the new source checkout, using the Machine's own store and a new
   backup directory:

   ```bash
   uv run python scripts/rekey_linear_tasks.py ~/.lf/loopflow.db --apply --backup-dir /path/to/backup
   uv run python scripts/rekey_linear_tasks.py ~/.lf/loopflow.db
   ```

   The script backs up the store and its Session history, rewrites Linear
   Task IDs and their references, and resets saved hub cursors for the
   first exchange. Check that the second command reports zero IDs and zero
   cursors before restarting either Machine.
3. Upgrade the Machines together and run `lf machine hub <machine>` on each
   spoke before editing shared records. The hub prepares new checkouts from
   their origins. If the hub already holds the plan under another ID, read that
   ID with `lf config repo` in the hub checkout and run `lf config repo --bind
   <id>` in each spoke checkout. For a repository without an origin, bind the
   hub checkout by hand if it has no ID. The hub's copy of each existing record
   stands on the first exchange. New records on a spoke still travel to the hub.

Each Machine is its own hub by default. Select the same hub on your other
Machines to share the plan and work memory. The hub's checkout decides
whether to use Linear or Asana. Sign in to the tracker on that Machine.

Queued tracker edits go out after reconnect. If the tracker shows a different
value after a send, the send retires and shows a notice for one day in
`lf repo tracker` and Desktop. Upgrading retires previous open conflicts.

After checking the shared plan, list obsolete remote refs with
`git ls-remote origin 'refs/loopflow/plan/*'`. Delete each listed ref with
`git push origin --delete <ref>`. In each clone, list the cached refs with
`git for-each-ref refs/loopflow/plan-seen/` and delete each listed ref with
`git update-ref -d <ref>`.
