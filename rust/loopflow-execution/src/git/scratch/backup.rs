//! The last published snapshot of a branch's working notes lives on origin.
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Seek, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use anyhow::{ensure, Context};

use super::{
    checked_path, snapshot_paths, snapshot_target, tracked_paths, untracked_files, DIRECTORY,
    ENTRY_LIMIT,
};
use crate::git::{
    commit_tree, current_branch, get_default_branch, git_stdout, git_stdout_inheriting, has_origin,
    run_git, run_git_inheriting, successful_output, successful_stdout,
};
use crate::machine::files::{open_file, parent_directory};

const PREFIX: &str = "refs/lf/scratch";
const FETCH_REFS: &str = "+refs/lf/scratch/*:refs/lf/scratch/*";

pub(crate) fn back_up(checkout: &Path) {
    if let Err(error) = push_snapshot(checkout) {
        tracing::warn!(path = %checkout.display(), error = %error, "scratch backup failed");
    }
}

pub(crate) fn restore_if_empty(checkout: &Path, fetch: bool) {
    if let Err(error) = restore_snapshot(checkout, fetch) {
        tracing::warn!(path = %checkout.display(), error = %error, "scratch restore failed");
    }
}

/// Include the side refs in the ordinary Task fetch when possible.
pub(crate) fn fetch_refs(repo: &Path) -> Result<(), crate::error::GitError> {
    let args = [
        "fetch",
        "--prune",
        "origin",
        "+refs/heads/*:refs/remotes/origin/*",
    ];
    let with_scratch = ["fetch", "--prune", "--atomic", args[2], args[3], FETCH_REFS];
    match git_stdout(repo, &with_scratch) {
        Ok(_) => Ok(()),
        Err(error) => {
            git_stdout(repo, &args)?;
            tracing::warn!(path = %repo.display(), %error, "scratch fetch failed");
            Ok(())
        }
    }
}

fn checkout_ref(checkout: &Path) -> anyhow::Result<Option<String>> {
    let Some(branch) = current_branch(checkout)? else {
        return Ok(None);
    };
    if branch == get_default_branch(checkout)? || !has_origin(checkout)? {
        return Ok(None);
    }
    Ok(Some(format!("{PREFIX}/{branch}")))
}

fn local_tip(checkout: &Path, reference: &str) -> anyhow::Result<Option<String>> {
    let output = run_git(checkout, &["rev-parse", "--verify", "--quiet", reference])?;
    Ok(output.status.success().then(|| output_id(&output.stdout)))
}

fn output_id(stdout: &[u8]) -> String {
    String::from_utf8_lossy(stdout).trim().to_owned()
}

fn noninteractive(command: &mut Command) {
    command
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "Never")
        .env("LC_ALL", "C");
}

fn remote_git(checkout: &Path, args: &[&str]) -> Result<Output, crate::error::GitError> {
    let mut configured = vec!["-c", "http.lowSpeedLimit=1", "-c", "http.lowSpeedTime=30"];
    configured.extend_from_slice(args);
    run_git_inheriting(checkout, &configured, &noninteractive)
}

fn fetch_ref(checkout: &Path, reference: &str) -> anyhow::Result<()> {
    let previous = local_tip(checkout, reference)?;
    let refspec = format!("+{reference}:{reference}");
    let args = [
        "fetch",
        "--no-tags",
        "--no-write-fetch-head",
        "--refmap=",
        "origin",
        &refspec,
    ];
    let output = remote_git(checkout, &args)?;
    let missing = format!("fatal: couldn't find remote ref {reference}");
    if String::from_utf8_lossy(&output.stderr)
        .lines()
        .any(|line| line == missing)
    {
        if let Some(previous) = previous {
            git_stdout(
                checkout,
                &["update-ref", "--no-deref", "-d", reference, &previous],
            )?;
        }
        return Ok(());
    }
    successful_output(&args, output)?;
    Ok(())
}

