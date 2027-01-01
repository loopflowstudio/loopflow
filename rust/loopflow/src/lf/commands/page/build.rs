//! Compiler for `lf page build`: expands body-only `*.page.html` fragments
//! into HTML review pages with real diffs, components, strict
//! validated `data-lf` operations, theme CSS, work stamp, and shared runtime.

use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;

use anyhow::{bail, Context, Result};
use loopflow_definitions::builtins::{PAGE_BASE_CSS, PAGE_DEFAULT_THEME_CSS, PAGE_RUNTIME_JS};
use loopflow_execution::ops::context::ContextFact;
use loopflow_execution::ops::task::task_diff_base;
use regex::Regex;
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::lf::Cli;
use crate::server::page_grant::{checkout_repository, PageActions, WorkStamp};
use loopflow_model::contract::SteerTarget;
use loopflow_model::durable::RepositoryId;
use loopflow_model::id::WorkId;

use super::html::{
    enclosing_tag_name, escape_html, extract_title, line_at, unescape_html_attr,
    validate_repo_relative,
};
use super::{components, controls, diff, images, is_page_source, map, operations};

static FORBIDDEN_TAG_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)<\s*(html|head|style|script)\b").expect("static tag regex"));
static DATA_PATH_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?s)data-path\s*=\s*(?:'([^']*)'|"([^"]*)")"#).expect("static data-path regex")
});
static CODE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?is)<code([^>]*)>(.*?)</code>").expect("static code regex"));
static HEX_TOKEN_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b[0-9a-fA-F]{7,40}\b").expect("static hex regex"));

/// Compile a `.page.html` fragment into an HTML page alongside it.
pub(super) fn build(
    cli: &Cli,
    source: &Path,
    base_override: Option<&str>,
    no_retain: bool,
) -> Result<PathBuf> {
    let output_path = output_path_for(source)?;
    let cwd = std::env::current_dir()?;
    let source_abs = cwd.join(source);
    let source_text = std::fs::read_to_string(&source_abs)
        .with_context(|| format!("Could not read page source {}", source.display()))?;

    let start_dir = source_abs
        .parent()
        .filter(|dir| dir.is_dir())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| cwd.clone());
    let (repo_root, repository) = match loopflow_execution::repo::discover_repo_root(&start_dir) {
        Ok(Some(root)) => {
            let repository = checkout_repository(&root);
            (root, repository)
        }
        Ok(None) => (start_dir.clone(), None),
        Err(_) => (cwd.clone(), None),
    };
    let repo_root = std::fs::canonicalize(&repo_root).unwrap_or(repo_root);
    if start_dir
        .canonicalize()?
        .starts_with(repo_root.join(loopflow_execution::git::scratch::DIRECTORY))
    {
        loopflow_execution::git::scratch::exclude(&repo_root)?;
    }

    check_forbidden_tags(&source_text)?;
    let mut component_styles = BTreeMap::new();
    let expanded = components::expand(&repo_root, &source_text, &mut component_styles)?;
    let (expanded, images) = images::expand(&repo_root, &start_dir, &expanded)?;
    let body = map::expand_and_check_panels(&expanded)?;

    let base = resolve_diff_base(&repo_root, base_override)?;
    let head = git_head_short(&repo_root);
    let work = resolve_work_stamp(cli, &repo_root);

    // Run `data-lf`, `data-path`, and `<code>` SHA checks before diff/file
    // expansion so error line numbers stay close to the source and deleted-file
    // `<lf-diff>` blocks are not rejected as missing on disk.
    let steer = resolve_steer_target(&work, &repo_root, repository.as_ref());
    let (body, operations) = operations::expand(
        &operations::Checkout {
            root: &repo_root,
            repository,
            steer: steer.as_ref(),
        },
        &body,
    )?;
    check_data_paths(&repo_root, &body)?;
    check_code_shas(&repo_root, &body)?;
    let mut diffs = diff::DiffExpander::new(&repo_root, &base);
    let body = diffs.expand_diffs(&body)?;
    let body_html = diffs.expand_files(&body)?;

    let mut css = PAGE_DEFAULT_THEME_CSS.to_owned();
    if let Ok(overrides) = std::fs::read_to_string(repo_root.join(".lf/theme.css")) {
        css.push_str(&overrides);
    }
    css.push('\n');
    css.push_str(PAGE_BASE_CSS);
    for extra in component_styles.values() {
        css.push('\n');
        css.push_str(extra);
    }

    let output_abs = cwd.join(&output_path);
    let rel_output = repo_relative_path(&output_abs, &repo_root, &output_path);
    let path = rel_output.to_string_lossy().replace('\\', "/");
    let (title, controls) = {
        let document = scraper::Html::parse_fragment(&body_html);
        (
            extract_title(&document),
            controls::extract(&document, &expanded, &path)?,
        )
    };
    // Marks belong to the exact captures, even after a same-size replacement.
    let mut build = Sha256::new();
    build.update(&body_html);
    for image in &images {
        build.update(&image.sha256);
    }
    let stamp = PageStamp {
        retain: no_retain.then_some(false),
        actions: PageActions {
            steer,
            work,
            operations,
            images,
        },
        base,
        head,
        path,
        build_id: hex::encode(&build.finalize()[..8]),
        controls,
        protocol: ProtocolStamp {
            revision: crate::server::wire::REVISION,
            min_revision: crate::server::wire::MIN_REVISION,
        },
    };
    let stamp_json = serde_json::to_string(&stamp)?.replace('<', "\\u003c");

    let title = title.unwrap_or_else(|| {
        output_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Review page")
            .to_owned()
    });

    let document = format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>{}</title>\n<style>\n{}\n</style>\n</head>\n<body>\n<main class=\"lf-page\">\n{}\n</main>\n<script type=\"application/json\" id=\"lf-page\">{}</script>\n<script>\n{}\n</script>\n</body>\n</html>\n",
        escape_html(&title),
        css.replace("</style", "<\\/style"),
        body_html.trim(),
        stamp_json,
        PAGE_RUNTIME_JS.replace("</script", "<\\/script"),
    );

    write_page(&output_abs, &document)
        .with_context(|| format!("Could not write compiled page {}", output_path.display()))?;

    Ok(output_path)
}

