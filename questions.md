# Open questions — a21d45

Assumptions taken headless; each is reversible before implementation.

1. **Keep the click, or reconnect automatically?** Kept the click: a served read (`machine.state`) must not write, and the Task asks for one-click **Reconnect** while `portfolio.set` `relocate` retains write authority.

2. **Scan scope.** Only immediate non-hidden children of `repo_root` (default `~/src`), in both folder and manual modes. Moves outside `repo_root` keep **Locate…**. Scanning the missing path's parent was passed over to avoid statting `~/Documents` / `~/Desktop` and triggering macOS TCC privacy prompts from the server.

3. **Protocol revision 38.** Committed to bumping `REVISION` and `MIN_REVISION` from 37 to 38 (matching #2243 / `a8bf9d672`). Because `RepositoryRegistration` uses `deny_unknown_fields` / `contractFields`, a bump ensures un-updated peers report `incompatible` with the upgrade sentence instead of a raw JSON decode error.

4. **Sentence wording.** `Checkout missing at <old>. Found at <new>.` (two: `Found at A and B.`; three+: `Found at A, B and C.`, matching `task_graph.rs`). Run-start `checkout_missing` refusals stay unchanged in this PR (follow-up).

5. **Multiple candidates.** Rendered as one `Typography.mono` line per canonical path, each with a trailing **Reconnect** button (hidden while **Locate…** or **Remove** is open). Simpler alternative (hiding **Reconnect** when >1 candidate and falling back to **Locate…**) was passed over because the Machine already knows the exact paths and copies are rare enough that inline rows stay quiet.

6. **Removed registrations.** A checkout forgotten with **Remove** reports `standing: "not_selected"` and `found_at: []` because forgetting was deliberate; **Add repo** still reconnects it.

7. **Wire name.** The field is `found_at`, not the Task title's `candidates`, so it matches the sentence (`Found at …`). Rename freely until revision 38 is released.

8. **Discovery settings.** Read config once for manual membership and discovery so both use the same observed file. A hand-written relative `repo_root` has no request directory in `machine.state`, so it resolves from `LF_HOME`. Portfolio writes already save an absolute path. Check that locators are regular files before reading to avoid opening pipes during discovery.

9. **Compression boundary.** Keep ownership of the registration match and the “Found at” suffix in machine state. Run refusals still use the plain missing-checkout sentence. All missing rows at one saved address share the match, including multiple retained IDs with no selected ID.
