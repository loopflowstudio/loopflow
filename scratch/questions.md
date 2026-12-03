# LOO-1187 choices made for review

Each is taken in `scratch/plan.md` (Choices made for review); `ship-review` confirms or reverses.

1. **Delete Git plan refs, including the merged, unreleased teammate case.** Two people sharing a plan through the Git remote alone (docs/work.md, #2053; not in v0.16.0) lose it until they share an SSH hub or the hosted hub (LOO-1188) exists. Taken: delete (brief recommends it). Alternative: keep Git refs only where no hub is named, which keeps LWW stamp merging alive. Hard to undo once the code is gone.
2. **Work identity.** Ship review kept the tagged `WorkRef`. A bare identifier waits for LOO-1199.
3. **Repository pairing on a hub.** Ship review chose automatic clone and bind in LOO-1187. The server prepares the hub checkout without changing an existing repository ID. The hand bind remains for repositories without a remote until LOO-1199.
4. **First exchange after naming a hub.** Taken: hub's copy stands; joining Machine sends only records the hub lacks. Alternative: joining Machine's copy on top.
5. **Hub replay.** Ship review chose a high-water mark per repository and sender. A retry keeps the page and sequence, so an already applied edit cannot overwrite an intervening edit.
6. **Minimal Swift DTO decoder updates.** Only wire decoders and compile sites; Desktop UX stays in LOO-1206.
7. **Project memory storage.** The stacked LOO-1145 migration restricted note ownership to repositories, Waves, and Tasks. LOO-1187 widens that constraint in its own additive `work_plan_carrier.sql`, preserving every row and leaving LOO-1145's migration untouched. Reuse the same file for the unsent set.

8. **Creating records and retrying the first read.** The unsent set uses an empty field key to queue a whole record for creation. Edits during its delivery have their own field keys. The first read records that it has reconciled the repository even when some rows were refused, so retrying a Wave collision cannot discard later local edits to already reconciled records.

9. **`lf wave sync` without a tracker.** Taken: it asks the local server's `plan.sync`, like `lf task sync`. Alternative: only `lf task sync` reaches the hub.
10. **Moving from Git refs to a hub.** Taken: two release-note steps (exchange on the old build, install, name the hub at once), no code; the old upgrade section is dropped because no released lf has a hub cursor. Alternative: record edits before any hub is named.
11. **Poll an empty bound checkout.** A repository can receive its first remote record long after an empty first exchange. The worker polls selected repository bindings every 15 seconds and looks for pending fields on planning commits. It reuses one SSH connection for the repositories due in a background pass.
12. **An omitted Task selector exchanges the repository plan.** `lf task sync` works from a bound checkout without a Task. With a selector, it keeps the existing Task receipt and tracker behavior. Lost-field answer flags still require a Task.

13. The hub carries the existing status fields directly. The Rust and Swift wrappers for sharing those fields with Git were internal to this design. The JSON layout stays the same.

14. If the hub and a spoke check out different tracker settings during a cutover, pull the shared configuration and use the existing `lf task sync <id>` to queue and send the local Task to the tracker.

15. **Carrier status shape.** Taken (Pass 5): `hub` directly on `lf repo tracker --json` and the memory reading; `PlanCarriers` deleted in Rust and Swift. Alternative: keep `plan.hub` until LOO-1206.

16. **Checkout reuse.** Reuse a checkout at the hub's destination with the same origin if it has no identity. Leave an existing different identity in place and show the bind command for the spoke. A matching origin alone cannot replace the hub's existing plan.
17. **Order for the added rental work.** Resolve the default hub before routing rentals through it. Verify hub-owned, scoped exchange with ordinary cursor reads before adding held connections and nudges.
18. **Hub identity in readings.** Keep the display name, add the Machine ID, and carry the CLI's formatted hub line to Desktop. A local hub line reads `Hub this Machine.` with zero unsent work.
19. **Order for LOO-1215.** Build tracker delivery after hub-owned rentals and held connections. Use the ordinary plan cursor for tracker events.
20. **By-hand rental location.** `lf ondemand rent` pins the selected hub's Machine ID before sending the paid request. On-demand templates and explicit give-back stay on the Machine that holds the rental. A local hub continues to rent with the invoking shell's credentials.

21. **Rental write fence.** Q21 chose a. A rental reads the whole repository plan, and the hub orders its writes like any other Machine's. Give-back waits for unsent plan records as well as history.
22. **All rental verbs go to the hub.** Taken (review question 2 a): list, add, max, end, login and `--rent` act on the hub's rentals and templates. Alternative: only `rent` goes to the hub, as built in Pass 8a.
23. **Hub carries the whole plan after Pass 10.** Taken (review question 3 a): `CarrierScope` and the tracker-owned refusal are deleted, and the hub clone's config decides the tracker. Alternative: keep the split.
24. **Template commands use the one-hop SSH command path.** `ondemand add`, `list`, `max` and `remove` run locally at the addressed hub. `ondemand rent` keeps using the hub server and its provider account.
25. **The hub records which repository plans a rental opened.** A prepared rental uses a repository binding across restarts. The hub supplies the rental's ordinary plan pages through `plan.replica` and takes its frozen upload and sequence. A missing checkout fails the final drain instead of looking like an empty plan. The placement has no Wave filter.
26. **What a hub-placed run returns.** `lf task run --rent` through a remote hub asks the hub to start the Task (`task.run` over its Machine connection, with the hub's `forward` values) and returns; it does not stream or wait for the Graph. Following it needs the 8d ProxyJump route. Alternative: the laptop waits through the hub.

27. **The hub's claim supplies an execution route.** Use the effective claim's writer to recognize a placement by the selected hub, and require the claim to belong to the same person. Ownership writes still use the local declaration rules. The spoke asks for the route when connecting and keeps it in a private OpenSSH config in the existing per-home temporary directory.
28. **Rental keys.** A direct rental accepts the same default public-key lookup already used by rental creation. Daytona's gateway uses its sandbox lease. Keep that lease in the private config and use the Machine label in relayed probe errors. [Daytona SSH access](https://www.daytona.io/docs/en/ssh-access/)
29. **Graph selection spelling.** Carry the current positional Graph argument, `--from`, and `--agent` through `rental.place`. This needs no CLI parser change.

30. **Plan notifications.** A spoke or rental starts exchanging once it has a bound checkout. One pending `plan.watch` shares each exchange connection and reports the newest local plan sequence as a Machine-wide wake signal. Repository cursors still decide what to exchange. Older servers use the existing slow poll.
31. **Final rental drain.** An explicit give-back can still drain with the Machine server stopped. It opens its own short connection and uses the same per-rental lock as the held exchange.

32. **Answered a: how a Task's pull request reaches the hub's tracker.** Review question 1. a (recommended): the PR (URL, number, Open/Merged/Abandoned) becomes a Task `WorkValue` in plan protocol version 1; the hub derives tracker actions from applied records; spokes keep no tracker queue; the laptop shows a rental's PR with or without a tracker. b: a tracker-intent cargo beside records in the upload, with its own replay and cutover; the plan stays without PRs and the laptop learns of a rental's PR only from Linear. Hard to undo: the field's name and shape once version 1 is released.
33. **Spoke edit vs. Linear edit to one field.** Taken (review question 2 a): hub order decides, no lost line, for edits arriving from another Machine; a Machine that is its own hub keeps the lost-line answer. Alternative: Linear wins and the person is asked wherever they edited, which needs tracker answers routed to the hub.
34. **Tracker commands go to the hub.** Taken (review question 3 a): `lf repo tracker`, `answer` and `lf task sync <id>` act on the hub over the one-hop SSH path; the hub line says first when the hub lacks a tracker sign-in. Alternative: hub line only, `lf --machine mini` for the rest.
35. **Hub looks up a missing provider key in Doppler.** Taken (review question 4 a): environment, else Doppler, as `forward.env` does; the error names the hub and the secret. Alternative: document setting it in the service environment by hand, which puts a secret in a plist.
36. **Split Pass 10 at the PR field.** Build and verify the published PR through the existing full-plan exchange before removing the tracker split. The hub can then derive links from that field when it takes tracker authority. Route operator commands after authority moves.

37. **What the shared PR field means.** Taken (concept review question 1 a, headless): the last PR the Task published, never cleared; a Task that never published omits the field; the first read keeps the field unsent when the hub's record lacks it. While a Task has new unpublished work after a merged or abandoned PR, `lf task list` keeps showing the earlier PR. Alternative b: blank the line when new work starts and rewrite each Task's PR from `task_prs` at the first read. Hard to undo once protocol version 1 is released; nothing has shipped it.
38. **Which PRs the hub tells Linear about.** Taken (concept review question 2 a, headless): only PRs that arrive open, or that change after the hub holds them. Settled PRs learned at cutover send nothing. Miss: a PR opened and merged entirely while mini was unreachable gets no link from lf. Alternative b: re-confirm all, about six requests each, ahead of real edits under one rate budget.

39. **Doppler scope for rental keys.** Taken headless: resolve missing keys from the provider-owning Machine's Loopflow home, shared by create, recovery and give-back. A by-hand rental has no Task checkout to select a project from.

40. **A Wave at the same path is the same Wave** (concept review `d1accd5295` question 1). Taken headless (a): a hub Wave arriving at a path this Machine holds under another id retires the local row in favour of the hub's id and moves its Tasks and notes there; the rename hint and `not_taken` for Waves go. Alternative b: keep refusing and ask for a rename, which gives the person two Waves where they had one. Moves records in a store without asking; hard to undo by hand, but no wire change.
41. **Two Waves connected to one Linear Project on two Machines** (question 2). Taken headless (a): the hub's link stands like any field. Alternative b: stop the exchange for both and name the connect command. Deferred; speculative for one person.

42. **One Linear issue has one Task ID.** Jack Heart amended Q42: “Product code
    assumes every Linear-linked Task already has TaskId::from_issue: no upgrade
    migration, preflight, fencing or old-id lookup in lf.” The stopped laptop and
    mini are rewritten by hand using `scripts/rekey_linear_tasks.py`. The same
    hand-cutover rule applies to Git refs, tracker takeover and `CarrierScope`.
    The script temporarily uses rollback journals to commit both SQLite files
    together, then restores their journal modes.

43. **Enroll repositories when naming a hub.** `lf machine hub` enrolls already
    bound checkouts before it returns. The first replica request enrolls a
    rental's checkout. Carrier enrollment stops local tracker actions.
    Changing the config file while the server is stopped bypasses the command's
    cleanup. In particular, clearing a hub that way can leave an enrollment
    behind until `lf machine hub --clear`.

44. **Tracker status on a spoke.** Read the hub's queue with a bounded SSH
    command and share one polling result per repository across subscriptions.
    Use the spoke's retained Task and Project names and its unsent count.
    A Task sync captures its shared ID before exchange can change its identifier.

45. **Your edit vs. a Linear edit to one field** (concept review `644b956e68`
    question 1). Ship review chose a in LOO-1187: the later edit
    stands on every Machine, one notice line, and the answer commands, flags
    and Desktop buttons go, also for people who never name a hub. b: keep both
    rules and document that a hub-sent edit is never a lost line (done in this
    Task as the interim). c: lost lines everywhere, answered on the hub and
    written back as a plan record. a removes released commands and revisits
    the brief's self-hub tracker line.
46. **Where `lf repo tracker` reads the hub's queue** (question 2). Taken
    headless (a): the server's plan worker saves mini's tracker reading after
    each exchange on the same held connection. The command reads SQLite and
    shows the answer's age at minute resolution from when this Machine saved
    it. A failed refresh keeps the previous answer and its timestamp.
    Alternative b: ask mini on every run (as built under Q44), current but
    waits up to 10 s when mini is unreachable. Reversible; supersedes Q44's
    read path.

47. Acknowledgments identify the frozen upload by repository, hub and sender
    sequence. The spoke and rental can both recover its fields from the saved
    page. The receipt and stored page formats stay at version 1.

48. Show the saved tracker age after a minute (four normal polls), or
    immediately on a failed exchange or queue refresh. Clearing the hub
    reports counts by tracker from the last saved queue.
49. A bare memory list with no ambient Work lists the repository's notes
    across all owners. The reading has no selected Work. Scoped lists and
    launch context keep reading the selected Work and its ancestors.

Pass 11a's held-reply test found that the hub had saved a creation intent
without putting it in the tracker queue. The upload now uses the same queue
writer as the poll for the new Task ID. At 10,000 Tasks, the eligibility read
used the Task's primary key and took about 9 µs in SQLite. The Machine-wide
delivery read used the outbox and plan indexes and took about 4 ms for 10,000
pending records across two repositories.

50. **Notice when a sent tracker edit is replaced** (concept review
    `137b2f714b` question 1). Taken headless as b for Pass 11b: one line in
    `lf repo tracker` and Desktop for a day, nothing to answer, keeping ship
    review's "one notice line". The review recommends a (show nothing):
    54 of 55 lost description lines on the laptop were Linear re-rendering
    the text lf sent. For ship review; dropping the line is a small change.
51. **Queued edit vs. a Linear edit before delivery** (review question 2).
    Taken as a: the queued edit is delivered and stands wherever it was
    typed; Linear's issue history keeps the coworker's value. Matches ship
    review's Q45 a.


52. **A sent field with no saved baseline.** Confirm a matching read. If
    the tracker shows a different value, retire the send. Without a saved
    baseline, the worker cannot establish that it is safe to retry over
    what the tracker holds. An unsent save still goes out.

53. **Rental alias storage.** Write the provider endpoint under the Machine
    home's private SSH directory so the alias survives a restart. The branch
    installs it when it rents a Daytona sandbox. Check old Daytona
    connection settings during the stopped-store cutover.

54. **What mini starts with at the cutover** (concept review `3f4aced2df`
    question 2). Irreversible once the first exchange runs; decided in the
    post-merge cutover, not in this PR. a: mini keeps its 25 November store
    (old non-Linear fields come back). b: set mini's lf home aside, sign in
    again, laptop's plan fills it (the tested path). c (recommended): read
    mini's store first, list Tasks whose non-Linear fields differ from the
    laptop's, then b unless the list is empty.
55. **One name for plan status and "send now"** (question 1). Recommended b,
    `lf repo plan` / `lf repo plan --sync`, as its own Task before the next
    release. Not filed from this headless run.

56. **Tracker queue fixtures.** Only tests read the old pending-field
    projection. They now inspect the queued and sent actions directly, so a
    duplicate send would show up in their assertions.

57. **A bound checkout hides its own earlier Tasks** (QA after compress,
    `/tmp/lfq89`). A third Machine with its own repository id names mini; the
    hub line says to run `lf config repo --bind <mini's id>`. After that, its
    earlier Task reaches mini and the laptop under the shared id, but locally
    keeps the old id: `lf task list` and `lf task list --wave <wave>` omit it,
    and so does the Desktop dashboard query (`selections.rs:163`); `lf wave
    status` and `lf plan board` still show it. Behavior from main's bind
    (#1952 keeps prior ids as locators); this branch now points people at it.
    a: bind moves the old id's Work to the selected id (one id per checkout).
    b: repository-scoped reads take every id locating the checkout. Recommend
    a. Matters for the live cutover if mini's checkout already holds its own
    id: binding the laptop would hide its 533 Tasks from `lf task list`.
