# Memory uses repository and Work IDs in protocol revision 58

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Revision 58 requires an exact match. Older clients receive
`incompatible`. No SQLite migration is required.

Rebuild interactive browser pages and any native Review pages with memory
buttons using `lf page build`. In `data-lf`, replace tagged memory targets with
a Work address or ID in `memory.add.work_id` or `memory.promote.target`. Omit
the field to save to the page's Work or promote one level up. Compiled
`#lf-page` stamps omit `directory`. Browser loopback derives the checkout
and repository from the served file's canonical path.

Custom clients must send `repository` (`RepositoryId`) in place of `directory`
for memory writes and `memory.ls`. The serving Machine uses the registered
plan even if the checkout folder is missing. Forwarded peer reads and writes
return `invalid` when `repository` differs from the sender's repository.

- Move `local` and `retired` out of `memory.ls.args` and supply `work_id` (`WorkId`).
- Replace `memory.add`'s `target` with `work_id` (`WorkId`).
- Always send `target` on `memory.promote`. Use an ancestor's `WorkId` or
  `null` to promote one level up.
