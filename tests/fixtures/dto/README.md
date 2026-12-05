# DTO Wire Fixtures

```bash
# Live wire fixtures
cargo test -p loopflow --test integration dto_fixtures::

# Target contract fixtures (Rust + headless Swift)
cargo test -p loopflow --test integration dto_fixtures::contract_
swift test --disable-sandbox --package-path swift --filter ContractFixtureTests
```

The `contract_*.json` fixtures pin the target DTOs shared by
`loopflow-model::contract` and Swift. Both test suites round-trip each fixture
and remove keys one at a time to check that decoding fails. Required-nullable
fields encode a value or an explicit `null`. Rust uses `Option::deserialize`
and Swift uses `decode(Type?.self, forKey:)` to enforce their presence.

The other fixtures cover served wire shapes. When a server operation changes,
regenerate `server_schema.json` with `lf server describe --json` and verify
it with `dto_fixtures::` and Swift's `ServerProtocolTests`.