fn write_page(path: &Path, document: &str) -> Result<()> {
    let parent = path
        .parent()
        .context("Page output needs a parent directory")?;
    let mut output = tempfile::NamedTempFile::new_in(parent)?;
    output.write_all(document.as_bytes())?;
    output.persist(path)?;
    Ok(())
}

#[derive(Debug, Serialize)]
struct PageStamp {
    #[serde(skip_serializing_if = "Option::is_none")]
    retain: Option<bool>,
    #[serde(flatten)]
    actions: PageActions,
    base: String,
    head: String,
    path: String,
    build_id: String,
    controls: Vec<controls::Control>,
    protocol: ProtocolStamp,
}

#[derive(Debug, Serialize)]
struct ProtocolStamp {
    revision: u32,
    min_revision: u32,
}

fn output_path_for(source: &Path) -> Result<PathBuf> {
    let name = source
        .file_name()
        .and_then(|name| name.to_str())
        .with_context(|| format!("Invalid source path {}", source.display()))?;
    if !is_page_source(source) {
        bail!(
            "Page source must end with `.page.html` (got `{}`); write body fragments as `<name>.page.html`",
            source.display()
        );
    }
    let stem = &name[..name.len() - ".page.html".len()];
    Ok(source.with_file_name(format!("{stem}.html")))
}

fn repo_relative_path(output_abs: &Path, repo_root: &Path, fallback: &Path) -> PathBuf {
    if let Ok(rel) = output_abs.strip_prefix(repo_root) {
        return rel.to_path_buf();
    }
    // Canonicalize parent directory when output file does not exist yet.
    if let (Some(parent), Some(name)) = (
        output_abs
            .parent()
            .and_then(|dir| std::fs::canonicalize(dir).ok()),
        output_abs.file_name(),
    ) {
        if let Ok(rel) = parent.join(name).strip_prefix(repo_root) {
            return rel.to_path_buf();
        }
    }
    fallback.to_path_buf()
}

