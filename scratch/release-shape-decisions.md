# Release shape: direction given 2026-12-03

Words as given, apart from any reading of them.

- Streams (Q1): "agreed, repos should declare their own streams and move them"
- Nightlies (Q2), after seeing that Loopflow and kata are nearly alone in cutting numbered releases on a timer while t3code, Capy, OpenCode, Codex and cmux ship separate dated or prerelease builds: "ok, yeah, we need to mvoe to c"
- Earlier, on nightlies: "sure, we should add nightlies. i think that sprobably just a cron (which i could put in lf but also can just be on my machine)"
- Which repository first (Q3): "just move them all at the same time. im not really actively deploying kata, but manabot needs to keep working well and in particular needs to be able to push the paired managym <--> manabot stuff. etude is waht needs the ability to deploy the maitneance"
- Capy: "capy has deployment/vercel integrations which is somewher in this space"

Open: LOO-1220 ship-review answers were "1c 2a 3a"; 1c (lf land onto a maintenance branch inside this PR) was put back as a question and has no second answer.

Later the same day:

- On `dev`: "i actually do this with the dev stream dont i?" then "but i dont even need the release process for that, and notably thats in a certain way like a deploy?"
- Asked whether `lf release` is doing something useful: "is lf release doing something useful at this point? mostly release notes?"
- After the two early-audience shapes were laid out (A: promote a prerelease candidate, as Codex, t3code, Capy, Zed, Rust; B: every release final, a `stable` pointer trails, as Loopflow today and Claude Code): "ok we should move to shape A"
  - This came right after a separate a/b choice (a: shrink `lf release` to notes, check, bump/PR/tag and move publisher, stable and regressions into Loopflow's own scripts; b: keep it all, optional). Read as the release shape, not that choice; the a/b choice has no answer.

- On `lf release` as a whole: "overall, maybe not worth this infrastructuer"; "i am open to just killing lf release entirely … and or at least dramtially shrinking it"
- The question as restated: "what is the simplest way to do releases/deployments for loopflow, manabot, etude, and kata using super standard tools, and of that what belongs as part of the loopflow software factory system, in a similar way to the way that lf has support for diffs and commiting -- things that you do through other tools, but its owrt teh software factory knowing what the way you do it is"
- On moving Loopflow's signing keys into a protected GitHub environment, giving up credential-free CI: "probably worth doing"
- etude's maintenance need, sized against Codex (days-long stabilizing branches) and OpenCode (one old major for months): "in between codex and opencode i tink"
- The rule for what belongs in the factory, completing a draft sentence: "lf doesn't reimplement Git; it knows this repo's way of using it and does the parts only the factory can and automates using it into higher level commands (taht can be cronned or easily invoked by other agents to get end-to-end reliable behavior)"
