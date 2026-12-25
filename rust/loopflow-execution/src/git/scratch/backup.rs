//! Checkout notes published to origin or saved locally before pruning.
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Seek, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use anyhow::{ensure, Context};

use super::{
    checked_path, snapshot_paths, snapshot_target, tracked_paths, untracked_files, DIRECTORY,
    ENTRY_LIMIT,
};
use crate::git::read::{blobs, read as read_git, record as read_record};
use crate::git::{
    commit_tree, current_branch, get_default_branch, git_stdout, git_stdout_inheriting, has_origin,
    ref_tip, rev_parse, run_git_inheriting, successful_output, successful_stdout,
};
use crate::machine::files::{open_file, parent_directory};

const PREFIX: &str = "refs/lf/scratch";

pub(crate) fn reference(branch: &str) -> String {
    format!("{PREFIX}/{branch}")
}

fn pruned_reference(branch: &str) -> String {
    format!("refs/lf/pruned-scratch/{branch}")
}

pub(crate) fn back_up(checkout: &Path) {
    if let Err(error) = push_snapshot(checkout) {
        tracing::warn!(path = %checkout.display(), error = %error, "scratch backup failed");
    }
}

/// The scratch tips observed before retiring the branch. A publication made
/// after this observation survives retirement's deletion lease.
#[derive(Debug)]
pub(crate) struct Retirement {
    reference: String,
    local: Option<String>,
    pruned: Option<(String, String)>,
    remote: Option<String>,
}

impl Retirement {
    pub(crate) fn observe(repo: &Path, branch: &str, remote: Option<String>) -> Self {
        let observe = |reference: &str| match ref_tip(repo, reference) {
            Ok(tip) => tip,
            Err(error) => {
                tracing::warn!(path = %repo.display(), %reference, %error, "scratch ref read failed");
                None
            }
        };
        let reference = reference(branch);
        let pruned = pruned_reference(branch);
        Self {
            local: observe(&reference),
            pruned: observe(&pruned).map(|tip| (pruned, tip)),
            reference,
            remote,
        }
    }

    pub(crate) fn delete(self, repo: &Path) {
        if let Some((reference, tip)) = &self.pruned {
            if let Err(error) =
                git_stdout(repo, &["update-ref", "--no-deref", "-d", reference, tip])
            {
                tracing::warn!(path = %repo.display(), %reference, %error, "pruned scratch deletion failed");
            }
        }
        if let Err(error) = self.delete_refs(repo) {
            tracing::warn!(path = %repo.display(), reference = %self.reference, %error, "scratch deletion failed");
        }
    }

    fn delete_refs(&self, repo: &Path) -> anyhow::Result<()> {
        let reference = &self.reference;
        if let Some(tip) = &self.remote {
            let args = [
                "push",
                "--no-verify",
                "--no-follow-tags",
                &format!("--force-with-lease={reference}:{tip}"),
                "origin",
                &format!(":{reference}"),
            ];
            check_remote("push deletion", &remote_git(repo, &args)?)?;
        }
        if let Some(tip) = &self.local {
            git_stdout(repo, &["update-ref", "--no-deref", "-d", reference, tip])?;
        }
        Ok(())
    }
}

#[derive(Debug)]
pub(crate) enum RestoreSource {
    Origin { fetch: bool },
    LocalPrunedOnly,
}

pub(crate) fn restore_if_empty(checkout: &Path, source: RestoreSource) {
    if let Err(error) = restore_snapshot(checkout, source) {
        tracing::warn!(path = %checkout.display(), error = %error, "scratch restore failed");
    }
}

fn notes_branch(checkout: &Path) -> anyhow::Result<Option<String>> {
    let Some(branch) = current_branch(checkout)? else {
        return Ok(None);
    };
    if branch == get_default_branch(checkout)? {
        return Ok(None);
    }
    Ok(Some(branch))
}

fn remote_git(checkout: &Path, args: &[&str]) -> Result<Output, crate::error::GitError> {
    let mut configured = vec!["-c", "http.lowSpeedLimit=1", "-c", "http.lowSpeedTime=30"];
    configured.extend_from_slice(args);
    run_git_inheriting(checkout, &configured, &|command| {
        command
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GCM_INTERACTIVE", "Never")
            .env("LC_ALL", "C");
    })
}

