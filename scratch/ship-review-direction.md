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
