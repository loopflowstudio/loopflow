`RoadmapTask` JSON rows no longer include `selection_states`. Scripts that read
`selection_states` should read `lifecycle`, `section`, and `breakpoint_arrival`
on the Task row, and `availability` or `program_status` on `lf session ls --json`
for Session readiness. No protocol revision or app upgrade step is required.
