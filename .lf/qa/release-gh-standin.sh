#!/bin/sh
# Stand-in GitHub for LOO-1220 QA: PRs, workflow candidates, releases kept as files in $QA_STATE.
set -eu
[ "$1" != --version ] || { echo 'gh version 2.0.0'; exit 0; }
s="$QA_STATE"
printf '%s\n' "$*" >> "$s/gh.log"
base=''; head_arg=''; previous=''
for arg do
  case "$previous" in --base) base="$arg";; --head) head_arg="$arg";; esac
  previous="$arg"
done
pr_head() { cat "$s/pr-head" 2>/dev/null || true; }
case "$1 $2" in
  'pr list')
    if [ -z "$head_arg" ]; then
      # merged PR metadata for the range: every fix PR merged into $base
      cat "$s/merged-prs-$(echo "$base" | tr / _).json" 2>/dev/null || echo '[]'; exit 0
    fi
    if [ -f "$s/open-pr-$(echo "$head_arg" | tr / _)" ]; then cat "$s/open-pr-$(echo "$head_arg" | tr / _)"; exit 0; fi
    [ "$head_arg" = "$(pr_head)" ] || { echo '[]'; exit 0; } ;;
  'pr create')
    printf '%s' "$base" > "$s/pr-base"
    git branch --show-current > "$s/pr-head"
    echo 'https://example.com/pr/153'; exit 0 ;;
  'pr edit'|'pr ready') exit 0 ;;
  'pr view'|'api graphql'|'pr merge') ;;
  'workflow run')
    for a do case "$a" in tag=*) tag="${a#tag=}";; esac; done
    commit=$(git ls-remote origin "refs/heads/$5" | cut -f1)
    printf '%s' "$commit" > "$s/candidate-commit"
    printf '%s' "$5" > "$s/candidate-branch"
    [ ! -f "$s/candidate-fail" ] || { : > "$s/candidate-failed"; }
    exit 0 ;;
  'run list')
    if [ ! -f "$s/candidate-commit" ]; then echo '[]'; exit 0; fi
    c=success; [ ! -f "$s/candidate-failed" ] || c=failure
    printf '[{"databaseId":84,"headBranch":"%s","headSha":"%s","status":"completed","conclusion":"%s","url":"https://example.com/run/84"}]\n' "$(cat "$s/candidate-branch")" "$(cat "$s/candidate-commit")" "$c"
    exit 0 ;;
  'run download') exit 0 ;;
  'label list') echo 'bug'; exit 0 ;;
  'release view')
    if [ -f "$s/release-$3" ]; then cat "$s/release-$3"; exit 0; fi
    echo 'release not found' >&2; exit 1 ;;
  'release create') echo '{"isDraft":true}' > "$s/release-$3"; exit 0 ;;
  'release edit')
    echo "$*" >> "$s/release-edits"
    echo '{"isDraft":false}' > "$s/release-$3"; exit 0 ;;
  'release list')
    printf '['; first=1
    for f in "$s"/release-v*; do
      [ -f "$f" ] || continue; t="${f##*/release-}"
      latest=false; [ "$t" = "$(cat "$s/latest")" ] && latest=true
      [ $first = 1 ] || printf ','; first=0
      printf '{"tagName":"%s","isLatest":%s,"isDraft":false,"isPrerelease":false,"publishedAt":"2026-01-01T00:00:00Z"}' "$t" "$latest"
    done; printf ']\n'; exit 0 ;;
  *) echo "unexpected gh invocation: $*" >&2; exit 1 ;;
esac
head_branch=$(pr_head)
head=$(git ls-remote origin "refs/heads/$head_branch" | cut -f1)
if [ "$1 $2" = 'pr merge' ]; then
  if [ -f "$s/fail-merge-once" ]; then rm "$s/fail-merge-once"; echo 'GraphQL: Base branch was modified' >&2; exit 1; fi
  tree=$(git show -s --format=%T "$head")
  merged=$(git commit-tree "$tree" -p "$(git ls-remote origin "refs/heads/$(cat "$s/pr-base")" | cut -f1)" -p "$head" -m 'Merge release PR')
  git push origin "$merged:refs/heads/$(cat "$s/pr-base")" >&2
  printf '%s' "$merged" > "$s/merged"; exit 0
fi
case "$*" in
  *LoopflowPrMergeRequestEvents*)
    echo '{"data":{"repository":{"pullRequest":{"timelineItems":{"nodes":[]}}}}}'; exit 0 ;;
  *LoopflowPrChecks*)
    printf '{"head":"%s","commit":"%s","contexts":{"nodes":[],"pageInfo":{"hasNextPage":false,"endCursor":null}}}\n' "$head" "$head"; exit 0 ;;
esac
status=OPEN; merge=null
if [ -f "$s/merged" ]; then status=MERGED; merge="{\"oid\":\"$(cat "$s/merged")\"}"; fi
result=$(printf '{"id":"PR_patch","isMergeQueueEnabled":false,"isInMergeQueue":false,"autoMergeRequest":null,"mergeQueueEntry":null,"mergedAt":null,"number":153,"state":"%s","isDraft":false,"mergeStateStatus":"CLEAN","mergeCommit":%s,"headRefOid":"%s","headRefName":"%s","baseRefName":"%s","url":"https://example.com/pr/153","title":"Release","body":"Release notes","statusCheckRollup":[]}' "$status" "$merge" "$head" "$head_branch" "$(cat "$s/pr-base")")
case "$1 $2" in
  'pr list') printf '[%s]\n' "$result" ;;
  'pr view') printf '%s\n' "$result" ;;
  'api graphql') printf '{"data":{"repository":{"mergeCommitAllowed":true,"squashMergeAllowed":true,"rebaseMergeAllowed":true,"pullRequest":%s}}}\n' "$result" ;;
esac
