//! Read the definitions from the checkout, or from the commit it will hold.
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, Read, Seek, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{ensure, Context, Result};

use crate::git::read::{read, record};
use crate::ops::error::OpsResult;
use crate::ops::workspace::TaskPlacement;
use crate::task_graph::CapturedGraph;
use loopflow_storage::work::task::Task;

use super::{load_graph, task_error};

const ROOTS: &[&str] = &[
    ".lf/config.yaml",
    ".lf/graphs",
    ".lf/skills",
    ".lf/wave",
    ".claude/skills",
    ".claude/commands",
    ".codex/skills",
    ".codex/prompts",
    ".agents/skills",
];

pub(in crate::ops) enum DefinitionRoot<'a> {
    Checkout(&'a Path),
    Revision {
        tree: tempfile::TempDir,
        checkout: &'a Path,
    },
}

impl<'a> DefinitionRoot<'a> {
    pub(in crate::ops) fn for_task(
        repo: &Path,
        task: &'a Task,
        placement: Option<&'a TaskPlacement>,
        commit: Option<&str>,
    ) -> OpsResult<Self> {
        let checkout = match placement {
            Some(p) => p.plan.worktree_path.as_path(),
            None => task.worktree()?.as_path(),
        };
        Self::for_checkout(repo, checkout, commit)
    }

    fn for_checkout(repo: &Path, checkout: &'a Path, commit: Option<&str>) -> OpsResult<Self> {
        let Some(commit) = commit else {
            return Ok(Self::Checkout(checkout));
        };
        let tree = extract(repo, commit).map_err(|error| {
            task_error(format!(
                "cannot read Task definitions at {commit}: {error:#}"
            ))
        })?;
        Ok(Self::Revision { tree, checkout })
    }

    pub(super) fn path(&self) -> &Path {
        match self {
            Self::Checkout(path) => path,
            Self::Revision { tree, .. } => tree.path(),
        }
    }

    pub(in crate::ops) fn load(&self, name: &str, source: &str) -> OpsResult<CapturedGraph> {
        let mut graph = load_graph(name, source, self.path())?;
        if let Self::Revision { tree, checkout } = self {
            graph.rebase_sources(tree.path(), checkout);
        }
        Ok(graph)
    }
}

