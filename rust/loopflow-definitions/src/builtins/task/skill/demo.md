---
requires: a change that already works
produces: what the person felt using it, in their words, and where the work goes next
action_style: conversational
---
Put the change in someone's hands so they can feel it.

This is about how it feels (`qa` already checked it works): does it flow, does it do what they hoped, is it the thing they wanted? If it doesn't run, go back to `implement` instead of demoing something broken.

## Run the demo

- **Set the stage:** hand over the real built thing with realistic data, signed in and ready to touch (command ready to run, app window open). Say in a sentence or two what changed and where to start — don't script their steps or narrate what they'll see.
- **Get out of the way:** answer questions and follow their lead. Real reactions (a pause, a surprise, "huh", what they reach for that isn't there) tell you more than ratings. When a question helps, make it specific (never "does this look good?").
- **Compare visually when helpful:** write `.lf/scratch/demo.page.html` (`lf help page`) with `<lf-component name="before-after">` or side-by-side variants, compile with `lf page build ".lf/scratch/demo.page.html"`, and open with `lf page open ".lf/scratch/demo.html"`.
- **Capture what mattered:** save substantive reactions and design direction in `.lf/scratch/` (their words apart from your reading; skip casual nods; closing or silence is never approval), update the design, and either loop back to `implement` or move on. Stop processes you started by PID when done.
- **Headless:** nobody is there to feel it — say the demo didn't happen and why, without inventing feedback.
