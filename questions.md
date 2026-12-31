# Open questions — a2db7a

## 1. The plan departs from the brief's mechanism

Brief, quoted: "Return a per-parent refusal sentence from recorded PR phase in
work.completion so Desktop posts the Notice immediately without asking a moot
question."

The plan keeps the outcome (no moot question, a Notice) and changes the
mechanism: the preview uses the recorded phase only to stop asking; the
sentence comes from `work.complete`, which reads GitHub fresh.

Why: nothing reconciles PR phase in the background. A PR merged by GitHub
auto-merge or in the browser stays recorded open until a command reconciles
it. A Notice built from the recorded phase would tell someone who just merged
that the PR has not merged, and Desktop would never send the write that
corrects the record. Today the sheet path heals this; the brief's mechanism
would lose that.

Cost of the plan's version: the Notice arrives after one write round trip
that includes one GitHub REST read, instead of straight from the preview.

To take the brief literally instead: add
`CompletionPreview.refused: Vec<{ work: Work, sentence: String }>`, move
`completion_refusal` into `loopflow-storage` so the snapshot can build it,
mirror it in Swift, pin fixtures, bump to revision 68, and have Desktop post
the sentence and skip the write. Only sound if the preview also reconciles
those parents first, which gives up "one snapshot, no GitHub".

Concept review (2026-12-31) agrees with the plan. Live store: 125 open parents
with open children; 123 have no PR row, 2 are recorded merged, 0 are recorded
unmerged. A parent is only in this state between publish and merge, so the
person clicking Complete has most likely just merged it. That is the case a
recorded sentence gets wrong.

Assumption taken: write-confirmed refusal, no wire change.

## 2. Notice copy doubles up

`<title> couldn't be completed: Task <label> cannot complete: its pull request has not merged; merge it or abandon the Task`

It reads this way today when the refusal arrives after the sheet. The sentence
is shared with the CLI, `lf status` and retirement. Left as is; judge it on
the rendered screenshot.

## 3. Bare CLI completion loses the open-children tree in this case

`lf work complete P` on a parent with an unmerged PR now prints the PR
sentence and not the tree with both `--children` choices. The tree shows on
the next attempt, after the merge. Assumed acceptable: same moot question.

## 4. Retrying a pending leaf after a child arrives

Keep the existing request untouched and refuse the retry as a parent. Check
for open children in the request transaction before reusing a pending ID.
The Run end path ignores the return value, and the explicit completion path
already refused in this case before reaching the transaction.
