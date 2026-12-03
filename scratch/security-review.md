# Maintenance release security review

## Finding

Resolved in `10734cccfb`. A unit test checks the heads for both branch names.

**High. Two branches can claim the same open release PR.**
`rust/loopflow-execution/src/ops/release.rs:1343` flattens the branch name
into the generated head. Git accepts both `release/v0.5` and `release-v0.5`,
and both produce `release-default-v0-5-3-on-release-v0-5`. If both branches
need the same version and one has a pending release PR, `find_release_pr`
at line 2844 selects it by head. The open-PR path at line 1157 can arm it
against the other branch. The ancestry check can stop publication after
that branch has already moved. A pushed head without a PR can also be reused by
`create_named_worktree` in `rust/loopflow-execution/src/git/worktrees.rs:1794`.

Include a digest of the exact normalized branch in the head for branches
other than the default branch. Keep the existing default-branch head.
Extend the CLI fixture with the two colliding names at the same version.
Leave one PR open, release the other branch, and assert that the first PR
is never armed and its base ref stays put.

## Traced paths

- Branch input is normalized and checked by Git. The fetch refspec uses
  fully qualified refs, and Git and GitHub receive the branch as separate
  arguments to the selected repository's existing remote and login.
- The configured release hooks receive the branch in `LF_RELEASE_BRANCH`.
  Hook shell text has no branch interpolation. Publisher commands take
  an argument vector and receive the same environment value. The selected
  checkout supplies the scripts that run with the release host's access.
- PR metadata is filtered by merge-commit membership in the selected Git
  range. The notes agent receives bounded JSON with the branch and selected
  history through the existing temporary-file path.
- Ancestry is checked before candidate verification, publisher preparation,
  and tagging. The maintenance fixture exercises a tag from another branch,
  the separate open PR on main, hook inputs, and unchanged GitHub Latest.
