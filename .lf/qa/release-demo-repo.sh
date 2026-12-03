#!/bin/sh
# Build a fresh demo repository: v0.5.2, release/v0.5 with a fix, main at v0.6.0 plus one commit.
set -eu
Q=/tmp/lf-qa-1220
rm -rf $Q/repo $Q/origin.git $Q/state $Q/home $Q/lfhome
mkdir -p $Q/state $Q/home $Q/lfhome
echo v0.6.0 > $Q/state/latest
echo '{"isDraft":false}' > $Q/state/release-v0.5.2
echo '{"isDraft":false}' > $Q/state/release-v0.6.0
git init -q --bare -b main $Q/origin.git
git init -q -b main $Q/repo && cd $Q/repo
git config user.name jack; git config user.email jack@example.com
git remote add origin $Q/origin.git
printf '{"name":"demo","version":"0.5.2"}\n' > package.json
cat > publisher.sh <<'P'
#!/bin/sh
set -eu
echo "publisher $1 LF_RELEASE_BRANCH=$LF_RELEASE_BRANCH head=$(git rev-parse --short HEAD)" >> "$QA_STATE/hooks.log"
case "$1" in
  check) exit 0 ;;
  prepare) mkdir -p "$7"; printf '{}\n' > "$7/candidate.json" ;;
  publish)
    "$QA_LF" repo release publish "$3" --notes RELEASE_NOTES.md
    "$QA_LF" repo release publish "$3" --finalize ;;
  *) exit 1 ;;
esac
P
mkdir -p .lf
cat > .lf/config.yaml <<'C'
release:
  targets:
    default:
      workflow: release.yml
      completion: github-release
      verify: ['echo "verify LF_RELEASE_BRANCH=$LF_RELEASE_BRANCH fix=$(test -f fix.txt && echo yes || echo no)" >> "$QA_STATE/hooks.log"']
      prepare: ['echo "prepare LF_RELEASE_BRANCH=$LF_RELEASE_BRANCH" >> "$QA_STATE/hooks.log"']
      publisher: [sh, publisher.sh]
C
git add -A; git commit -qm "Release 0.5.2"; git tag v0.5.2
git checkout -qb release/v0.5
echo "Backported fix" > fix.txt; git add -A; git commit -qm "Fix retry backoff (#142)"
FIX=$(git rev-parse HEAD)
git push -q origin release/v0.5 v0.5.2
git checkout -q main
printf '{"name":"demo","version":"0.6.0"}\n' > package.json; git add -A; git commit -qm "Release 0.6.0"; git tag v0.6.0
echo new > main-only.txt; git add -A; git commit -qm "Develop on main (#143)"
MAIN=$(git rev-parse HEAD)
git push -q origin main v0.6.0
git remote set-head origin main 2>/dev/null || git symbolic-ref refs/remotes/origin/HEAD refs/remotes/origin/main
printf '[{"number":142,"title":"Fix retry backoff","mergeCommit":{"oid":"%s"}}]\n' "$FIX" > $Q/state/merged-prs-release_v0.5.json
printf '[{"number":143,"title":"Develop on main","mergeCommit":{"oid":"%s"}}]\n' "$MAIN" > $Q/state/merged-prs-main.json
echo "fix=$FIX main=$MAIN"
