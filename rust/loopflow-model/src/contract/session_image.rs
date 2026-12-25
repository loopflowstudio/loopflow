use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionImageSaved {
    pub path: String,
    pub byte_count: usize,
}

/// Private image bytes in the wire's standard base64 encoding.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct ImageBase64(pub String);

impl std::fmt::Debug for ImageBase64 {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "ImageBase64({} encoded bytes)", self.0.len())
    }
}
