# 958e9a open questions

Design ran headless; these are assumptions taken, not decisions.

1. **Protocol revision.** Assumed no bump (currently 83, min 82). `pending`
   keeps its key and type; only its text loses the label, as #2559 changed the
   same text without a bump. Cost of mixing versions: new app + old Machine
   shows `Update the guide: a1d142: Completes when…`; old app + new Machine
   shows the sentence with no name. If that is not acceptable, raise `REVISION`
   and `MIN_REVISION` to 84 in `machine/wire.rs` and `ServerProtocol.swift` and
   add `release/unreleased/protocol-84-*.md`.

2. **Long titles.** A title can be far longer than `LOO-12`. If the Notice
   truncates the tail, the wait sentence is what gets cut. Not measured in
   design; the visual check in plan.md decides. Fallback if it reads badly:
   truncate the name in the composer's caller, not the sentence.

3. **Desktop drops the tracker ID from this Notice.** `LOO-12: Completes…`
   becomes `<title>: Completes…`, because Desktop names Work by `displayName`
   everywhere else. Mobile keeps the ID via `noticeName`. The two apps differ
   today in every Notice; this Task follows each, it does not unify them.

4. **`pending` duplicates `completion.sentence`.** Left as a string. Replacing
   it with a `QueuedCompletion` object would be one type for one concept but is
   a wire shape change for a label fix; not proposed here.

5. **Desktop batch.** Completing several waiting leaves posts one Notice, for
   the first in sidebar order. Pre-existing, untouched.