fn check_remote(operation: &str, output: &Output) -> anyhow::Result<()> {
    // Transport output can include credentials in remote URLs.
    ensure!(
        output.status.success(),
        "git {operation} of scratch ref failed with {}",
        output.status
    );
    Ok(())
}

fn fetch_ref(checkout: &Path, reference: &str) -> anyhow::Result<()> {
    let previous = ref_tip(checkout, reference)?;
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
    check_remote("fetch", &output)
}

fn push_snapshot(checkout: &Path) -> anyhow::Result<()> {
    if !crate::config::resolved(Some(checkout), None)?
        .config
        .scratch
        .backup
    {
        return Ok(());
    }
    let Some(branch) = notes_branch(checkout)? else {
        return Ok(());
    };
    if !has_origin(checkout)? {
        return Ok(());
    }
    save_snapshot(checkout, &branch, Destination::Origin)
}

pub(crate) fn save_pruned(checkout: &Path, branch: &str) -> anyhow::Result<()> {
    save_snapshot(checkout, branch, Destination::Local)
}

enum Destination {
    Local,
    Origin,
}

fn save_snapshot(checkout: &Path, branch: &str, destination: Destination) -> anyhow::Result<()> {
    let reference = match destination {
        Destination::Local => pruned_reference(branch),
        Destination::Origin => reference(branch),
    };
    let mut tip = ref_tip(checkout, &reference)?;
    let paths = untracked_files(checkout)?;
    if paths.is_empty() && tip.is_none() {
        return Ok(());
    }
    let tree = snapshot_tree(checkout, &paths)?;
    let mut refreshed = false;
    loop {
        if let Some(parent) = tip.as_deref() {
            if rev_parse(checkout, &format!("{parent}^{{tree}}"))? == tree {
                return Ok(());
            }
        } else if paths.is_empty() {
            // Origin deleted the stale ref while this checkout was open.
            return Ok(());
        }

        // An empty expected tip requires an absent ref, on origin and locally.
        let expected = tip.as_deref().unwrap_or("");
        let commit = commit_tree(checkout, &tree, tip.as_deref(), "Back up checkout notes")?;
        if matches!(destination, Destination::Origin) {
            let output = remote_git(
                checkout,
                &[
                    "push",
                    "--porcelain",
                    "--no-verify",
                    "--no-follow-tags",
                    &format!("--force-with-lease={reference}:{expected}"),
                    "origin",
                    &format!("{commit}:{reference}"),
                ],
            )?;
            if !refreshed
                && !output.status.success()
                && String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .any(|line| line.ends_with("\t[rejected] (stale info)"))
            {
                fetch_ref(checkout, &reference)?;
                tip = ref_tip(checkout, &reference)?;
                refreshed = true;
                continue;
            }
            check_remote("push", &output)?;
        }
        git_stdout(
            checkout,
            &["update-ref", "--no-deref", &reference, &commit, expected],
        )?;
        return Ok(());
    }
}

fn snapshot_tree(checkout: &Path, paths: &[PathBuf]) -> anyhow::Result<String> {
    let directory = tempfile::tempdir()?;
    let index = directory.path().join("index");
    let checkout_dir = File::open(checkout)?;
    let args = ["hash-object", "-w", "--no-filters", "--"];
    let mut hash = Command::new("git");
    hash.arg("--git-dir")
        .arg(crate::git::absolute_git_dir(checkout)?)
        .current_dir(directory.path())
        .args(args);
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
        hash.arg(name);
    }
    // Only the short numeric names (at most ENTRY_LIMIT) enter Git's argv.
    let ids = successful_stdout(&args, hash.output()?)?;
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

