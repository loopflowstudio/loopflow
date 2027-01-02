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

## Implementation choices

- Create each prompt subdirectory non-recursively so checkout removal between the root check and mkdir cannot recreate the checkout. Reuse this on context manifest cache misses. Return io::Result from write_prompt_log to preserve NotFound until the calling boundary.
- Git current_branch maps all unsuccessful symbolic-ref commands to detached HEAD. Validate a mismatched checkout with absolute_git_dir before suggesting removal. Reuse the existing PR mutation lock's absolute_git_dir result during completion to avoid a second Git process.

## Compression

- Reproduce the old cleanup blocker with three real failures, the threshold for a person to see it, instead of seeding one Machine's failure count in SQL. Keep the checks for backoff, files left in place and retirement on the first sweep.