fn push_snapshot(checkout: &Path) -> anyhow::Result<()> {
    let Some(reference) = checkout_ref(checkout)? else {
        return Ok(());
    };
    let mut tip = local_tip(checkout, &reference)?;
    let paths = untracked_files(checkout)?;
    if paths.is_empty() && tip.is_none() {
        return Ok(());
    }
    let tree = snapshot_tree(checkout, &paths)?;
    if !publish_tree(
        checkout,
        &reference,
        &tree,
        tip.as_deref(),
        paths.is_empty(),
        true,
    )? {
        fetch_ref(checkout, &reference)?;
        tip = local_tip(checkout, &reference)?;
        publish_tree(
            checkout,
            &reference,
            &tree,
            tip.as_deref(),
            paths.is_empty(),
            false,
        )?;
    }
    Ok(())
}

/// Return false when the caller should refresh a stale lease.
fn publish_tree(
    checkout: &Path,
    reference: &str,
    tree: &str,
    tip: Option<&str>,
    empty: bool,
    retry: bool,
) -> anyhow::Result<bool> {
    if let Some(tip) = tip {
        let previous_tree = git_stdout(checkout, &["rev-parse", &format!("{tip}^{{tree}}")])?;
        if tree == previous_tree.trim() {
            return Ok(true);
        }
    } else if empty {
        // The stale ref was deleted on origin while this checkout was open.
        return Ok(true);
    }
    let commit = commit_tree(checkout, tree, tip, "Back up checkout notes")?;
    let lease = format!("--force-with-lease={reference}:{}", tip.unwrap_or(""));
    let refspec = format!("{commit}:{reference}");
    let args = [
        "push",
        "--porcelain",
        "--no-verify",
        "--no-follow-tags",
        &lease,
        "origin",
        &refspec,
    ];
    let output = remote_git(checkout, &args)?;
    if retry
        && !output.status.success()
        && String::from_utf8_lossy(&output.stdout)
            .lines()
            .any(|line| line.ends_with("\t[rejected] (stale info)"))
    {
        return Ok(false);
    }
    successful_output(&args, output)?;
    let missing = "0".repeat(commit.len());
    git_stdout(
        checkout,
        &[
            "update-ref",
            "--no-deref",
            reference,
            &commit,
            tip.unwrap_or(&missing),
        ],
    )?;
    Ok(true)
}

fn snapshot_tree(checkout: &Path, paths: &[PathBuf]) -> anyhow::Result<String> {
    let directory = tempfile::tempdir()?;
    let index = directory.path().join("index");
    let checkout_dir = File::open(checkout)?;
    let mut inputs = tempfile::tempfile()?;
    // Git reopens filenames. Give it private copies so an edit cannot swap a
    // note for a symlink between scanning the checkout and hashing its bytes.
    for (number, path) in paths.iter().enumerate() {
        let (parent, name) = parent_directory(&checkout_dir, &Path::new(DIRECTORY).join(path))?;
        let mut source = open_file(&parent, &name)?;
        ensure!(
            source.metadata()?.is_file(),
            "scratch path {} is not a file",
            path.display()
        );
        let name = number.to_string();
        io::copy(
            &mut source,
            &mut File::create(directory.path().join(&name))?,
        )?;
        writeln!(inputs, "{name}")?;
    }
    inputs.rewind()?;
    let args = ["hash-object", "-w", "--no-filters", "--stdin-paths"];
    let ids = successful_stdout(
        &args,
        Command::new("git")
            .arg("--git-dir")
            .arg(crate::git::absolute_git_dir(checkout)?)
            .current_dir(directory.path())
            .args(args)
            .stdin(inputs)
            .output()?,
    )?;
    ensure!(
        ids.lines().count() == paths.len(),
        "missing scratch blob hashes"
    );
    let mut entries = tempfile::tempfile()?;
    for (id, path) in ids.lines().zip(paths) {
        write!(entries, "100644 {id}\t")?;
        entries.write_all(path.as_os_str().as_encoded_bytes())?;
        entries.write_all(b"\0")?;
    }
    entries.rewind()?;
    let args = ["update-index", "-z", "--index-info"];
    successful_output(
        &args,
        Command::new("git")
            .current_dir(checkout)
            .args(args)
            .env("GIT_INDEX_FILE", &index)
            .stdin(entries)
            .output()?,
    )?;
    let tree = git_stdout_inheriting(checkout, &["write-tree"], &|command| {
        command.env("GIT_INDEX_FILE", &index);
    })?;
    Ok(tree.trim().to_owned())
}

