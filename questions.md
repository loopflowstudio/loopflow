# Questions

## Assumptions taken in plan review (reversible)

1. **A recorded checkout path with no `.git` entry retires silently instead of holding for a person.**
   The first draft held all four live rows as `needs_person` until someone deleted directories that
   LaunchAgents keep rewriting. Taken: retire the row, leave the directory. Reverse by routing the
   no-`.git` case to `wt::non_git_checkout` in `retire_missing_checkout`.
2. **Steers are no longer copied to `.lf/prompts/*-steer.md`.** The hook cites
   `lf session steers <session> --source <id>`. Reverse by restoring the `write_prompt_log` call in
   `steer::render`; anything that reads steer files from `.lf/prompts` as delivery evidence would
   need the store instead.
