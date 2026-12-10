//! Measure Wave memory against its size targets without changing launch input.

use std::collections::BTreeMap;
use std::path::Path;

use crate::config::Config;
use crate::error::CoreError;
use crate::prompt::{count_tokens, Document, DocumentSource};
use crate::work_context::WorkContextWalk;

/// Keys in the `context.budgets` configuration block.
#[derive(
    schemars::JsonSchema,
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum BudgetKey {
    MemoryTokens,
    MemoryBytes,
}

impl BudgetKey {
    pub const ALL: [Self; 2] = [Self::MemoryTokens, Self::MemoryBytes];

    pub fn default_limit(self) -> usize {
        match self {
            Self::MemoryTokens => 4_000,
            Self::MemoryBytes => 32 * 1024,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::MemoryTokens => "memory_tokens",
            Self::MemoryBytes => "memory_bytes",
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub struct BudgetLimit {
    pub value: usize,
    pub source: String,
}

#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub struct ContextBudgets(BTreeMap<BudgetKey, BudgetLimit>);

impl ContextBudgets {
    pub fn load(checkout: &Path, walk: &WorkContextWalk, home: &Path) -> Result<Self, CoreError> {
        let mut layers = crate::config::context_config_layers(checkout, walk, home)?;
        // Measuring authored documents needs their budgets, not a valid provider
        // selection or the documents a future launch would request.
        for layer in &mut layers {
            if let Some(values) = layer.value.as_mapping_mut() {
                values.retain(|key, _| key.as_str() == Some("context"));
                if let Some(context) = values
                    .get_mut("context")
                    .and_then(serde_yaml_ng::Value::as_mapping_mut)
                {
                    context.retain(|key, _| key.as_str() == Some("budgets"));
                }
            }
        }
        let resolved = crate::config::settings::resolve_layers(&layers, None)?;
        Self::resolve(&resolved.config)
    }

    pub fn resolve(config: &Config) -> Result<Self, CoreError> {
        let limits: BTreeMap<_, _> = BudgetKey::ALL
            .into_iter()
            .map(|key| {
                let value = config
                    .context
                    .budgets
                    .get(&key)
                    .copied()
                    .unwrap_or(key.default_limit());
                let source = config
                    .context_budget_sources
                    .get(&key)
                    .cloned()
                    .unwrap_or_else(|| {
                        if config.context.budgets.contains_key(&key) {
                            "provided config"
                        } else {
                            "default"
                        }
                        .into()
                    });
                (key, BudgetLimit { value, source })
            })
            .collect();
        for (key, limit) in &limits {
            if limit.value == 0 {
                return Err(CoreError::ExecutionFailed(format!(
                    "context.budgets.{} must be positive ({})",
                    key.name(),
                    limit.source
                )));
            }
        }
        Ok(Self(limits))
    }

    pub fn limit(&self, key: BudgetKey) -> usize {
        self.0[&key].value
    }
}

#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub struct ContextUsage {
    pub source: String,
    pub tokens: usize,
    pub bytes: usize,
    pub token_limit: usize,
    pub byte_limit: usize,
}

fn tokens_in(text: &str) -> usize {
    if text.is_empty() {
        0
    } else {
        count_tokens(text)
    }
}

#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub struct ContextBudgetReport {
    pub budgets: ContextBudgets,
    pub usage: Vec<ContextUsage>,
}

impl ContextBudgetReport {
    pub fn render(&self) -> String {
        let mut lines = vec!["Memory size targets (cl100k_base tokens; UTF-8 bytes). Query after edits: `lf memory budget`. Targets do not truncate input or refuse launches.".into()];
        for (key, limit) in &self.budgets.0 {
            lines.push(format!(
                "{}: {} ({})",
                key.name(),
                limit.value,
                limit.source
            ));
        }
        for usage in &self.usage {
            lines.push(format!(
                "{}: {}/{} tokens, {}/{} bytes; over by {} tokens, {} bytes",
                usage.source,
                usage.tokens,
                usage.token_limit,
                usage.bytes,
                usage.byte_limit,
                usage.tokens.saturating_sub(usage.token_limit),
                usage.bytes.saturating_sub(usage.byte_limit)
            ));
        }
        lines.join("\n")
    }
}

pub fn measure_context(docs: &[Document], budgets: ContextBudgets) -> ContextBudgetReport {
    let memories: Vec<_> = docs
        .iter()
        .filter(|doc| {
            matches!(
                doc.source,
                DocumentSource::RepoMemory | DocumentSource::WorkMemory
            )
        })
        .collect();
    let usage = (!memories.is_empty())
        .then(|| ContextUsage {
            source: memories
                .iter()
                .map(|doc| doc.path.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            tokens: memories.iter().map(|doc| tokens_in(&doc.content)).sum(),
            bytes: memories.iter().map(|doc| doc.content.len()).sum(),
            token_limit: budgets.limit(BudgetKey::MemoryTokens),
            byte_limit: budgets.limit(BudgetKey::MemoryBytes),
        })
        .into_iter()
        .collect();
    ContextBudgetReport { budgets, usage }
}

#[cfg(test)]
mod tests {
    use super::{measure_context, BudgetKey, ContextBudgets};
    use crate::config::Config;
    use crate::prompt::{Document, DocumentSource};

    #[test]
    fn context_targets_measure_without_changing_sources() {
        let repo = tempfile::tempdir().unwrap();
        let config = Config {
            context: crate::config::ContextConfig {
                budgets: [(BudgetKey::MemoryBytes, 1)].into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let docs = vec![Document {
            path: "MEMORY.md".into(),
            content: "😀 exact source\r\n".repeat(1000),
            source: DocumentSource::RepoMemory,
        }];
        let budgets = ContextBudgets::resolve(&config).unwrap();
        let report = measure_context(&docs, budgets);
        assert_eq!(report.usage[0].bytes, docs[0].content.len());
        assert!(report.render().contains("over by"));
        assert!(!repo.path().join(".lf").exists());
    }
}
