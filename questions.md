# Assumptions (LOO-1122)

- **Included sibling Cargo invocations in the release package builder:** in addition to `native-packages` ("Build package binaries") in `.github/workflows/package-build.yml`, added `--locked` to the `acceptance` job's `cargo test` in the same workflow and to `scripts/release-loopflow.py`'s local `cargo build --release --bin lf` fallback (when `LF_RELEASE_BINARY` is unset). Both are reversible one-line additions in the same release-building surface.
- **Left SwiftPM (`swift build -c release`) and non-release `ci.yml` Cargo commands unchanged:** SwiftPM lockfile enforcement (`--only-use-versions-from-resolved-file`) is a separate toolchain surface not covered by LOO-1122, and `ci.yml` already checks `cargo fetch --locked` in `python-test`.
- Kept the existing LF_RELEASE_BINARY lookup during compression. Packaging copies lf from the supplied path’s directory, and CI supplies package/lf.
