# Open questions and assumptions: Portfolio

Each reversible choice is settled below so implementation can proceed without blocking.

1. **The browser sketch was not found.** Neither checkout's `.lf/scratch/` holds a Portfolio sketch. The design follows the brief's text. If a sketch surfaces with a different split between sidebar and canvas, Passes 3 and 4 are where it lands.

2. **The sidebar becomes the whole tree.** Assumed from "the current sidebar shows only attended Work and ancestors, so projects look one level deep." Today's attended-only view survives as the `Attended` chip, and the one-time `expandedWork` seed keeps upgraded sidebars looking the same. Alternative passed over: keeping the sidebar attended-only and putting the tree only in the canvas, which loses the tree as soon as a Work opens.

3. **A Machine that has never reported blocks all setting aside.** Strict reading of "never mistake an unreachable Machine for an empty one." Held readings persist in `DesktopSnapshotCache`, so this state is brief unless a Machine has never connected or runs an older `lf` whose reading fails to decode. Alternative passed over: setting aside on local evidence with a notice.

4. **Open planned Work alone does not keep a record.** 38 missing temporary repositories on this Machine each hold one open test Task. Execution evidence (attended Work, Session, Workspace, Run) keeps a record; planning alone does not.

5. **`temporary` as a standing.** A path fact reported by the Machine against canonicalized temp roots (`std::env::temp_dir()`, `/tmp`, `/private/tmp`, `/var/tmp`, `/private/var/tmp`), never a name regex. Decisive for existing temporary checkouts with nothing running.

6. **`not_selected` ties Desktop's Portfolio to Rust's manual portfolio selection.** Verified in code: nothing in `swift/` calls `desktop.portfolio.set` (only `ScopedSettings.swift` labels the `"portfolio"` setting). Only `PortfolioMode::Manual` produces `not_selected`; folder mode leaves outside repos `current`.

7. **`bell` / `bell.fill` replaces the pushpin.** Chosen because Attending controls checkpoint routing. Risk: reading as "mute notifications". Mitigated by showing `bell.fill` + `"Attended"` in the Brief header and explicit checkpoint-routing tooltips.

8. **Unattend copy with no attended ancestor (traced in Rust).** Verified in `rust/loopflow-storage/src/sqlite/runs.rs:655-689` and `work_local.rs:12-13`: with no attended ancestor holding a primary Session on this Machine, `addressee_in` returns `CheckpointParty::Person` (checkpoints still come to you) and unattending stops auto-waking the Work's own primary conversation. Copy: `"Unattend · checkpoints still come to you; stops auto-waking this conversation"`.

9. **`RepositoryRegistration.path` included on the wire.** Needed so same-name projects without a remote can disambiguate by checkout parent folder without parsing `sentence`. Matches `Workspace.path` already sent on `MachineState`.

10. **Attend and Unattend toggle in place without navigating.** Removing navigation from `changeAttendance` (both Unattend and default Attend) keeps Attendance strictly separate from visibility and browsing.

11. **Flow and Checkpoints columns leave the outliner.** Assumed from "keep state labels compact." Both remain in Brief, Workflow, and the Waiting popover.

12. **`m` stays the shortcut** (retitled `Portfolio`). CLI `lf work ls --all` parity, `task.pinned` retirement, and Mobile adoption remain follow-ups. Waiting counts in Portfolio count Work; header `● N` counts stops.

## From the concept review (2026-12-15)

None of these is irreversible: `RegistrationStanding` is `#[non_exhaustive]`, nothing here migrates a table, and every choice below is the one the plan now carries.

13. **The Place and the `portfolio` setting share one name.** `portfolio.rs` calls itself "Machine-local repository membership" and `PortfolioCommand` "a change to which repositories the app shows", defaulting to folder discovery under `~/src`. Assumed: the Place keeps the name, `manual` restricts it, `folder` sets nothing aside (a repository outside `~/src` is never hidden by a default nobody chose). This Machine has no `portfolio` key, so `not_selected` has no real case here. Alternative passed over: making folder membership exclude too, which would give the right nine projects on this Machine and hide any idle project kept outside the folder.

