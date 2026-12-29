# 91c11c open questions

1. **Forwarded memory writes (`run_here`):** if `repository` differs from
   `sender.repository`, refuse it or overwrite it? Today `directory` is overwritten,
   so the sender's repository silently wins. Assumed: refuse with `ErrorCode::Invalid`
   (matching `check_peer_steer`). A mismatched repository indicates a caller bug,
   and refusing makes it visible rather than silently mutating another repo. Both
   are reversible.
2. **Ambient `memory.add` from a page:** freeze `target: ambient` (and omitted
   `target`) at build to the page's own Work derived from `(checkout.repository,
   checkout.steer)` (canonical `WorkId` for Task/Wave, `repository` for
   Repository/Session, and fail at build if the page's Work is unregistered),
   matching local Desktop behavior today without shipping dead buttons. The
   alternative — "ambient on a served write = repository" — is simpler, but a
   Task page's ambient note would quietly drift up to the repository. Assumed:
   freeze at build (`memory.promote`'s `ambient` stays `"ambient"`, meaning one
   step up).
3. **Which Machine runs a remote page's operation on Desktop:** stays local (same
   as today). Routing to the page's Machine would only matter if memory did not
   sync across Machines. Assumed: memory syncs via plan carriers, so executing on
   the local server keeps the Desktop bridge uniform with zero routing logic.
4. **`Read::MemoryList` (`memory.ls`) in rev 56 vs follow-up:** wire protocol
   already takes an exact-match breaking bump (`55 → 56`). Keeping 91c11c
   writes-only avoids touching `read.rs` / `subscribe_list` / `WorkMemorySheet`
   in this PR, at the cost of a temporary dual `(directory, repository)` on
   `WorkMemoryView` and a future `56 → 57` bump when `memory.ls` moves. Assumed:
   keep writes-only in 91c11c and defer `memory.ls` to a follow-up (see
   `## Deferred findings` in `plan.md`).
5. The loopback grant uses `discover_repo_root` because `working_directory_in` falls back to the parent directory outside Git. Store the verified path with the upload semaphore so an upload grant always has a checkout.
6. For compression, keep the revision 56 wire and read path intact. Use the existing Swift WorkId for the repository throughout memory writes and check typed Rust operations before serializing the grant.
7. If Git discovery fails for a page source, keep the existing cwd fallback for page rendering but leave the repository unset. A memory button should never inherit an unrelated invocation directory's plan.
