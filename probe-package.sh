set -eu
unset LOOPFLOW_MIGRATION_ORDER
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
git init -q "$tmp"
mkdir "$tmp/package" "$tmp/out"
git archive "$(git write-tree)" rust/loopflow-storage | tar -x -C "$tmp/package"
probe() {
  CARGO_MANIFEST_DIR="$tmp/$1/rust/loopflow-storage" OUT_DIR="$tmp/out" target/debug/build/loopflow-storage-*/build-script-build > "$tmp/result"
  grep -Fx "cargo:unmerged=$2" "$tmp/result"
}
probe package ""
cmp "$tmp/out/migrations.rs" target/debug/build/loopflow-storage-*/out/migrations.rs
git clone -q --depth=1 --no-checkout "file://$PWD" "$tmp/shallow"
git -C "$tmp/shallow" checkout -q HEAD -- rust/loopflow-storage
git -C "$tmp/shallow" update-ref refs/remotes/origin/main HEAD
file=rust/loopflow-storage/migration-order.txt
cp "$file" "$tmp/shallow/$file"
probe shallow ""
cmp "$tmp/out/migrations.rs" target/debug/build/loopflow-storage-*/out/migrations.rs
sed '$d' "$file" > "$tmp/shallow/$file"
probe shallow "$(tail -1 "$file")"
head -29 "$file" > "$tmp/package/$file"
if probe package "" 2>"$tmp/error"; then exit 1; fi
grep 'git fetch --unshallow.*LOOPFLOW_MIGRATION_ORDER' "$tmp/error" | cut -c1-195
