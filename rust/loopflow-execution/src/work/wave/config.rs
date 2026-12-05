use loopflow_definitions::text::split_frontmatter;
use serde::{Deserialize, Serialize};
use serde_yaml_ng::{Mapping, Value};
use std::path::{Path, PathBuf};
use tracing::warn;

#[derive(Debug, thiserror::Error)]
pub enum WaveConfigError {
    #[error("invalid Wave path {0:?}")]
    InvalidPath(String),
    #[error("failed to read {path}: {source}")]
    Read {
        path: std::path::PathBuf,
        source: std::io::Error,
    },
    #[error("invalid wave config in {path}: {source}")]
    Parse {
        path: std::path::PathBuf,
        source: serde_yaml_ng::Error,
    },
}

/// The key only a Wave's `config.yaml` carries; every other key is shared
/// `Config` layered over the repository's (see `crate::config::load_wave_config`).
const WAVE_ONLY_KEYS: [&str; 1] = ["id"];

/// Provider bindings are separate from settings. The import carries the Linear initiative.
const RETIRED_WAVE_KEYS: [&str; 2] = ["linear", "chat"];

/// The Wave's own identity from its `config.yaml`.
#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct WaveConfig {
    pub id: Option<loopflow_model::id::WaveId>,
}

/// Read the Wave's identity.
pub fn read_wave_config(repo: &Path, name: &str) -> Option<WaveConfig> {
    match try_read_wave_config(repo, name) {
        Ok(config) => config,
        Err(err) => {
            warn!(error = %err, "failed to read wave config");
            None
        }
    }
}

/// Read the Wave's identity and surface a malformed file to
/// callers that must fail closed before starting external side effects.
pub(crate) fn try_read_wave_config(
    repo: &Path,
    name: &str,
) -> Result<Option<WaveConfig>, WaveConfigError> {
    let Some((path, mapping)) = read_wave_file(repo, name)? else {
        return Ok(None);
    };
    serde_yaml_ng::from_value(Value::Mapping(mapping))
        .map(Some)
        .map_err(|source| WaveConfigError::Parse { path, source })
}

/// The Wave's shared `Config` values and the file they came from, without
/// its own identity.
pub(crate) fn read_wave_layer(
    repo: &Path,
    name: &str,
) -> Result<Option<(PathBuf, Value)>, WaveConfigError> {
    let Some((path, mut mapping)) = read_wave_file(repo, name)? else {
        return Ok(None);
    };
    for key in WAVE_ONLY_KEYS.iter().chain(&RETIRED_WAVE_KEYS) {
        mapping.remove(*key);
    }
    Ok(Some((path, Value::Mapping(mapping))))
}

/// The graph the Wave or its nearest ancestor selects for its Tasks.
pub fn wave_graph(repo: &Path, name: &str) -> Result<Option<String>, WaveConfigError> {
    let paths = loopflow_storage::work::wave::wave_path_prefixes(name)
        .ok_or_else(|| WaveConfigError::InvalidPath(name.into()))?;
    for path in paths.rev() {
        let Some((_, layer)) = read_wave_layer(repo, path)? else {
            continue;
        };
        let graph = ["graph", "workflow"]
            .iter()
            .find_map(|key| layer.get(*key)?.as_str().map(str::to_owned));
        if graph.is_some() {
            return Ok(graph);
        }
    }
    Ok(None)
}

/// The Wave's `config.yaml`, or else its GOAL.md frontmatter.
///
/// Released lf reads Wave settings from GOAL.md frontmatter, so a checkout keeps
/// that frontmatter while either build may run in it; a Wave without
/// `config.yaml` reads the keys `config.yaml` holds from it. LOO-640 removes
/// this fallback once a release reading `config.yaml` is installed.
fn read_wave_file(repo: &Path, name: &str) -> Result<Option<(PathBuf, Mapping)>, WaveConfigError> {
    let Some((path, content)) = wave_yaml(repo, name)? else {
        return Ok(None);
    };
    let mapping = if path == goal_path(repo, name) {
        parse_goal_settings(&path, &content)
    } else {
        parse_mapping(&path, &content)
    };
    Ok(Some((path, mapping)))
}

