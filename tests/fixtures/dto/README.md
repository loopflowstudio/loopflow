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

## Server protocol

For a wire change, raise `REVISION` above the base revision in
`rust/loopflow-execution/src/machine/wire.rs`. Raise `MIN_REVISION` for
breaking changes. Mirror both values in `swift/Loopflow/Services/ServerProtocol.swift`,
then regenerate and verify the schema.

```bash
cargo run -p loopflow --bin lf -- server describe --json > tests/fixtures/dto/server_schema.json
cargo test -p loopflow --lib server::schema::
cargo test -p loopflow --test integration dto_fixtures::
swift test --disable-sandbox --package-path swift --filter ServerProtocolTests
uv run python scripts/check_repo_rules.py
```

Schema descriptions, titles, and examples can change without a bump.
Wire fields named `description` or `title` still count.

The check defaults to `origin/main` and skips the comparison if that ref is
missing. For a stacked branch, pass `--base <parent>`. An explicit base must resolve.