fn resolve_diff_base(repo_root: &Path, override_base: Option<&str>) -> Result<String> {
    if let Some(base) = override_base {
        // Later Git calls take the base as an argument, where `--output=…` would write a file.
        if !loopflow_execution::git::commit_exists(repo_root, base)? {
            bail!("--base `{base}` is not a commit in this repository");
        }
        return Ok(base.to_owned());
    }
    if let Ok(Some(base)) = task_diff_base(repo_root) {
        return Ok(base);
    }
    if let Ok(branch) = loopflow_execution::git::get_default_branch(repo_root) {
        use loopflow_execution::git::{integration_base, merge_base};
        // A clone checked out on a feature branch can lack the local default branch.
        let forked = merge_base(repo_root, "HEAD", &branch).or_else(|_| {
            integration_base(repo_root).and_then(|base| merge_base(repo_root, "HEAD", &base))
        });
        if let Ok(sha) = forked {
            if !sha.is_empty() {
                return Ok(sha);
            }
        }
    }
    Ok("HEAD".to_owned())
}

fn git_head_short(repo_root: &Path) -> String {
    Command::new("git")
        .current_dir(repo_root)
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
        .filter(|sha| !sha.is_empty())
        .unwrap_or_else(|| "HEAD".to_owned())
}

fn resolve_work_stamp(cli: &Cli, repo_root: &Path) -> WorkStamp {
    if let Ok(explained) = crate::lf::commands::context::explain_in(
        repo_root,
        cli.wave.as_deref(),
        cli.task.as_deref().or(cli.work.as_deref()),
        None,
    ) {
        if let ContextFact::Bound { value, .. } = explained.task {
            let issue = readable_task_identifier(&value).unwrap_or(value);
            return WorkStamp::Task { issue };
        }
        if let ContextFact::Bound { value, .. } = explained.wave {
            return WorkStamp::Wave { wave: value };
        }
    }
    if let Some(caller) = loopflow_execution::journal::agent_caller() {
        if is_standalone_interactive_session(&caller.session_id) {
            return WorkStamp::Session {
                session: caller.session_id.to_string(),
            };
        }
    }
    WorkStamp::Repository
}

/// Whom the dock steers: the stamped Work by ID, or the Session. `None` when
/// this Machine's plan names no such Work.
fn resolve_steer_target(
    work: &WorkStamp,
    repo_root: &Path,
    repository: Option<&RepositoryId>,
) -> Option<SteerTarget> {
    let work_id = match work {
        WorkStamp::Session { session } => {
            return Some(SteerTarget::Session {
                session_id: session.clone().into(),
            });
        }
        WorkStamp::Task { issue: address } | WorkStamp::Wave { wave: address } => {
            crate::lf::commands::work::lookup(repo_root, address)
                .ok()
                .flatten()?
                .id
        }
        WorkStamp::Repository => WorkId::from(repository?),
    };
    Some(SteerTarget::Work { work_id })
}

fn readable_task_identifier(raw: &str) -> Option<String> {
    let store = loopflow_execution::store::read_existing_registry()
        .ok()
        .flatten()?;
    let id = loopflow_model::id::WorkId::parse(raw).ok()?;
    store.sqlite.task(&id).ok().flatten().map(|t| t.identifier)
}

fn is_standalone_interactive_session(session_id: &loopflow_model::id::LfSessionId) -> bool {
    super::load_session(session_id)
        .is_some_and(|session| session.interactive && session.graph_lf_process_id.is_none())
}

/// Reject `<html`, `<head`, `<style`, or `<script` tags in body fragments.
fn check_forbidden_tags(source: &str) -> Result<()> {
    let stripped = strip_html_comments_preserving_newlines(source);
    if let Some(caps) = FORBIDDEN_TAG_RE.captures(&stripped) {
        let found = caps.get(0).expect("full match");
        let tag = caps[1].to_ascii_lowercase();
        let line = line_at(&stripped, found.start());
        bail!(
            "line {line}: <{tag}> is not allowed in a `.page.html` source (body HTML only; theme goes in `.lf/theme.css`)"
        );
    }
    Ok(())
}