fn is_empty(root: &Path) -> io::Result<bool> {
    match fs::read_dir(root) {
        Ok(mut entries) => Ok(entries.next().transpose()?.is_none()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(error),
    }
}

fn restore_snapshot(checkout: &Path, fetch: bool) -> anyhow::Result<()> {
    let root = checked_path(checkout)?;
    if !is_empty(&root)? {
        return Ok(());
    }
    let Some(reference) = checkout_ref(checkout)? else {
        return Ok(());
    };
    if fetch {
        fetch_ref(checkout, &reference)?;
    }
    let Some(snapshot) = local_tip(checkout, &reference)? else {
        return Ok(());
    };
    let args = ["ls-tree", "-rtz", &format!("{snapshot}^{{commit}}")];
    let tree = successful_output(&args, run_git(checkout, &args)?)?;
    let mut files = Vec::new();
    for (index, entry) in tree
        .strip_suffix(b"\0")
        .unwrap_or(&tree)
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty())
        .enumerate()
    {
        ensure!(
            index < ENTRY_LIMIT,
            "backup has more than {ENTRY_LIMIT} scratch entries"
        );
        let mut fields = entry.splitn(2, |byte| *byte == b'\t');
        let metadata = fields.next().context("missing scratch tree metadata")?;
        let path = fields.next().context("missing scratch tree path")?;
        if let Some(id) = metadata
            .strip_prefix(b"100644 blob ")
            .or_else(|| metadata.strip_prefix(b"100755 blob "))
        {
            let id = std::str::from_utf8(id)?;
            files.push((Path::new(OsStr::from_bytes(path)), id));
        }
    }

    let tracked = tracked_paths(checkout)?;
    let files = snapshot_paths(&tracked, files.into_iter())?;
    if files.is_empty() {
        return Ok(());
    }
    let mut requests = tempfile::tempfile()?;
    for id in files.values() {
        writeln!(requests, "{id}")?;
    }
    requests.rewind()?;
    let args = ["cat-file", "--batch"];
    let output = successful_output(
        &args,
        Command::new("git")
            .current_dir(checkout)
            .args(args)
            .stdin(requests)
            .output()?,
    )?;
    // Build the whole snapshot before publishing it to the empty directory.
    // Renaming over a directory fails if someone writes a note during restore.
    let root = checked_path(checkout)?;
    if !is_empty(&root)? {
        return Ok(());
    }
    let parent = root.parent().context("scratch directory has no parent")?;
    fs::create_dir_all(parent)?;
    let git_dir = crate::git::absolute_git_dir(checkout)?;
    // Stage outside the working tree. A linked worktree on another volume
    // needs per-file installation inside the ignored directory.
    let staging = (fs::metadata(parent)?.dev() == fs::metadata(&git_dir)?.dev())
        .then(|| tempfile::tempdir_in(git_dir))
        .transpose()?;
    let target_root = staging.as_ref().map_or(root.as_path(), |dir| dir.path());
    let mut blobs = output.as_slice();
    let contents = files
        .into_iter()
        .map(|(path, id)| {
            let newline = blobs
                .iter()
                .position(|byte| *byte == b'\n')
                .context("missing scratch blob header")?;
            let (header, payload) = blobs.split_at(newline);
            let prefix = format!("{id} blob ");
            let size = std::str::from_utf8(header)?
                .strip_prefix(&prefix)
                .context("invalid scratch blob header")?
                .parse::<usize>()?;
            let (bytes, rest) = payload[1..]
                .split_at_checked(size)
                .context("incomplete scratch blob")?;
            blobs = rest
                .strip_prefix(b"\n")
                .context("missing scratch blob terminator")?;
            Ok((path, bytes))
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    for (path, bytes) in contents {
        let target = snapshot_target(target_root, path)?;
        fs::create_dir_all(target.parent().context("scratch file has no parent")?)?;
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(target)?
            .write_all(bytes)?;
    }
    if let Some(staging) = staging {
        if is_empty(&checked_path(checkout)?)? {
            fs::rename(staging.path(), &root)?;
            let _ = staging.keep();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use loopflow_test_support::TestRepo;

    use super::{fetch_refs, push_snapshot, restore_snapshot};
    use crate::git::scratch::ensure;
    use crate::git::{git_stdout, rev_parse};

    const BRANCH: &str = "topic/notes";
    const REF: &str = "refs/lf/scratch/topic/notes";

    fn git(repo: &Path, args: &[&str]) -> String {
        git_stdout(repo, args).unwrap().trim().to_owned()
    }

    fn remote_tip(repo: &TestRepo) -> String {
        rev_parse(repo.bare_path(), REF).unwrap()
    }

    #[test]
    fn backs_up_untracked_bytes_without_touching_the_index_or_worktree() {
        let repo = TestRepo::new();
        repo.create_file(".lf/scratch/tracked.md", "tracked on this branch");
        repo.stage_all();
        repo.commit("Track an existing file under scratch");
        repo.create_branch(BRANCH);
        let root = ensure(repo.path()).unwrap();
        push_snapshot(repo.path()).unwrap();
        assert_eq!(git(repo.bare_path(), &["for-each-ref", REF]), "");

        repo.create_file("staged.txt", "staged");
        repo.stage_all();
        repo.create_file("staged.txt", "unstaged");
        fs::write(root.join("weird\nname.bin"), [0, 10, 128, 255]).unwrap();
        repo.create_file(".lf/scratch/plan.md", "first plan");
        let index = fs::read(repo.path().join(".git/index")).unwrap();
        let head = repo.head_sha();
        push_snapshot(repo.path()).unwrap();
        let first = remote_tip(&repo);
        assert_eq!(
            git(repo.bare_path(), &["ls-tree", "--name-only", REF]),
            "plan.md\n\"weird\\nname.bin\""
        );
        assert_eq!(fs::read(repo.path().join(".git/index")).unwrap(), index);
        assert_eq!(
            fs::read(repo.path().join("staged.txt")).unwrap(),
            b"unstaged"
        );
        assert_eq!(repo.head_sha(), head);

        push_snapshot(repo.path()).unwrap();
        assert_eq!(remote_tip(&repo), first);
        repo.create_file(".lf/scratch/plan.md", "updated plan");
        push_snapshot(repo.path()).unwrap();
        assert_eq!(
            git(repo.bare_path(), &["rev-parse", &format!("{REF}^")]),
            first
        );
        let latest = remote_tip(&repo);
        fs::remove_file(root.join("weird\nname.bin")).unwrap();
        fs::remove_file(root.join("plan.md")).unwrap();
        push_snapshot(repo.path()).unwrap();
        assert_eq!(
            git(repo.bare_path(), &["rev-parse", &format!("{REF}^")]),
            latest
        );
        assert_eq!(git(repo.bare_path(), &["ls-tree", REF]), "");
    }

    #[test]
    fn stale_lease_appends_to_the_remote_history_and_restores_a_binary_note() {
        let first = TestRepo::new();
        first.create_branch(BRANCH);
        first.push_new_branch(BRANCH);
        ensure(first.path()).unwrap();
        first.create_file(".lf/scratch/plan.md", "first");
        push_snapshot(first.path()).unwrap();

        let other = tempfile::tempdir().unwrap();
        let checkout = other.path();
        git(
            checkout,
            &[
                "clone",
                "-b",
                BRANCH,
                first.bare_path().to_str().unwrap(),
                ".",
            ],
        );
        restore_snapshot(checkout, true).unwrap();
        let second = checked_note(checkout, "plan.md");
        assert_eq!(second, b"first");

        first.create_file(".lf/scratch/plan.md", "second");
        push_snapshot(first.path()).unwrap();
        let second = remote_tip(&first);

        fs::write(checkout.join(".lf/scratch/plan.md"), [0, 10, 128, 255]).unwrap();
        push_snapshot(checkout).unwrap();
        assert_eq!(
            git(first.bare_path(), &["rev-parse", &format!("{REF}^")]),
            second
        );

        // A populated checkout keeps its own notes. A cached fetch can fill it
        // after local notes are cleared even while origin is unavailable.
        restore_snapshot(first.path(), true).unwrap();
        assert_eq!(checked_note(first.path(), "plan.md"), b"second");
        fetch_refs(first.path()).unwrap();
        git(
            first.path(),
            &["remote", "set-url", "origin", "/missing-scratch-fixture"],
        );
        fs::remove_file(first.path().join(".lf/scratch/plan.md")).unwrap();
        restore_snapshot(first.path(), false).unwrap();
        assert_eq!(checked_note(first.path(), "plan.md"), [0, 10, 128, 255]);
    }

    #[test]
    fn reserved_paths_reject_the_whole_snapshot() {
        let repo = TestRepo::new();
        repo.create_branch(BRANCH);
        let blob = git(repo.path(), &["rev-parse", "HEAD:README.md"]);
        let mut raw_tree = b"100644 .git\0".to_vec();
        raw_tree.extend(hex::decode(&blob).unwrap());
        raw_tree.extend_from_slice(b"100644 plan.md\0");
        raw_tree.extend(hex::decode(&blob).unwrap());
        let fixture = tempfile::NamedTempFile::new().unwrap();
        fs::write(fixture.path(), raw_tree).unwrap();
        let tree = git(
            repo.path(),
            &[
                "hash-object",
                "--literally",
                "-w",
                "-t",
                "tree",
                "--",
                fixture.path().to_str().unwrap(),
            ],
        );
        let commit = crate::git::commit_tree(repo.path(), &tree, None, "Foreign notes").unwrap();
        git(repo.path(), &["update-ref", REF, &commit]);
        assert!(restore_snapshot(repo.path(), false).is_err());
        assert!(!repo.path().join(".lf/scratch").exists());
    }

    #[test]
    fn deleted_remote_ref_does_not_restore_an_old_local_copy() {
        let repo = TestRepo::new();
        repo.create_branch(BRANCH);
        ensure(repo.path()).unwrap();
        repo.create_file(".lf/scratch/plan.md", "retired notes");
        push_snapshot(repo.path()).unwrap();
        git(repo.bare_path(), &["update-ref", "-d", REF]);
        fs::remove_file(repo.path().join(".lf/scratch/plan.md")).unwrap();
        restore_snapshot(repo.path(), true).unwrap();
        assert!(!repo.path().join(".lf/scratch/plan.md").exists());
        assert_eq!(git(repo.path(), &["for-each-ref", REF]), "");
    }

    #[test]
    fn restores_regular_blobs_and_skips_symlinks_and_submodules() {
        let repo = TestRepo::new();
        repo.create_branch(BRANCH);
        repo.create_file("plan.md", "regular note");
        std::os::unix::fs::symlink("../../outside", repo.path().join("link")).unwrap();
        git(repo.path(), &["add", "plan.md", "link"]);
        git(
            repo.path(),
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("160000,{},submodule", repo.head_sha()),
            ],
        );
        let tree = git(repo.path(), &["write-tree"]);
        let commit = crate::git::commit_tree(repo.path(), &tree, None, "Foreign notes").unwrap();
        git(repo.path(), &["update-ref", REF, &commit]);
        restore_snapshot(repo.path(), false).unwrap();
        assert_eq!(checked_note(repo.path(), "plan.md"), b"regular note");
        let root = repo.path().join(".lf/scratch");
        assert!(fs::symlink_metadata(root.join("link")).is_err());
        assert!(!root.join("submodule").exists());
    }

    fn checked_note(repo: &Path, name: &str) -> Vec<u8> {
        fs::read(repo.join(".lf/scratch").join(name)).unwrap()
    }
}