#[derive(Debug)]
pub(super) struct LegacyWave {
    pub id: Option<loopflow_model::id::WaveId>,
    pub description: Option<String>,
    pub settings: std::collections::BTreeMap<String, serde_json::Value>,
    pub initiative: Option<String>,
}

/// task_ee98b54cfeb64fe1bff4d6812a9bc41a removes the legacy readers and import.
pub(super) fn legacy_wave(repo: &Path, name: &str) -> Result<Option<LegacyWave>, WaveConfigError> {
    let Some(directory) = legacy_directory(repo, name) else {
        return Ok(None);
    };
    let goal = directory.join("GOAL.md");
    let config = directory.join("config.yaml");
    let goal_text = read_legacy_file(&goal)?;
    let config_text = read_legacy_file(&config)?;
    if goal_text.is_none() && config_text.is_none() {
        return Ok(None);
    }
    let (frontmatter, body) = goal_text
        .as_deref()
        .map(|text| split_frontmatter(text).unwrap_or(("", text)))
        .unwrap_or_default();
    let (path, text) = config_text
        .as_deref()
        .map_or((&goal, frontmatter), |text| (&config, text));
    let parse = |source| WaveConfigError::Parse {
        path: path.clone(),
        source,
    };
    let mapping = serde_yaml_ng::from_str::<Option<Mapping>>(text)
        .map_err(parse)?
        .unwrap_or_default();
    let mut document = Value::Mapping(mapping);
    crate::config::keys::fold(&mut document);
    let mut identity: WaveConfig = serde_yaml_ng::from_value(document.clone()).map_err(parse)?;
    let binding = |values: &Value| {
        values
            .get("linear")
            .and_then(|linear| linear.get("initiative"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
    };
    let mut initiative = binding(&document);
    if config_text.is_some() && !frontmatter.is_empty() {
        let goal_metadata = Value::Mapping(parse_goal_settings(&goal, frontmatter));
        identity.id = identity.id.or_else(|| {
            serde_yaml_ng::from_value::<WaveConfig>(goal_metadata.clone())
                .ok()?
                .id
        });
        initiative = initiative.or_else(|| binding(&goal_metadata));
    }
    let values = document
        .as_mapping_mut()
        .expect("folding retains a mapping");
    for key in WAVE_ONLY_KEYS.iter().chain(&RETIRED_WAVE_KEYS) {
        values.remove(*key);
    }
    crate::config::settings::filter_file_preferences(
        &mut document,
        &path,
        crate::config::ConfigSource::Repository,
        crate::config::settings::SettingScope::Wave,
    );
    let settings = serde_yaml_ng::from_value(document).map_err(parse)?;
    Ok(Some(LegacyWave {
        id: identity.id,
        settings,
        initiative,
        description: (!body.trim().is_empty()).then(|| body.to_owned()),
    }))
}

pub(crate) fn legacy_directory(repo: &Path, name: &str) -> Option<PathBuf> {
    let parts = loopflow_model::id::work_path_segments(name)?;
    let mut path = repo.to_owned();
    for part in [".lf", "wave"].into_iter().chain(parts) {
        path.push(part);
        if crate::observe::is_symlink(&path) {
            return None;
        }
    }
    Some(path)
}

pub(super) fn has_legacy_files(repo: &Path, name: &str) -> bool {
    legacy_directory(repo, name).is_some_and(|directory| {
        ["GOAL.md", "config.yaml"].iter().any(|file| {
            let path = directory.join(file);
            !crate::observe::is_symlink(&path) && crate::observe::is_file(&path)
        })
    })
}

fn read_legacy_file(path: &Path) -> Result<Option<String>, WaveConfigError> {
    if crate::observe::is_symlink(path) {
        return Ok(None);
    }
    match crate::observe::read_to_string(path) {
        Ok(content) => Ok(Some(content)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(WaveConfigError::Read {
            path: path.to_owned(),
            source,
        }),
    }
}

fn wave_yaml(repo: &Path, name: &str) -> Result<Option<(PathBuf, String)>, WaveConfigError> {
    if loopflow_model::id::work_path_segments(name).is_none() {
        return Err(WaveConfigError::InvalidPath(name.into()));
    }
    let Some(directory) = legacy_directory(repo, name) else {
        return Ok(None);
    };
    let path = directory.join("config.yaml");
    if let Some(content) = read_legacy_file(&path)? {
        return Ok(Some((path, content)));
    }
    goal_yaml(directory.join("GOAL.md"))
}

fn goal_yaml(path: PathBuf) -> Result<Option<(PathBuf, String)>, WaveConfigError> {
    let Some(content) = read_legacy_file(&path)? else {
        return Ok(None);
    };
    let frontmatter = split_frontmatter(&content)
        .map(|(yaml, _)| yaml.to_owned())
        .unwrap_or_default();
    Ok(Some((path, frontmatter)))
}

fn parse_goal_settings(path: &Path, content: &str) -> Mapping {
    let mut mapping = parse_mapping(path, content);
    let shared = crate::config::wave_config_keys();
    mapping.retain(|key, _| {
        key.as_str().is_some_and(|key| {
            WAVE_ONLY_KEYS.contains(&key)
                || RETIRED_WAVE_KEYS.contains(&key)
                || shared.contains(key)
        })
    });
    mapping
}

fn parse_mapping(path: &Path, content: &str) -> Mapping {
    let mapping = crate::config::reader::parse(content, path);
    let mut document = Value::Mapping(mapping);
    crate::config::keys::fold(&mut document);
    match document {
        Value::Mapping(mapping) => mapping,
        _ => unreachable!("folding keeps a mapping"),
    }
}

fn goal_description(repo: &Path, name: &str) -> Result<Option<String>, WaveConfigError> {
    let Some(directory) = legacy_directory(repo, name) else {
        return Ok(None);
    };
    Ok(
        read_legacy_file(&directory.join("GOAL.md"))?.and_then(|text| {
            let body = split_frontmatter(&text).map_or(text.as_str(), |(_, body)| body);
            (!body.trim().is_empty()).then(|| body.to_owned())
        }),
    )
}

pub fn read_wave_summary(repo: &Path, name: &str) -> Result<String, WaveConfigError> {
    Ok(goal_description(repo, name)?.map_or_else(String::new, |goal| wave_summary(&goal)))
}

/// Goal projected by the legacy Wave commands while their wire types move to Work.
pub fn saved_wave_summary(
    store: &loopflow_storage::sqlite::SqliteStore,
    wave: &super::Wave,
    checkout: &Path,
) -> anyhow::Result<String> {
    let id = loopflow_model::id::WorkId::parse(wave.id().as_str())?;
    let (description, imported) = store.work_brief(&id, wave.slug())?;
    if description.is_some() || imported {
        return Ok(description.map_or_else(String::new, |body| wave_summary(&body)));
    }
    Ok(read_wave_summary(checkout, wave.slug())?)
}

pub(crate) fn wave_summary(content: &str) -> String {
    let objective = markdown_section(content, "Objective");
    let summary = first_paragraph(&objective);
    if summary.is_empty() {
        first_prose_paragraph(content)
    } else {
        summary
    }
}

fn goal_path(repo: &Path, name: &str) -> PathBuf {
    repo.join(".lf/wave").join(name).join("GOAL.md")
}

fn markdown_section(content: &str, heading: &str) -> String {
    let marker = format!("## {heading}");
    let mut in_section = false;
    let mut lines = Vec::new();
    for line in content.lines() {
        if line.trim() == marker {
            in_section = true;
            continue;
        }
        if in_section && line.trim_start().starts_with("## ") {
            break;
        }
        if in_section {
            lines.push(line);
        }
    }
    lines.join("\n").trim().to_string()
}

fn first_paragraph(content: &str) -> String {
    content
        .split("\n\n")
        .map(|paragraph| paragraph.split_whitespace().collect::<Vec<_>>().join(" "))
        .find(|paragraph| !paragraph.is_empty())
        .unwrap_or_default()
}

fn first_prose_paragraph(content: &str) -> String {
    content
        .split("\n\n")
        .map(str::trim)
        .filter(|paragraph| !paragraph.is_empty())
        .filter(|paragraph| !paragraph.starts_with('#'))
        .map(|paragraph| paragraph.split_whitespace().collect::<Vec<_>>().join(" "))
        .next()
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::{read_wave_config, read_wave_layer, read_wave_summary};
    use std::path::Path;

    struct ConfigRepo {
        repo: tempfile::TempDir,
    }

    impl ConfigRepo {
        fn new() -> Self {
            let repo = tempfile::tempdir().unwrap();
            std::fs::create_dir_all(repo.path().join(".lf/wave/scan")).unwrap();
            Self { repo }
        }
        fn path(&self) -> &Path {
            self.repo.path()
        }
        fn write(&self, content: &str) -> std::io::Result<()> {
            std::fs::write(self.path().join(".lf/wave/scan/GOAL.md"), content)
        }
        fn write_config(&self, content: &str) {
            std::fs::write(self.path().join(".lf/wave/scan/config.yaml"), content).unwrap();
        }
        fn layer(&self) -> serde_yaml_ng::Value {
            read_wave_layer(self.path(), "scan").unwrap().unwrap().1
        }
    }

    #[test]
    fn authored_waves_use_only_the_lf_directory() {
        let repo = ConfigRepo::new();
        let unrelated = repo.path().join("wave/scan");
        std::fs::create_dir_all(&unrelated).unwrap();
        let original = "agent: unrelated\n";
        std::fs::write(unrelated.join("config.yaml"), original).unwrap();
        assert!(read_wave_config(repo.path(), "scan").is_none());

        repo.write_config("agent: claude\n");
        assert_eq!(repo.layer()["agent"].as_str(), Some("claude"));
        assert_eq!(
            std::fs::read_to_string(unrelated.join("config.yaml")).unwrap(),
            original
        );
    }

    #[test]
    fn retired_wave_keys_stay_out_of_the_shared_layer() {
        let repo = ConfigRepo::new();
        repo.write_config(
            "agent: claude\nchat:\n  channel_id: \"1\"\nlinear:\n  initiative: lin-123\n",
        );
        let layer = repo.layer();
        assert_eq!(layer["agent"].as_str(), Some("claude"));
        assert!(layer.get("chat").is_none());
        assert!(layer.get("linear").is_none());
    }

    #[test]
    fn config_yaml_wins_over_goal_frontmatter() {
        let repo = ConfigRepo::new();
        repo.write("---\nowner: jack\nagent: codex\nid: 6155f18a-1b7f-418c-9af3-8d6fa5ce4989\n---\nDrive the work.\n")
            .unwrap();
        assert_eq!(repo.layer()["agent"].as_str(), Some("codex"));
        assert!(repo.layer().get("owner").is_none());
        assert!(repo.layer().get("id").is_none());
        assert!(read_wave_config(repo.path(), "scan").unwrap().id.is_some());

        repo.write_config("agent: claude\n");
        assert_eq!(repo.layer()["agent"].as_str(), Some("claude"));
        assert!(read_wave_config(repo.path(), "scan").unwrap().id.is_none());

        // An empty file still replaces the old frontmatter.
        for empty in ["", " \n", "# No overrides\n", "null\n"] {
            repo.write_config(empty);
            assert!(repo.layer().as_mapping().unwrap().is_empty());
            assert!(read_wave_config(repo.path(), "scan").unwrap().id.is_none());
        }
    }

    #[test]
    fn read_wave_summary_prefers_the_objective() {
        let temp = ConfigRepo::new();
        temp.write(
            "---\nagent: codex\n---\n\n## Objective\n\nKeep the system\nboring.\n\n## Process\n\nDo the work.\n",
        )
        .expect("write");

        assert_eq!(
            read_wave_summary(temp.path(), "scan").expect("summary"),
            "Keep the system boring."
        );
    }

    #[test]
    fn read_wave_config_returns_none_for_missing() {
        let temp = ConfigRepo::new();
        assert!(read_wave_config(temp.path(), "nonexistent").is_none());
    }
}
