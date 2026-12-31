# Open questions — 24bdcf

## Does a long title push the verb out of the one-line pill?

`NoticePill` is one line on iPhone (two with a Machine diagnostic), tail
truncated, and the subject comes first. An unticketed Work with a long title
and no short name could render as `Rewrite the pairing handshake so a second
Ma…` with no verb and no reason. Before this change the subject was an
identifier or "Work", so this never came up on iPhone.

The plan captures this case deliberately (`notice-long-title-*.png`) and does
not fix it. If the capture shows the verb lost, the options seen so far:

- verb-first copy in `Notice.write` (`Couldn't complete <name>: …`), matching
  `Completed <name>`; shared with Desktop, ~30 assertions, needs infinitive verbs
- middle-truncate the subject only
- allow two lines for write failures

None chosen. Ship-review picked 1a (use `noticeName`) without this evidence on
the table; the screenshot is what should reopen or close it.

## Assumptions taken (reversible)

- Renamed `WorkFeed.change(issue:)` to `name:` and deleted `MobileWorkRow.issue`,
  since nothing in production reads it after the swap. The brief asked only for
  the swap at the sites; if the smaller diff is wanted, keep the label and the
  property and change only the eight arguments.
- "8 sites" in the brief is read as every `row.issue` use in the two files
  (three direct arguments, three `let issue = row.issue` bindings feeding seven
  more calls). All of them change; none is left on the old name.
