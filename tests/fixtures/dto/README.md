# DTO Wire Fixtures

```bash
# Live wire fixtures
cargo test -p loopflow --test integration dto_fixtures::

# Target contract fixtures (Rust + headless Swift)
cargo test -p loopflow --test integration dto_fixtures::contract_
swift test --disable-sandbox --package-path swift --filter ContractFixtureTests
```

Each `.json` file pins one wire shape shared across Rust (`rust/loopflow/tests/dto_fixtures.rs`) and Swift (`swift/LoopflowTests/`). Both suites assert lossless JSON round-trip and decoding failure when required or required-nullable keys are omitted.

- **Live wire fixtures (`*.json` except `contract_*.json`):** pin served `lf --json` DTOs. Regenerate `server_schema.json` via `lf server describe --json` and verify with `dto_fixtures::` and `ServerProtocolTests`.
- **Target contract fixtures (`contract_*.json`):** pin `loopflow-model::contract` and `swift/Loopflow/Models/Contract/` shapes (`work`, `workspace`, `run`, `session`, `execution_overlay`, `machine_reading`, `attention_read`, `config_explain`, `sync`), covering populated records, explicit `null` for required-nullable fields and missing spend, clear-to-inherit setting tombstones, and `MachineReading::Unknown` without a body. `server_schema.json` stays unchanged until each operation is wired to the server.
- Zero defaults on wire types (`scripts/check_repo_rules.py` rejects `#[serde(default)]` across wire DTO directories including `rust/loopflow-model/src/contract`).
- Required-nullable keys must remain present (`null`, never omitted) so absent keys fail parsing in both Rust (`Option::deserialize`) and Swift (`decode(Type?.self, forKey:)`).
