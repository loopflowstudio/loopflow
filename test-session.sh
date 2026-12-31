set -e
unset $(env | grep '^LF_' | cut -d= -f1)
cargo test -p loopflow-execution --lib cards_and_machine_follow_the_same_live_workspace < /dev/null
cargo run -p loopflow --bin lf -- server describe --json > .lf/scratch/schema.json
cp .lf/scratch/schema.json tests/fixtures/dto/server_schema.json
LOOPFLOW_TEST_LF="$PWD/target/debug/lf" cargo test -p loopflow --test integration dto_fixtures::session_workspace < /dev/null
