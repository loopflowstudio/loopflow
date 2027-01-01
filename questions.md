# Questions

- **Assumed (concept-review, reversible):** the catalog grid lives in a repo-local page component, `.lf/components/capture-grid/`, instead of a new built-in `.lf-captures` class in `base.css`. Taken because it drops the Rust, docs and help changes and removes the dependency on the installed `lf` version. To reverse: move the two files into `rust/loopflow-definitions/src/builtins/page/components/capture-grid/`.

- **Assumed (implement, reversible)** A relative `LF_BIN` resolves from the caller's directory before switching to the checkout for `lf page build`. An unavailable override fails before Swift starts.