fn tree_files(checkout: &Path, snapshot: &str) -> anyhow::Result<Vec<(PathBuf, String)>> {
    let mut command = Command::new("git");
    command
        .current_dir(checkout)
        .args(["ls-tree", "-rtz", &format!("{snapshot}^{{commit}}")])
        .stdin(Stdio::null());
    read_git(command, |input| {
        let mut files = Vec::new();
        let mut entries = 0;
        // A filesystem path plus the mode, type and object ID.
        while let Some(entry) = read_record(input, 0, 4096 + 128)? {
            entries += 1;
            ensure!(
                entries <= ENTRY_LIMIT,
                "backup has more than {ENTRY_LIMIT} scratch entries"
            );
            let mut fields = entry.splitn(2, |byte| *byte == b'\t');
            let metadata = fields.next().context("missing scratch tree metadata")?;
            let path = fields.next().context("missing scratch tree path")?;
            if let Some(id) = metadata
                .strip_prefix(b"100644 blob ")
                .or_else(|| metadata.strip_prefix(b"100755 blob "))
            {
                files.push((
                    PathBuf::from(OsStr::from_bytes(path)),
                    std::str::from_utf8(id)?.to_owned(),
                ));
            }
        }
        Ok(files)
    })
}

fn restore_snapshot(checkout: &Path, source: RestoreSource) -> anyhow::Result<()> {
    let root = checked_path(checkout)?;
    if !is_empty(&root)? {
        return Ok(());
    }
    let Some(branch) = notes_branch(checkout)? else {
        return Ok(());
    };
    let published = match source {
        RestoreSource::Origin { fetch } if has_origin(checkout)? => {
            let reference = reference(&branch);
            if fetch {
                fetch_ref(checkout, &reference)?;
            }
            ref_tip(checkout, &reference)?
        }
        _ => None,
    };
    let snapshot = match published {
        Some(tip) => tip,
        None => {
            let Some(tip) = ref_tip(checkout, &pruned_reference(&branch))? else {
                return Ok(());
            };
            tip
        }
    };
    let tree = tree_files(checkout, &snapshot)?;
    let tracked = tracked_paths(checkout)?;
    let files = snapshot_paths(&tracked, tree.iter().map(|(path, id)| (path.as_path(), id)))?;
    if files.is_empty() {
        return Ok(());
    }
    // Build the whole snapshot before publishing it to the empty directory.
    // Renaming over a directory fails if someone writes a note during restore.
    let root = checked_path(checkout)?;
    if !is_empty(&root)? {
        return Ok(());
    }
    let parent = root.parent().context("scratch directory has no parent")?;
    fs::create_dir_all(parent)?;
    let git_dir = crate::git::absolute_git_dir(checkout)?;
    let staging_directory = if fs::metadata(parent)?.dev() == fs::metadata(&git_dir)?.dev() {
        git_dir.as_path()
    } else {
        parent
    };
    let staging = tempfile::tempdir_in(staging_directory)?;
    let entries = files.iter().map(|(&path, id)| (path, id.as_str()));
    blobs(checkout, entries, |path, data| {
        let target = snapshot_target(staging.path(), path)?;
        fs::create_dir_all(target.parent().context("scratch file has no parent")?)?;
        io::copy(data, &mut File::create_new(target)?)?;
        Ok(())
    })?;
    if is_empty(&checked_path(checkout)?)? {
        fs::rename(staging.path(), &root)?;
        let _ = staging.keep();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::{Seek, Write};
    use std::path::Path;

    use loopflow_test_support::TestRepo;

    use super::{push_snapshot, restore_snapshot, save_pruned, RestoreSource, Retirement};
    use crate::config::files::{private_file, PRIVATE_FILE};
    use crate::git::scratch::ensure;
    use crate::git::{git_stdout, rev_parse};
    use crate::ops::task::fetch_task_refs;

    const BRANCH: &str = "topic/notes";
    const REF: &str = "refs/lf/scratch/topic/notes";

    fn git(repo: &Path, args: &[&str]) -> String {
        git_stdout(repo, args).unwrap().trim().to_owned()
    }

    fn remote_tip(repo: &TestRepo) -> String {
        rev_parse(repo.bare_path(), REF).unwrap()
    }

    fn enable_backup(repo: &Path) {
        let path = private_file(repo).unwrap().path;
        crate::git::exclude(repo, &format!("/{PRIVATE_FILE}")).unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "scratch: {backup: true}\n").unwrap();
    }

    #[test]
    fn pruned_notes_without_origin_skip_tracked_files_and_record_clears() {
        let repo = TestRepo::new();
        let path = repo.path();
        git(path, &["remote", "remove", "origin"]);
        repo.create_branch(BRANCH);
        repo.create_file(".lf/scratch/tracked", "source");
        repo.stage_all();
        let reference = super::pruned_reference(BRANCH);
        save_pruned(path, BRANCH).unwrap();
        assert!(git(path, &["for-each-ref", &reference]).is_empty());
        let note = path.join(".lf/scratch/plan.md");
        fs::write(&note, "first").unwrap();
        save_pruned(path, BRANCH).unwrap();
        let first = rev_parse(path, &reference).unwrap();
        assert_eq!(git(path, &["ls-tree", "--name-only", &first]), "plan.md");
        save_pruned(path, BRANCH).unwrap();
        assert_eq!(rev_parse(path, &reference).unwrap(), first);
        let retirement = Retirement::observe(path, BRANCH, None);
        fs::remove_file(&note).unwrap();
        fs::remove_file(path.join(".lf/scratch/tracked")).unwrap();
        restore_snapshot(path, RestoreSource::Origin { fetch: true }).unwrap();
        assert_eq!(fs::read(&note).unwrap(), b"first");
        fs::remove_file(&note).unwrap();
        save_pruned(path, BRANCH).unwrap();
        retirement.delete(path);
        assert_eq!(rev_parse(path, &format!("{reference}^")).unwrap(), first);
        restore_snapshot(path, RestoreSource::LocalPrunedOnly).unwrap();
        assert!(!note.exists());
        Retirement::observe(path, BRANCH, None).delete(path);
        assert!(git(path, &["for-each-ref", &reference]).is_empty());
    }

    #[test]
    fn origin_including_a_clear_wins_over_pruned_notes_unless_creating_a_new_branch() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let repo = TestRepo::new();
        repo.create_branch(BRANCH);
        let path = repo.path();
        enable_backup(path);
        let note = ensure(path).unwrap().join("plan.md");
        fs::write(&note, "published").unwrap();
        push_snapshot(path).unwrap();
        fs::write(&note, "pruned").unwrap();
        save_pruned(path, BRANCH).unwrap();
        fs::remove_file(&note).unwrap();
        restore_snapshot(path, RestoreSource::LocalPrunedOnly).unwrap();
        assert_eq!(fs::read(&note).unwrap(), b"pruned");
        fs::remove_file(&note).unwrap();
        restore_snapshot(path, RestoreSource::Origin { fetch: true }).unwrap();
        assert_eq!(fs::read(&note).unwrap(), b"published");
        fs::remove_file(&note).unwrap();
        push_snapshot(path).unwrap();
        restore_snapshot(path, RestoreSource::Origin { fetch: true }).unwrap();
        assert!(!note.exists());
        git(repo.bare_path(), &["update-ref", "-d", REF]);
        restore_snapshot(path, RestoreSource::Origin { fetch: true }).unwrap();
        assert_eq!(fs::read(&note).unwrap(), b"pruned");
    }

    #[test]
    fn backup_requires_the_checkout_owner_to_opt_in() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let repo = TestRepo::new();
        repo.create_branch(BRANCH);
        ensure(repo.path()).unwrap();
        repo.create_file(".lf/scratch/plan.md", "keep local");
        push_snapshot(repo.path()).unwrap();
        assert_eq!(git(repo.bare_path(), &["for-each-ref", REF]), "");

        repo.create_file(".lf/config.yaml", "scratch: {backup: true}\n");
        git(repo.path(), &["add", ".lf/config.yaml"]);
        repo.commit("Set scratch backup in shared settings");
        push_snapshot(repo.path()).unwrap();
        assert_eq!(git(repo.bare_path(), &["for-each-ref", REF]), "");

        repo.create_file("lf.config.local.yaml", "scratch: {backup: true}\n");
        git(repo.path(), &["add", "-f", "lf.config.local.yaml"]);
        repo.commit("Track settings at the former private path");
        push_snapshot(repo.path()).unwrap();
        assert_eq!(git(repo.bare_path(), &["for-each-ref", REF]), "");
        assert!(!repo.path().join(PRIVATE_FILE).exists());

        let private = repo.path().join(PRIVATE_FILE);
        std::os::unix::fs::symlink("config.yaml", &private).unwrap();
        push_snapshot(repo.path()).unwrap();
        assert_eq!(git(repo.bare_path(), &["for-each-ref", REF]), "");
        fs::remove_file(private).unwrap();

        repo.create_file(PRIVATE_FILE, "scratch: {backup: true}\n");
        git(repo.path(), &["add", "-f", PRIVATE_FILE]);
        repo.commit("Track a file at the private settings path");
        push_snapshot(repo.path()).unwrap();
        assert_eq!(git(repo.bare_path(), &["for-each-ref", REF]), "");
        assert_eq!(checked_note(repo.path(), "plan.md"), b"keep local");
    }

    #[test]
    fn backs_up_untracked_bytes_without_touching_the_index_or_worktree() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let repo = TestRepo::new();
        repo.create_file(".lf/scratch/tracked.md", "tracked on this branch");
        repo.stage_all();
        repo.commit("Track an existing file under scratch");
        repo.create_branch(BRANCH);
        enable_backup(repo.path());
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
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let first = TestRepo::new();
        first.create_branch(BRANCH);
        first.push_new_branch(BRANCH);
        enable_backup(first.path());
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
        restore_snapshot(checkout, RestoreSource::Origin { fetch: true }).unwrap();
        enable_backup(checkout);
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
        restore_snapshot(first.path(), RestoreSource::Origin { fetch: true }).unwrap();
        assert_eq!(checked_note(first.path(), "plan.md"), b"second");
        fetch_task_refs(first.path()).unwrap();
        git(
            first.path(),
            &["remote", "set-url", "origin", "/missing-scratch-fixture"],
        );
        fs::remove_file(first.path().join(".lf/scratch/plan.md")).unwrap();
        restore_snapshot(first.path(), RestoreSource::Origin { fetch: false }).unwrap();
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
        assert!(restore_snapshot(repo.path(), RestoreSource::Origin { fetch: false }).is_err());
        assert!(!repo.path().join(".lf/scratch").exists());
    }

    #[test]
    fn deleted_remote_ref_does_not_restore_an_old_local_copy() {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let repo = TestRepo::new();
        repo.create_branch(BRANCH);
        ensure(repo.path()).unwrap();
        enable_backup(repo.path());
        repo.create_file(".lf/scratch/plan.md", "retired notes");
        push_snapshot(repo.path()).unwrap();
        git(repo.bare_path(), &["update-ref", "-d", REF]);
        fs::remove_file(repo.path().join(".lf/scratch/plan.md")).unwrap();
        restore_snapshot(repo.path(), RestoreSource::Origin { fetch: true }).unwrap();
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
        restore_snapshot(repo.path(), RestoreSource::Origin { fetch: false }).unwrap();
        assert_eq!(checked_note(repo.path(), "plan.md"), b"regular note");
        let root = repo.path().join(".lf/scratch");
        assert!(fs::symlink_metadata(root.join("link")).is_err());
        assert!(!root.join("submodule").exists());
    }

    #[test]
    fn restore_rejects_an_oversized_tree_before_installing_notes() {
        let repo = TestRepo::new();
        repo.create_branch(BRANCH);
        let object = git(repo.path(), &["rev-parse", "HEAD:README.md"]);
        let mut index = tempfile::tempfile().unwrap();
        for entry in 0..=super::ENTRY_LIMIT {
            writeln!(index, "100644 {object}\t{entry}.md").unwrap();
        }
        index.rewind().unwrap();
        let output = std::process::Command::new("git")
            .current_dir(repo.path())
            .args(["update-index", "--index-info"])
            .stdin(index)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let tree = git(repo.path(), &["write-tree"]);
        let commit = crate::git::commit_tree(repo.path(), &tree, None, "Too many notes").unwrap();
        git(repo.path(), &["update-ref", REF, &commit]);
        let error =
            restore_snapshot(repo.path(), RestoreSource::Origin { fetch: false }).unwrap_err();
        assert!(error.to_string().contains("scratch entries"), "{error}");
        assert!(!repo.path().join(".lf/scratch").exists());
    }

    fn checked_note(repo: &Path, name: &str) -> Vec<u8> {
        fs::read(repo.join(".lf/scratch").join(name)).unwrap()
    }
}
