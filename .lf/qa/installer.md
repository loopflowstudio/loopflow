Read when the change touches `release/install.sh`, `lf install` or what an install places, records or schedules.

# Never on this Mac

Do not run `release/install.sh`, `lf install` or `lf install promote` on the
Machine, even with `HOME`, `LF_HOME` and `LF_INSTALL_DIR` isolated: a pre-fix
candidate once replaced the real `/Applications/Loopflow.app` that way. Use a
Linux container (below) or a rental. The macOS app half (DMG, `/Applications`,
`--cli-only` pairing line) stays with the shell suite and CI.

# Linux container on colima

Docker Desktop is usually stopped; colima is installed. Start it, and always
pass `--context colima` instead of `docker context use` (that changes the
person's default context):

```bash
colima start --cpu 8 --memory 16 --vm-type vz --mount-type virtiofs --mount /Users/jack/src:w
```

Build the branch `lf` for linux/arm64 in `rust:1-bookworm`. In a shallow
checkout whose `rust/loopflow-storage/migration-order.txt` trails
`origin/main` (or on a branch with an unmerged migration), `build.rs` reads
only the packaged file and orders unlisted slugs by name; write the full order
on the host and pass it:

```bash
uv run python -c "import sys; sys.path.insert(0,'scripts'); from pathlib import Path; import check_migrations as m; print('\n'.join(m.Catalog.of_checkout(Path('.')).slugs()))" > .lf/scratch/qa-migration-order.txt
W=$PWD; docker --context colima run --rm -v $W:$W -v /Users/jack/src/loopflow/.git:/Users/jack/src/loopflow/.git:ro \
  -v lf-qa-target:/target -v lf-qa-cargo:/usr/local/cargo/registry -e CARGO_TARGET_DIR=/target \
  -e LOOPFLOW_MIGRATION_ORDER=$W/.lf/scratch/qa-migration-order.txt -w $W rust:1-bookworm \
  sh -c 'git config --global --add safe.directory "*"; cargo build -p loopflow --bin lf'
```

Run installs in `ubuntu:24.04`: release binaries need glibc 2.39, and
bookworm's 2.36 makes every candidate fail preflight. Mount the checkout at
`/src:ro` and the target volume, `useradd -m qa`, and drive everything as that
account (`docker exec -u qa -e HOME=/home/qa`) so `id -un` names a real home.
`sh /src/release/install.sh` as `qa` is a real first install (cron schedule
included); `/target/debug/lf install promote --cli-target ~/.local/bin/lf`
makes the branch build the main install and moves the store past every
release, which is the state the store-ahead refusals need.

Snapshot the main account before and after a sandboxed run: `readlink
~/.local/bin/lf`, `find ~/.lf -newer <mark>`, `crontab -l`, `ls ~/.lf-machine`,
and the `lf server run` PID. `pgrep -f` matches the `bash -lc` wrapper too;
read the PID from `ps`.