fn strip_html_comments_preserving_newlines(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut rest = source;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 4..];
        let (comment, next) = match after.find("-->") {
            Some(end) => (&after[..end], &after[end + 3..]),
            None => (after, ""),
        };
        for ch in comment.chars() {
            out.push(if ch == '\n' { '\n' } else { ' ' });
        }
        rest = next;
    }
    out.push_str(rest);
    out
}

fn check_data_paths(repo_root: &Path, input: &str) -> Result<()> {
    for caps in DATA_PATH_RE.captures_iter(input) {
        let full = caps.get(0).expect("full match");
        let line = line_at(input, full.start());
        let elem = enclosing_tag_name(input, full.start()).unwrap_or("element");
        let raw = caps
            .get(1)
            .or_else(|| caps.get(2))
            .map(|m| m.as_str())
            .unwrap_or("");
        let path = unescape_html_attr(raw);
        if path.is_empty() {
            continue;
        }
        validate_repo_relative(&path, elem, line)?;
        if !repo_root.join(&path).exists() {
            bail!("line {line}: <{elem} data-path=\"{path}\"> does not exist in repository");
        }
    }
    Ok(())
}

fn check_code_shas(repo_root: &Path, input: &str) -> Result<()> {
    let mut sha_cache: HashMap<String, bool> = HashMap::new();
    for caps in CODE_RE.captures_iter(input) {
        let full = caps.get(0).expect("full match");
        let attrs = caps.get(1).map(|m| m.as_str()).unwrap_or("");
        if attrs.to_ascii_lowercase().contains("data-no-check") {
            continue;
        }
        let body = caps.get(2).map(|m| m.as_str()).unwrap_or("");
        let line = line_at(input, full.start());
        for mat in HEX_TOKEN_RE.find_iter(body) {
            let candidate = mat.as_str();
            if !looks_like_git_sha(candidate) {
                continue;
            }
            let exists = *sha_cache.entry(candidate.to_owned()).or_insert_with(|| {
                Command::new("git")
                    .current_dir(repo_root)
                    .args(["cat-file", "-e", candidate])
                    .output()
                    .is_ok_and(|out| out.status.success())
            });
            if !exists {
                bail!(
                    "line {line}: <code> contains unknown Git SHA `{candidate}` (add `data-no-check` if this is not a commit SHA)"
                );
            }
        }
    }
    Ok(())
}

fn looks_like_git_sha(token: &str) -> bool {
    (7..=40).contains(&token.len())
        && token.bytes().all(|b| b.is_ascii_hexdigit())
        && token.bytes().any(|b| b.is_ascii_digit())
        && token
            .bytes()
            .any(|b| matches!(b, b'a'..=b'f' | b'A'..=b'F'))
}

#[cfg(test)]
mod tests {
    use super::{check_forbidden_tags, looks_like_git_sha, output_path_for};
    use std::path::Path;

    #[test]
    fn output_path_strips_page_suffix_and_refuses_other_extensions() {
        assert_eq!(
            output_path_for(Path::new("scratch/ship-review.page.html")).unwrap(),
            Path::new("scratch/ship-review.html")
        );
        assert!(output_path_for(Path::new("scratch/ship-review.html")).is_err());
    }

    #[test]
    fn forbidden_tags_report_element_and_line() {
        let ok = "<h1>Title</h1>\n<!-- <script>ignored</script> -->\n<p>Plain prose</p>";
        assert!(check_forbidden_tags(ok).is_ok());
        let bad = "<h1>Title</h1>\n\n<script>alert(1)</script>";
        let err = check_forbidden_tags(bad).unwrap_err().to_string();
        assert!(err.contains("line 3"), "{err}");
        assert!(err.contains("<script>"), "{err}");
    }

    #[test]
    fn sha_detection_requires_digit_and_hex_letter() {
        assert!(looks_like_git_sha("2b6b03ad5e"));
        assert!(looks_like_git_sha("a1b2c3d"));
        assert!(!looks_like_git_sha("1234567"));
        assert!(!looks_like_git_sha(&"abcdef0"[..6]));
        assert!(!looks_like_git_sha("deadbeef"));
        assert!(!looks_like_git_sha("feature"));
    }
}
