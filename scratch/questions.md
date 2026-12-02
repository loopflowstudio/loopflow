# Open questions

1. Three stored `flow` notes still say committed `MEMORY.md` is Wave memory:
   `mem_e1fc38b69d96483cb17119955d456f9e` ("Wave memory remains committed
   `.lf/wave/<name>/MEMORY.md`"), `mem_9403fa2f0c81448fb17437e92a4eee7d`
   ("Only committed `MEMORY.md` crosses a branch or machine boundary") and
   `mem_bdfc0db336bd4c5393bb4f94c485e709` ("`.lf/wave/<name>/MEMORY.md` is the
   whole durable memory"). `runtime` note `mem_76ad03f3061241de921783f20e135277`
   links `[Release memory](release/MEMORY.md)`, now a dead relative link. The
   migration kept wording unchanged and these are decisions, so QA left them;
   `lf memory edit` or `retire` them if the decisions are superseded.
   Commit-pinned references (`<sha>:.lf/wave/…/MEMORY.md`) still resolve.
