# LOO-1225 ship-review direction (2026-12-03)

Jack, on Q1 A (where the delivery verbs live):

> i just wonder if land/publish/submit should still be under pr
> right then what is the right group for commit sync publish sync land
> they could be under wt
> and of course the ellision still works to gvive you lf land anyway

Reading: `commit`, `sync`, `publish`, `submit`, `land` move under `lf wt`
(canonical `lf wt land`), beside `create`/`switch`/`prune`/`delete`. Short forms
(`lf land`, `lf commit`) keep resolving through owner elision; docs and Graph
`cmd:` steps keep the short form. Not under `pr`.

Rest of the answers:

> the rst of q1 i approve
(Q1 B–F stay as built.)

> for the skills thing, just stack ontop of the scratch pr and then fix it here
(Q2: stacked on LOO-1229 at b68c5601ee; rename or remove the pr-* skills in this branch.)

> what is land --local? i dont thin ki use it. delete it here.
(Q3: delete `lf land --local`.)

> yeah ship it once thats done
