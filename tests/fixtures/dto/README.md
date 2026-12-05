# DTO Wire Fixtures

Each `.json` file pins one live wire shape shared across Rust (`rust/loopflow/tests/dto_fixtures.rs`) and Swift (`swift/LoopflowTests/`).

- Zero defaults on wire types (`scripts/check_repo_rules.py` rejects `#[serde(default)]`).
- Required-nullable keys must remain present (`null`, never omitted) so absent keys fail parsing.
- Regenerate `server_schema.json` via `lf server describe --json` and verify with `cargo test -p loopflow --test integration dto_fixtures::` and `ServerProtocolTests`.
