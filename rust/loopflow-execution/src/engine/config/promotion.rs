//! Move a personal Wave declaration to the repository section of the same file.
use std::path::PathBuf;

use anyhow::{ensure, Context, Result};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::config::files::{self, edit, Destination, Editable};
use crate::config::settings::EffectiveSetting;

fn broader(source: &Destination) -> Option<Destination> {
    match source {
        Destination::PersonalWave { repository, .. } => Some(Destination::PersonalRepository {
            repository: repository.clone(),
        }),
        _ => None,
    }
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Availability {
    None,
    Move { destination: Destination },
}

pub(super) fn offer_moves(files: &mut [super::ScopeFile]) {
    for index in 0..files.len() {
        let Some(destination) = broader(&files[index].destination) else {
            continue;
        };
        let Some(other) = files
            .iter()
            .position(|file| file.destination == destination)
        else {
            continue;
        };
        let [source, receiving] = files
            .get_disjoint_mut([index, other])
            .expect("a broader destination is distinct");
        for (key, slot) in &mut source.slots {
            let Some(broader_slot) = receiving.slots.get(key) else {
                continue;
            };
            if matches!(broader_slot.declared, super::Authored::Absent)
                && matches!(slot.declared, super::Authored::Present { .. })
            {
                slot.promotion = Availability::Move {
                    destination: destination.clone(),
                };
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Review {
    pub changes: Vec<FilePreview>,
    pub effective: EffectiveSetting,
    pub receipt: Receipt,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FilePreview {
    pub path: PathBuf,
    pub patch: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Receipt {
    pub source: edit::Applied,
    pub receiving: edit::Applied,
}

impl Receipt {
    fn inverse(&self) -> Self {
        fn reverse(edit: &edit::Applied) -> edit::Applied {
            edit::Applied {
                before: edit.after.clone(),
                after: edit.before.clone(),
            }
        }
        Self {
            source: reverse(&self.source),
            receiving: reverse(&self.receiving),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Preview,
    Confirm { review: Review },
    Undo { receipt: Receipt },
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Outcome {
    Preview { review: Review },
    Applied { receipt: Receipt },
}

struct Move<'a> {
    source: &'a Editable,
    receiving: &'a Editable,
    key: &'a str,
}

impl Move<'_> {
    fn forward(&self, document: &mut serde_yaml_ng::Value) -> Result<Receipt> {
        let receiving = edit::Setting::catalogued(self.receiving, self.key);
        ensure!(
            receiving.entries(document)?.is_empty(),
            "{} already contains {}",
            self.receiving.path.display(),
            self.key
        );
        let source = edit::Setting::catalogued(self.source, self.key);
        let before = source.entries(document)?;
        let mut normalized = document.clone();
        crate::config::normalize_preferences(&mut normalized);
        let value = source
            .declared(&normalized, &before)?
            .context("the source declaration is absent; refresh Settings")?;
        let receiving = receiving.prepare(
            document,
            &[],
            &edit::Change::Set {
                value: serde_yaml_ng::to_string(&value)?,
            },
        )?;
        let source = source.prepare(document, &before, &edit::Change::Reset)?;
        Ok(Receipt { source, receiving })
    }

    fn restore(&self, document: &mut serde_yaml_ng::Value, receipt: &Receipt) -> Result<()> {
        for (address, applied) in [
            (self.source, &receipt.source),
            (self.receiving, &receipt.receiving),
        ] {
            edit::Setting::catalogued(address, self.key).prepare(
                document,
                &applied.before,
                &edit::Change::Restore {
                    entries: applied.after.clone(),
                },
            )?;
        }
        Ok(())
    }
}

pub fn run(
    source: &Destination,
    key: &str,
    wave: Option<&str>,
    action: &Action,
) -> Result<Outcome> {
    let repository = source.repository().context("select a checkout")?;
    let receiving = broader(source)
        .context(files::SHARED_READ_ONLY)?
        .editable()?;
    let source = source.editable()?;
    for address in [&source, &receiving] {
        super::validate_edit(address, key)?;
    }
    let operation = Move {
        source: &source,
        receiving: &receiving,
        key,
    };
    let _lock = files::lock(&source.path)?;
    let mut document = edit::Document::read(&source)?;
    let (receipt, text) = match action {
        Action::Undo { receipt } => {
            let inverse = receipt.inverse();
            operation.restore(&mut document.value, &inverse)?;
            (inverse, document.edited_text()?)
        }
        Action::Preview | Action::Confirm { .. } => {
            let receipt = operation.forward(&mut document.value)?;
            let text = document.edited_text()?;
            let effective = crate::observe::preview_file(&source.path, &text, || {
                super::scope::projected_setting(repository, wave, key)
            })?;
            let review = Review {
                changes: vec![FilePreview {
                    path: source.path.clone(),
                    patch: edit::preview(&document.original.text, &text),
                }],
                effective,
                receipt,
            };
            if !matches!(action, Action::Confirm { review: expected } if expected == &review) {
                return Ok(Outcome::Preview { review });
            }
            (review.receipt, text)
        }
    };
    document.original.write(&text)?;
    Ok(Outcome::Applied { receipt })
}

#[cfg(test)]
mod tests {
    use super::{run, Action, Outcome};
    use crate::config::environment::EnvVarGuard;
    use crate::config::files::Destination;
    use crate::engine::config::{get, set};
    use loopflow_test_support::TestRepo;

    #[test]
    fn repository_settings_cannot_move_to_the_committed_file() {
        let repo = TestRepo::new();
        let mine = Destination::PersonalRepository {
            repository: repo.path().into(),
        };
        let key = "context.diff";
        repo.create_file(".lf/config.local.yaml", "context: {diff: true}\n");
        let error = run(&mine, key, None, &Action::Preview).unwrap_err();
        assert_eq!(error.to_string(), super::files::SHARED_READ_ONLY);
        assert!(!repo.path().join(".lf/config.yaml").exists());
        assert_eq!(get(&mine, key).unwrap().value, true);
    }

    #[test]
    fn moving_within_the_private_file_rechecks_the_effective_result() {
        let _lock = loopflow_test_support::env_lock().lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let _home = EnvVarGuard::set("LF_HOME", home.path().to_str().unwrap());
        let repo = TestRepo::new();
        repo.create_file(
            ".lf/wave/design/config.yaml",
            "id: 8ae21a68-8940-4553-a3ab-135133925e35\n",
        );
        let wave = Destination::PersonalWave {
            repository: repo.path().into(),
            wave: "design".into(),
        };
        let private = super::broader(&wave).unwrap();
        let key = "context.docs";
        set(&wave, key, "[wave.md]").unwrap();
        let perform = |action| run(&wave, key, Some("design"), &action).unwrap();
        let Outcome::Preview { review } = perform(Action::Preview) else {
            panic!("expected preview")
        };
        assert_eq!(review.changes.len(), 1);
        repo.create_file(".lf/config.yaml", "context: {docs: [repo.md]}\n");
        let Outcome::Preview { review } = perform(Action::Confirm { review }) else {
            panic!("changed effective result needs review")
        };
        assert_eq!(
            serde_json::to_value(&review.effective.value).unwrap(),
            serde_json::json!(["repo.md", "wave.md"])
        );
        let Outcome::Applied { receipt } = perform(Action::Confirm { review }) else {
            panic!("expected move")
        };
        assert!(get(&wave, key).unwrap().value.is_null());
        set(&wave, "yolo", "false").unwrap();
        perform(Action::Undo { receipt });
        assert!(get(&private, key).unwrap().value.is_null());
        assert_eq!(get(&wave, "yolo").unwrap().value, false);
        assert_eq!(
            serde_json::to_value(get(&wave, key).unwrap().value).unwrap(),
            serde_json::json!(["wave.md"])
        );
    }
}
