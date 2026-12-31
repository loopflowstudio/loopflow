# Open questions — e37833

1. **Line limit decided from arithmetic, not a render.** The brief says to
   capture a narrow Desktop refusal and unify to three lines "if 1 line clips".
   CoreText measurement puts realistic refusals at 779–876 pt against 772 pt of
   text room at the 840 pt minimum Work window, so the plan commits to a shared
   `.lineLimit(3)`. Assumption: the rendered capture in slice 1 agrees. If it
   shows no clip at 840 pt, the Work Memory window (min 550 pt) still clips, so
   the limit change stands either way.

2. **Hold applies to every event Notice, including short confirmations with an
   action ("Completed X · Undo").** Taken as the simpler option: no predicate
   for "long enough to need a hold". Effect: resting the pointer on an Undo
   Notice keeps it up until the pointer leaves. Reversible by restoring a
   condition in `NoticeHold`.

3. **Other Desktop windows change too.** `NoticePill` is shared, so Settings,
   Repositories and Work Memory Notices also wrap to three lines. Only the Work
   window gets a new capture; the others are not separately captured.
