# DTO Wire Fixtures

```bash
# Live wire fixtures
cargo test -p loopflow --test integration dto_fixtures::

# Target contract fixtures (Rust + headless Swift)
cargo test -p loopflow-model --lib contract::
swift test --disable-sandbox --package-path swift --filter ContractFixtureTests
```

The `contract_*.json` fixtures pin the target DTOs shared by
`loopflow-model::contract` and Swift. Both test suites round-trip each fixture
and remove keys one at a time to check that decoding fails. Required-nullable
fields encode a value or an explicit `null`. Rust uses `Option::deserialize`
and Swift uses `decode(Type?.self, forKey:)` to enforce their presence.

The other fixtures cover served wire shapes.

## Server protocol schema (`server_schema.json`)

When a server operation's wire shape changes, raise `REVISION` (and
`MIN_REVISION` when breaking) in `rust/loopflow-execution/src/machine/wire.rs`
and the matching `ServerProtocol.revision` / `minRevision` in
`swift/Loopflow/Services/ServerProtocol.swift`, regenerate `server_schema.json`,
and verify the contract:

```bash
cargo run -p loopflow --bin lf -- server describe --json > tests/fixtures/dto/server_schema.json
cargo test -p loopflow --lib server::schema::
cargo test -p loopflow --test integration dto_fixtures::
swift test --disable-sandbox --package-path swift --filter ServerProtocolTests
uv run python scripts/check_repo_rules.py
```

`scripts/check_repo_rules.py` compares the normalized wire shape and
`x-revision` in `server_schema.json` against `--base` (default `origin/main`;
CI passes the merge group's `base_sha` so two queued pull requests cannot share
one revision number). A wire-shape change whose `x-revision` is not strictly
greater than the base fails with the two revision numbers, the files to update,
and the regeneration command:

```text
$ uv run python scripts/check_repo_rules.py
Repository rule violations:
- tests/fixtures/dto/server_schema.json changes the wire shape without bumping x-revision above origin/main (52 <= 52); bump REVISION/MIN_REVISION in rust/loopflow-execution/src/machine/wire.rs, revision/minRevision in swift/Loopflow/Services/ServerProtocol.swift, and regenerate with `cargo run -p loopflow --bin lf -- server describe --json > tests/fixtures/dto/server_schema.json`
```

Edits limited to schema-level `description`, `examples`, `x-result-example`, or
`title` pass without a revision bump; wire properties named `description` or
`title` are still checked. Pass `--base <ref>` to check a stacked branch against
its parent before the parent merges.
An explicit base must resolve. A clone without `origin/main` skips the
revision check when you omit `--base`.
