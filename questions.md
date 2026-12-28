# Assumptions (headless)

1. **An anchor address opens the panels that hide its target and leaves `location.hash` alone.** Passed over: doing nothing for hidden targets (the link silently fails) and rewriting the hash to `#panel:key` (breaks `:target` and anchor history).
2. **The empty hash still resets every group to its default**, so Browser Back to a bare URL and a host clearing its fragment behave as before.
3. **The runtime test runs `PAGE_RUNTIME_JS` in `node` against a hand-written fake DOM** inside `page_tests.rs`, so the `rust` suite runs it whenever `runtime.js` changes. Passed over: a Swift WebKit test (`scripts/test.py` does not run `swift` for `rust/loopflow-definitions/` edits) and building a page first (node cannot parse the HTML, so the build added nothing).
4. **(concept-review) Load and `hashchange` share one rule.** `active` starts as the defaults, so an anchor address means "open what hides this element" in both cases. The `initial` flag and `hashTarget` helper are gone from the plan.
5. **(concept-review) This Task stops at the live document.** A rebuilt or relaunched page at `#anchor` shows defaults plus the anchor's enclosing panels. Following fa3fd8 ship-review 2a. The alternative (in-page links stop taking the address) is `## Deferred findings` 1 in `plan.md`; it changes what the docs promise for `#section` links, so it wants a person's call.
