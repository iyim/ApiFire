//! Data model shared between the parser, the view model and the JSON
//! messages the web page receives.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Param {
    pub name: String,
    /// `path` | `query` | `header` | `cookie` | `body`
    pub location: String,
    pub java_type: String,
    /// editor kind: string | integer | number | boolean | array | object
    pub kind: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_value: Option<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub line: u32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BodySchema {
    pub json_type: String,
    pub raw_type: String,
    #[serde(default)]
    pub fields: Vec<Param>,
    #[serde(default)]
    pub example: Value,
    #[serde(default)]
    pub missing: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Endpoint {
    pub id: String,
    pub module: String,
    pub package: String,
    pub class_name: String,
    pub class_file: String,
    pub class_line: u32,
    pub class_summary: String,
    pub method_name: String,
    pub http_methods: Vec<String>,
    pub paths: Vec<String>,
    pub summary: String,
    pub method_line: u32,
    pub deprecated: bool,
    pub params: Vec<Param>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<BodySchema>,
    pub produces: Vec<String>,
    pub consumes: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KV {
    pub name: String,
    #[serde(default)]
    pub value: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Environment {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub headers: Vec<KV>,
    #[serde(default)]
    pub variables: Vec<KV>,
    /// `global` | `project` | `override` (computed when merging; not persisted)
    #[serde(default)]
    pub origin: String,
    #[serde(default)]
    pub overridden: bool,
}

impl Environment {
    pub fn strip(&self) -> Environment {
        Environment {
            origin: String::new(),
            overridden: false,
            ..self.clone()
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectEnvDoc {
    #[serde(default)]
    pub overrides: Vec<Environment>,
    #[serde(default)]
    pub envs: Vec<Environment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<String>,
    /// Project-scoped variables, usable in environment URLs/headers/variables
    /// and request fields through `{{name}}`. They take precedence over
    /// same-named environment variables.
    #[serde(default)]
    pub variables: Vec<KV>,
}

/// 64-bit FNV-1a, hex. Used to key per-project storage.
pub fn fnv1a_hex(s: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}