14. **Entering Desktop shows the tree twice.** The sidebar and the Portfolio canvas render the same rows with the same expansion. Kept, because the sidebar tree must survive once a Work opens and the canvas adds counts, drill-down and `All records`. Judge it on the Pass 5 screenshots; if it reads as duplication, the cheap fix is a separate expansion set for the canvas, starting at depth 0.

15. **Two stray records stay in `Projects` on this Machine.** `/private/tmp/lf-2101-upgrade.as3B28/home/retained` (`temporary`, one unended Workspace row, four open Work) and `~/.lf-demo/loo-1096-history/repo` (`current`, one unended Workspace row). An unended Workspace row counts as execution. Kept: showing a stray is the safe direction, and ending the Workspace sets `retained` aside.

16. **`missing` and `temporary` are independent facts flattened to one standing.** Of 80 registrations here, 50 are deleted temp checkouts (reported `checkout_missing`), 9 are deleted checkouts under `~/src`, and one temp checkout still exists. No missing checkout outside temp holds open Work, so "open planned Work alone does not keep a record" (question 4) hides nothing real today. If a moved checkout of an idle project with open Work ever shows up, split the facts so only temp paths lose their planned Work.

17. **The set-aside fold lives in Swift.** Desktop already joins Machines there (`states`, `attendedOwners`), so it fits this PR. The `lf work ls --all` follow-up will need the same three-part rule in Rust; that Task should move the fold onto the fleet reading rather than write it twice.

18. **One observed canonical path per checkout.** A metadata observation alone cannot distinguish a symlink retargeted to another directory with identical permissions. `observe::try_canonicalize` shares the missing/error rule with `try_exists` and reports the resolved path in the same lookup. Manual aliases and the Machine temp root use it too. The earlier-ID sentence uses two short sentences.

19. Keep the existing "all-work" shortcut identifier so custom key bindings still select Portfolio. Only saved Place keys migrate on the next write. Filtered results expose all matches and their paths temporarily, leaving disclosure preferences alone.

20. The paired benchmark on 952b6134d1 (debug, disposable home) already took 4.10 ms to initialize at 3,000 Work, 7.80 ms for a cold ID and 3.29 ms for a warm title search. Compare incremental projection cost against that baseline and report absolute measurements too.

21. DesktopSnapshotCache.saveMachines previously dropped Machines without a reading. Keep the label and nil state across relaunch so the first cached frame can't set repositories aside before a missing Machine reports.

22. Brief children moved into the canvas pass because deleting WorkTable removes their renderer. The Portfolio cursor belongs to each visit, stored as a Place so Back also restores unbound rows. At widths where the status chips would crowd out search, a single dropdown offers the same filters.

23. Keep ⌘W as documented. The Portfolio shortcut takes precedence over sidebar type-ahead, while editors, terminals and web views still receive unmodified keys. Attended is a persisted sidebar filter that combines with status and Machine. The set-aside footer clears the Portfolio search and drill-down so all records are reachable in one click.

24. work.attend runs on the owning Machine (rust/loopflow/src/server/README.md). Only name an answering ancestor with reported attendance and a saved primary conversation on that Machine. The checkpoint addressee stays authoritative. If ownership is ambiguous, describe the routing rule without guessing a Machine.

25. Use the compact Portfolio fixture for screenshots so the four-level branch, same-name projects, and cached Machine fit together. All records shows the collapsed catalog. Keep expansion shared because the sidebar restores the same path after opening a Work. The stress tests still use 3,000 Work.

26. Verify the native table's visible record-run and archive 1 text fields directly. The accessibility walk did not find the numeric button label. Wait for both All children and the verification result on Brief so a loading spinner cannot stand in for the finished pane. The fixture must use the transport's local Machine ID to subscribe to the existing Session.

27. Timings vary with concurrent builds. See p5-paired.log for the loaded sample (364.84 ms expand, 812.77 ms palette open at 3,000 Work), p5-serial.log for the isolated --no-parallel sample and p2-base.log for the earlier outliner. The earlier sample did not time a 300-child expansion. Compare only fields present in both.

28. Keep the full catalog and only the most recent picker search across Machine frames. The Portfolio and sidebar keep their two recent queries for the current frame. In the streaming sidebar benchmark, revealing Work leaves attendance untouched, so compare attendance before and after the switch and skip the old Unattend cleanup.
