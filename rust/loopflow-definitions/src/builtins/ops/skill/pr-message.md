Generate a PR title and body for the changes on this branch.

Read the diff against the PR base; don't ask questions.

Write for someone coming back after time away. Name the concrete improvement in the title ("Switch Tasks without losing unfinished input", not "Persist terminal state per Task"), and open the body with 1–2 sentences on what was hard before and what is easier now. Promise only what this PR actually ships.

Then **What changes** — spend words on what the diff can't show: why it's built this way, what shaped it, what runs showed, and what was added to or removed from the model (stored data, public interfaces, commands/views, before/after counts where meaningful) plus real risks or limits. Rewrite around the current diff when scope shifts rather than keeping a diary.

Omit test, lint, and QA counts (CI shows them); keep only untried post-merge checks and what to watch for. Include a short walkthrough when helpful (a real action and what appears, never a test command; note whether you ran it). Link related work as `[Title · Task ID or PR number](URL)` with its relationship (only real URLs; Loopflow adds the Task ID).

Return a structured response with **title** and **body** (Markdown).