fn extract(repo: &Path, commit: &str) -> Result<tempfile::TempDir> {
    let tree = tempfile::tempdir()?;
    let commit = format!("{commit}^{{commit}}");
    let mut args = vec!["ls-tree", "-rz", "--end-of-options", &commit, "--"];
    args.extend_from_slice(ROOTS);
    let files = super::snapshot::git_output_bytes(repo, &args)?;
    let mut requests = tempfile::tempfile()?;
    let mut entries = Vec::new();
    let files = if files.is_empty() {
        return Ok(tree);
    } else {
        files
            .strip_suffix(&[0])
            .context("incomplete Git tree record")?
    };
    for entry in files.split(|b| *b == 0) {
        let mut fields = entry.splitn(2, |b| *b == b'\t');
        let metadata = fields.next().context("missing Git tree metadata")?;
        let path = fields.next().context("missing Git tree path")?;
        let path = Path::new(OsStr::from_bytes(path));
        ensure!(
            path.as_os_str()
                .as_bytes()
                .split(|b| *b == b'/')
                .all(|part| !part.is_empty() && part != b"." && part != b"..")
                && ROOTS.iter().any(|root| path.starts_with(root)),
            "invalid Task definition path {}",
            path.display()
        );
        let (mode, id) = std::str::from_utf8(metadata)?
            .split_once(" blob ")
            .with_context(|| format!("{} is not a committed file", path.display()))?;
        ensure!(
            matches!(mode, "100644" | "100755" | "120000")
                && matches!(id.len(), 40 | 64)
                && id.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "invalid Git tree record for {}",
            path.display()
        );
        writeln!(requests, "{id}")?;
        entries.push((tree.path().join(path), mode == "120000", id));
    }
    requests.rewind()?;
    let mut command = Command::new("git");
    command
        .current_dir(repo)
        .args(["cat-file", "--batch"])
        .stdin(requests);
    read(command, |input| {
        let mut links = Vec::new();
        for (path, link, id) in entries {
            let header = record(input, b'\n', 128)?.context("missing Git blob header")?;
            let size = std::str::from_utf8(&header)?
                .strip_prefix(&format!("{id} blob "))
                .context("invalid Git blob header")?
                .parse::<u64>()?;
            fs::create_dir_all(path.parent().context("missing definition directory")?)?;
            let mut data = (&mut *input).take(size);
            let copied = if link {
                let mut bytes = Vec::new();
                // Reject oversized link targets without buffering whole blobs.
                let copied = data.by_ref().take(4096).read_to_end(&mut bytes)? as u64;
                links.push((path, PathBuf::from(OsString::from_vec(bytes))));
                copied
            } else {
                io::copy(&mut data, &mut File::create_new(&path)?)?
            };
            ensure!(copied == size, "incomplete Git blob");
            let mut terminator = [0];
            input.read_exact(&mut terminator)?;
            ensure!(terminator == *b"\n", "missing Git blob terminator");
        }
        ensure!(input.fill_buf()?.is_empty(), "extra Git blob data");
        // No files are written through links. Validate resolved targets after
        // creating them all, so aliases to other aliases work as in a checkout.
        for (path, target) in &links {
            ensure!(
                !target.is_absolute(),
                "Task definition link {} has an absolute target",
                path.strip_prefix(tree.path())?.display()
            );
            symlink(target, path)?;
        }
        let root = tree.path().canonicalize()?;
        for (path, _) in links {
            ensure!(
                path.canonicalize()
                    .is_ok_and(|target| target.starts_with(&root)),
                "Task definition link {} does not resolve inside the committed definition roots",
                path.strip_prefix(tree.path())?.display()
            );
        }
        Ok(())
    })?;
    Ok(tree)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::git_stdout;
    use crate::graph::ConcreteStep;
    use loopflow_test_support::TestRepo;

    #[test]
    fn revision_compiles_like_the_checkout_and_retains_its_source_paths() {
        let repo = TestRepo::new();
        repo.create_file(".lf/config.yaml", "graph: coverage\nauto: on\n");
        repo.create_file(
            ".lf/graphs/coverage.yaml",
            "- checked-skill\n- xor:\n    paths:\n      verify:\n        description: Verify\n        steps: [checked-skill]\n",
        );
        repo.create_file(".lf/skills/checked-skill.md", "Read the committed skill.\n");
        repo.create_file(".lf/scratch/ignored.md", "Do not read this.\n");
        repo.stage_all();
        repo.commit("Commit the graph and its definitions");
        let commit = repo.head_sha();

        let directory = tempfile::tempdir().unwrap();
        let checkout = directory.path().join("checkout");
        let root = DefinitionRoot::for_checkout(repo.path(), &checkout, Some(&commit)).unwrap();
        assert!(
            !checkout.exists(),
            "reading definitions never creates a checkout"
        );
        assert!(!root.path().join(".lf/scratch").exists());
        let config = crate::config::resolved_for_task(root.path(), repo.path(), None).unwrap();
        assert_eq!(config.config.graph.as_deref(), Some("coverage"));
        assert_eq!(config.config.auto, Some(crate::config::AutoDefault::On));

        let captured = root.load("coverage", "").unwrap();
        drop(root);
        git_stdout(
            repo.path(),
            &[
                "worktree",
                "add",
                "--detach",
                checkout.to_str().unwrap(),
                &commit,
            ],
        )
        .unwrap();
        let on_disk = DefinitionRoot::Checkout(&checkout);
        assert_eq!(captured, on_disk.load("coverage", "").unwrap());
        let ConcreteStep::Skill(step) = &captured.steps[0] else {
            panic!("expected a repository Skill");
        };
        assert!(step
            .skill
            .source
            .as_ref()
            .unwrap()
            .path
            .starts_with(&checkout));
        assert!(step
            .skill
            .occurrence
            .as_ref()
            .unwrap()
            .path
            .as_ref()
            .unwrap()
            .starts_with(&checkout));

        fs::write(
            checkout.join(".lf/skills/checked-skill.md"),
            "Working edit.\n",
        )
        .unwrap();
        assert_ne!(captured, on_disk.load("coverage", "").unwrap());
    }

    #[test]
    fn links_resolve_only_within_the_extracted_definitions() {
        let repo = TestRepo::new();
        repo.create_file(".lf/skills/source.md", "Committed text\n");
        let link = ".lf/skills/alias.md";
        symlink("source.md", repo.path().join(link)).unwrap();
        repo.stage_all();
        repo.commit("Alias the skill");
        let tree = extract(repo.path(), &repo.head_sha()).unwrap();
        assert_eq!(
            fs::read_to_string(tree.path().join(link)).unwrap(),
            "Committed text\n"
        );
        for target in [Path::new("../../../outside"), repo.path()] {
            fs::remove_file(repo.path().join(link)).unwrap();
            symlink(target, repo.path().join(link)).unwrap();
            repo.stage_all();
            repo.commit("Point the alias outside");
            let error = extract(repo.path(), &repo.head_sha()).unwrap_err();
            assert!(error.to_string().contains(link), "{error:#}");
        }
    }
}
