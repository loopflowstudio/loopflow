# Open questions & headless assumptions (8b004d)

- **`memory.ls` requires `work_id` (assumed).** Across-repository listing stays
  CLI-only since no served client uses it. Reversible: make `work_id` optional
  if Desktop later wants an across-repository view for the repository Work.
- **`repository` + `work_id` on `memory.ls`/`memory.add` (kept).** Redundant
  because a Work implies its repository, but kept for symmetry with #2394
  writes (`memory.{edit,retire,promote}`), store-free `page_grant::granted`
  checks, and peer routing; mismatches return `invalid`.
- **Omitted `target` on Review page `memory.promote` defaults to `null`
  (chosen).** With `target: Option<WorkId>` on the wire, `default_for_schema`
  naturally fills omitted `target` with `null` (promote one step up), matching
  `lf memory promote <id>` and dropping an artificial special-case guard.
  Reversible if explicit `target` is preferred on Review pages.
- **Review page `data-lf` drops legacy `MemoryTarget` tagged objects
  (chosen in concept review).** `page/operations.rs` keeps schema-aligned
  shorthand only (omitted `repository`, omitted `work_id` → page's Work,
  omitted `target` → `null`, human Work addresses resolved via `work::lookup`)
  instead of keeping a pre-schema rewrite shim for `target: {"kind":"…"}`.
  Zero `.page.html` files or skills use the old tagged-object syntax, revision
  57 already requires rebuilding pages, and `memory::Target` shrinks to a
  private 3-variant CLI enum. Reversible: compiler-only input syntax with no
  wire impact.
- **Resolved by probe — `Read::argv` for `memory.ls`:** `lf --work <id> memory
  ls --json [--local] [--retired] [--subscribe]` handles Task, Wave, and
  Repository IDs when run inside the checkout, and `served_reads.rs` runs CLI
  commands from `repo.path()`. No CLI dispatch change needed.
- **Resolved by probe — `StoreError::InvalidAuthority` wire mapping:**
  `Error::written` does not match `StoreError::InvalidAuthority` (falling back
  to `outcome_unknown`), and `service.rs` maps read errors via
  `Error::refused(..., ErrorCode::Unavailable)`. `memory.rs` must convert
  `InvalidAuthority` / `InvalidData` to `Error::new(ErrorCode::Invalid, ...)`
  on both served reads and writes.
- **Desktop screenshots.** The standard screenshot catalog omits the Memory sheet. Captured the mounted `WorkMemoryViewTests` editor fixture with the existing offscreen renderer after deleting its checkout and saving a note. Kept the behavioral test and removed the temporary capture code.
- **Peer reads.** Matched the sole `Read::MemoryList` case directly in `place_peer_read` since no other caller needs a repository accessor. Read and write registration checks share `in_repository`.
- **Compression.** Use the existing work mutation functions directly from the two command matches. This removes the intermediate Change and Scope dispatch while keeping repository authority in storage and personal-note fallback in the CLI. Consolidate the two unreleased memory upgrade notes at revision 57.
- **Sync onto main.** Main already assigns revision 57 to the nullable
  Machine label contract. The combined contract uses revision 58 so a
  revision 57 client cannot negotiate incompatible memory operations.
  Keep the consolidated memory note and the separate Machine label note.
- **macOS CI compile check.** Skip third-party source packaging only in
  `build_xcode_ci.py`. The signed test build is disposable and copies the
  checked-in notices. Ordinary Xcode builds and app packaging still include
  the pinned source archives.
