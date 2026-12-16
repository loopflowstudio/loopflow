# Open questions and assumptions: Portfolio

Each was settled the reversible way so work can continue. Change any of them before implementation.

1. **The browser sketch was not found.** Neither checkout's `.lf/scratch/` holds a Portfolio sketch. The design follows the brief's text. If the sketch shows a different split between sidebar and canvas, slices 3 and 4 are where it lands.

2. **The sidebar becomes the whole tree.** Assumed from "the current sidebar shows only attended Work and ancestors, so projects look one level deep." Today's attended-only view survives as the `Attended` chip, and the first-run expansion seed keeps the sidebar looking the same. The alternative keeps the sidebar attended-only and puts the tree in the canvas alone, which loses the tree as soon as a Work opens.

3. **A Machine that has never reported blocks all setting aside.** This is the strict reading of "never mistake an unreachable Machine for an empty one." Cost: until that Machine's first reading, every test repository shows. Held readings persist on disk, so this state should be brief. The looser rule sets aside on local evidence and only prints a notice.

4. **Open planned Work alone does not keep a record.** 38 missing temporary repositories on this Machine each hold one open test Task. Treating open Work as activity would keep all of them. Execution evidence (attended Work, Session, Workspace, Run) keeps a record; planning alone does not.

5. **`temporary` as a standing.** It is a path fact reported by the Machine, never a name match. It is only decisive for a temporary checkout that still exists with nothing running in it. Dropping it leaves one such record visible on this Machine today.

6. **`not_selected` ties Desktop's Portfolio to the existing Rust portfolio selection.** Only manual mode counts as evidence. In folder mode, a repository outside the folder stays `current`. Not traced: whether anything else in Desktop already reads `desktop.portfolio.set`.

7. **`bell` replaces the pushpin.** Chosen because Attending decides where checkpoints arrive. The risk is that it reads as "mute notifications". A plain text `Attend` button in the Brief header is the alternative and costs header width.

8. **Unattend copy with no attended ancestor.** The existing help names the ancestor that answers. With no attended ancestor, who receives the checkpoints was not traced in Rust, so no sentence was written for that case. It should come from the wire.

9. **Flow and Checkpoints columns leave the outliner.** Assumed from "keep state labels compact." Both remain in Brief, Workflow and the Waiting popover.

10. **`m` stays the shortcut** and the action is retitled Portfolio. No second shortcut was added.

11. **CLI parity is a follow-up.** `lf work ls --all` keeps listing every root in this PR. The per-Machine standing is in Rust, so the CLI can adopt the fold later.

12. **Waiting counts count Work, the header `● N` counts stops.** A Work with two open checkpoints is 1 in the Portfolio column and 2 in the header.
