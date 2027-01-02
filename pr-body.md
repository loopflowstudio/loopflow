Before, the Machine put the Work label into a queued completion's `pending` reply, so Desktop and Mobile showed that string as-is and couldn't shorten it to fit a Notice. Now the Machine sends only the wait sentence, and each surface adds the Work name it can fit.

## What changes

- `pending` on `TaskCompleted` now holds only the wait sentence, matching `WorkExecution.completion.sentence`. It was `<label>: <sentence>`. It is still `null` once completed. The field name is unchanged, so any client that displays `pending` raw will now show a shorter string.
- `lf work complete` prints the same plain-text line as before (`LOO-12: Completes when PR #1979 merges`). In `--json`, `pending` is now the bare sentence.
- Desktop's waiting Notice names the Work with its short name or title, for example `Resume after sleep: Completes when PR #1979 merges`. Before, it showed the Machine's label.
- Mobile's waiting Notice uses the row's short name, then tracker identifier, then title. Names over 40 characters are cut to 40 and end in an ellipsis, so the sentence and **Undo** fit in three lines.
- Notice text is no longer capped at three lines at Dynamic Type sizes above Large. At those sizes the sentence was cut off before it said what happened.
- Docs for the server, surfaces, and Work guides now describe the bare-sentence `pending` and the client-side name.

Risks and limits:
- There is no protocol revision bump. An old app against a new Machine shows the sentence without a name; a new app against an old Machine shows the name twice over (`<name>: <label>: <sentence>`). Both last for one six-second Notice.
- The 40-character cut is a fixed number, not measured per font. Very wide names at large sizes can still wrap tall.
- Desktop falls back to the title when a Work has no short name, and that title can be long.

Walkthrough (seen in fixture screenshots): complete a leaf whose PR is open. Desktop keeps it open and selected, and the Notice reads `Resume after sleep: Completes when PR #1979 merges`.

Not yet checked after merge: Mobile at the largest accessibility sizes with long names, on a device. Watch the Mobile feed's Notice height and how older clients display `pending` against new Machines.

## User interface changes

- Commands: None.
- Views: Desktop's waiting Notice text gains the Work name prefix. Mobile's waiting Notice gains the name prefix with a 40-character cut, and it wraps past three lines at Dynamic Type sizes above Large. Both deliver 958e9a.

## Model changes

No stored-model change: the diff touches no migration or storage file.
