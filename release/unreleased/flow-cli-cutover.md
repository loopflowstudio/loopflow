## Move repository Flows to `.lf/flows/`

Use `lf flow list` to see which directory Loopflow reads. While `.lf/graphs/`
exists, it takes precedence over `.lf/flows/` and customization is disabled.
Check for stale, ignored copies in `.lf/flows/` before migrating. In manabot
and fantasia, delete the old `.lf/flows/build.yaml` and remove its entry in
`.git/info/exclude` so it neither shadows the builtin nor keeps a new Flow out
of Git. Remove the empty target directory, then run
`git mv .lf/graphs .lf/flows` when the Machines using that checkout have upgraded.

Use `- flow: name` to compose a Flow. Use `- checkpoint` for a stop, or
`- checkpoint: label` for a named stop. To replace `- interactive: explore`,
write `- explore` followed by `- checkpoint`. The stop itself does not run
the Skill. Legacy spellings remain readable for the cutover.

The Loopflow repository's context and trace area now lives in
`.lf/wave/context/`. At cutover, rename the live Work with
`lf work update flow --name context` and rename the corresponding tracker project.
