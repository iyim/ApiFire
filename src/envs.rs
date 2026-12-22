//! Environments: a global library plus per-project overrides / own entries.

use crate::model::{Environment, KV, ProjectEnvDoc, fnv1a_hex};
use openidea_plugin::{Error, host};

const GLOBAL_ENVS: &str = "apifire.envs.global";

fn project_env_key(root: &str) -> String {
    format!("apifire.envs.project.{}", fnv1a_hex(root))
}
fn project_active_key(root: &str) -> String {
    format!("apifire.active.project.{}", fnv1a_hex(root))
}

const DEFAULT_LOCAL_BASE: &str = "http://localhost:8080";

fn default_env(base_url: Option<&str>) -> Environment {
    Environment {
        id: "local".to_string(),
        name: "本地".to_string(),
        base_url: base_url.unwrap_or(DEFAULT_LOCAL_BASE).to_string(),
        headers: Vec::<KV>::new(),
        variables: Vec::new(),
        origin: String::new(),
        overridden: false,
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct ServerConfig {
    port: Option<u16>,
    context_path: Option<String>,
}

impl ServerConfig {
    fn absorb(&mut self, other: ServerConfig) {
        if self.port.is_none() {
            self.port = other.port;
        }
        if self.context_path.is_none() {
            self.context_path = other.context_path;
        }
    }
    fn complete(&self) -> bool {
        self.port.is_some() && self.context_path.is_some()
    }
}

/// A scalar value: optional quotes, an inline comment, or `${ENV:default}`.
fn resolve_scalar(raw: &str) -> Option<String> {
    let mut v = raw.split('#').next().unwrap_or(raw).trim();
    v = v.trim_matches('"').trim_matches('\'').trim();
    if let Some(inner) = v.strip_prefix("${").and_then(|s| s.strip_suffix('}')) {
        let (_, default) = inner.rsplit_once(':')?;
        v = default.trim().trim_matches('"').trim_matches('\'').trim();
    }
    (!v.is_empty()).then(|| v.to_string())
}

fn parse_port_value(raw: &str) -> Option<u16> {
    let v = resolve_scalar(raw)?;
    let port: u16 = v.split_whitespace().next()?.parse().ok()?;
    (port > 0).then_some(port)
}

/// `server.servlet.context-path=/gw` → `/gw` (always with a leading slash).
fn parse_context_value(raw: &str) -> Option<String> {
    let v = resolve_scalar(raw)?;
    let v = v.split_whitespace().next()?.trim_end_matches('/');
    if v.is_empty() {
        return None;
    }
    Some(if v.starts_with('/') { v.to_string() } else { format!("/{v}") })
}

fn context_key(key: &str) -> bool {
    matches!(
        key,
        "server.servlet.context-path"
            | "server.servlet.contextPath"
            | "server.context-path"
            | "server.contextPath"
    )
}

/// Spring `application.properties`: `server.port=8081`,
/// `server.servlet.context-path=/gw`.
fn properties_config(text: &str) -> ServerConfig {
    let mut cfg = ServerConfig::default();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('!') {
            continue;
        }
        let (key, value) = match line.split_once('=').or_else(|| line.split_once(':')) {
            Some(kv) => kv,
            None => continue,
        };
        let key = key.trim();
        if key == "server.port" && cfg.port.is_none() {
            cfg.port = parse_port_value(value);
        } else if context_key(key) && cfg.context_path.is_none() {
            cfg.context_path = parse_context_value(value);
        }
    }
    cfg
}

/// Spring `application.yml/yaml`:
/// ```yaml
/// server:
///   port: 8081
///   servlet:
///     context-path: /gw
/// ```
/// Also accepts flat `server.port` / `server.servlet.context-path` keys and
/// the one-line `server: { port: 8081 }` map.
fn yaml_config(text: &str) -> ServerConfig {
    let mut cfg = ServerConfig::default();
    let mut stack: Vec<(usize, String)> = Vec::new();
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim_end();
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed == "---" || trimmed == "..." || trimmed.starts_with("- ") {
            continue;
        }
        let indent = line.len() - trimmed.len();
        while stack.last().is_some_and(|(i, _)| *i >= indent) {
            stack.pop();
        }
        let Some((key, value)) = trimmed.split_once(':') else { continue };
        let key = key.trim().trim_matches('"').trim_matches('\'');
        if key.is_empty() {
            continue;
        }
        let value = value.trim();
        let full_key = stack
            .iter()
            .map(|(_, k)| k.as_str())
            .chain(std::iter::once(key))
            .collect::<Vec<_>>()
            .join(".");
        if value.is_empty() {
            stack.push((indent, key.to_string()));
            continue;
        }
        if let Some(inner) = value.strip_prefix('{').and_then(|v| v.strip_suffix('}')) {
            for part in inner.split(',') {
                let Some((k, v)) = part.split_once(':') else { continue };
                let k = k.trim().trim_matches('"').trim_matches('\'');
                let v = v.trim();
                if full_key == "server" {
                    if k == "port" && cfg.port.is_none() {
                        cfg.port = parse_port_value(v);
                    } else if k == "servlet" && cfg.context_path.is_none() {
                        if let Some(inner) = v.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
                            for part in inner.split(',') {
                                if let Some((k2, v2)) = part.split_once(':')
                                    && k2.trim().trim_matches('"').trim_matches('\'') == "context-path"
                                {
                                    cfg.context_path = parse_context_value(v2);
                                }
                            }
                        }
                    } else if context_key(&format!("server.{k}")) && cfg.context_path.is_none() {
                        cfg.context_path = parse_context_value(v);
                    }
                } else if context_key(&format!("{full_key}.{k}")) && cfg.context_path.is_none() {
                    cfg.context_path = parse_context_value(v);
                }
            }
            continue;
        }
        if full_key == "server.port" && cfg.port.is_none() {
            cfg.port = parse_port_value(value);
        } else if context_key(&full_key) && cfg.context_path.is_none() {
            cfg.context_path = parse_context_value(value);
        }
    }
    cfg
}

/// Reads `server.port` / `server.servlet.context-path` from the project's
/// Spring config (application.* first, then bootstrap.*). Test resources are
/// skipped; values missing from the first file are filled from the next one.
fn detect_server_config(project: &openidea_plugin::Project) -> ServerConfig {
    const GLOBS: [&str; 6] = [
        "**/application.properties",
        "**/application.yml",
        "**/application.yaml",
        "**/bootstrap.properties",
        "**/bootstrap.yml",
        "**/bootstrap.yaml",
    ];
    let mut files: Vec<String> = Vec::new();
    for glob in GLOBS {
        if let Ok(list) = project.find_files(glob, 40) {
            files.extend(list);
        }
    }
    let norm = |p: &str| p.replace('\\', "/").to_ascii_lowercase();
    files.retain(|p| !norm(p).contains("/src/test/"));
    files.sort_by_key(|p| {
        let path = norm(p);
        let name = path.rsplit('/').next().unwrap_or("").to_string();
        let rank = match name.as_str() {
            "application.properties" => 0,
            "application.yml" => 1,
            "application.yaml" => 2,
            "bootstrap.properties" => 3,
            "bootstrap.yml" => 4,
            _ => 5,
        };
        (rank, path.len())
    });
    files.dedup();
    let mut cfg = ServerConfig::default();
    for file in files {
        let Ok(text) = project.read_file(&file) else { continue };
        let parsed = if file.to_ascii_lowercase().ends_with(".properties") {
            properties_config(&text)
        } else {
            yaml_config(&text)
        };
        cfg.absorb(parsed);
        if cfg.complete() {
            break;
        }
    }
    cfg
}

fn detected_local_base(root: &str) -> Option<String> {
    let projects = host::projects().ok()?;
    let project = projects
        .into_iter()
        .find(|p| p.root().ok().as_deref() == Some(root))?;
    let cfg = detect_server_config(&project);
    if cfg.port.is_none() && cfg.context_path.is_none() {
        return None;
    }
    let port = cfg.port.unwrap_or(8080);
    let path = cfg.context_path.unwrap_or_default();
    Some(format!("http://localhost:{port}{path}"))
}

pub fn load_global() -> Vec<Environment> {
    host::storage::get(GLOBAL_ENVS)
        .ok()
        .flatten()
        .and_then(|s| serde_json::from_str::<Vec<Environment>>(&s).ok())
        .unwrap_or_default()
}

pub fn save_global(envs: &[Environment]) -> Result<(), Error> {
    let clean: Vec<Environment> = envs.iter().map(Environment::strip).collect();
    let s = serde_json::to_string(&clean).map_err(|e| Error::Invalid(e.to_string()))?;
    host::storage::set(GLOBAL_ENVS, &s)
}

pub fn load_project(root: &str) -> ProjectEnvDoc {
    host::storage::get(&project_env_key(root))
        .ok()
        .flatten()
        .and_then(|s| serde_json::from_str::<ProjectEnvDoc>(&s).ok())
        .unwrap_or_default()
}

pub fn save_project(root: &str, doc: &ProjectEnvDoc) -> Result<(), Error> {
    let mut d = doc.clone();
    d.overrides = d.overrides.iter().map(Environment::strip).collect();
    d.envs = d.envs.iter().map(Environment::strip).collect();
    let s = serde_json::to_string(&d).map_err(|e| Error::Invalid(e.to_string()))?;
    host::storage::set(&project_env_key(root), &s)
}

pub fn merge(global: &[Environment], doc: &ProjectEnvDoc) -> Vec<Environment> {
    let mut out: Vec<Environment> = Vec::new();
    for g in global {
        if let Some(o) = doc.overrides.iter().find(|o| o.id == g.id) {
            let mut e = o.strip();
            e.origin = "override".to_string();
            e.overridden = true;
            out.push(e);
        } else {
            let mut e = g.strip();
            e.origin = "global".to_string();
            out.push(e);
        }
    }
    for p in &doc.envs {
        if out.iter().any(|e| e.id == p.id) {
            continue;
        }
        let mut e = p.strip();
        e.origin = "project".to_string();
        out.push(e);
    }
    // An override whose global environment was deleted elsewhere stays
    // available as a project environment instead of disappearing.
    for o in &doc.overrides {
        if out.iter().any(|e| e.id == o.id) {
            continue;
        }
        let mut e = o.strip();
        e.origin = "project".to_string();
        out.push(e);
    }
    out
}

/// Project variables survive independently of environments: a global
/// environment can be shared while each project supplies its own values
/// (for example a gateway path prefix).
pub fn project_variables(root: &str) -> Vec<KV> {
    load_project(root).variables
}

pub fn save_project_variables(root: &str, variables: &[KV]) -> Result<(), Error> {
    let mut doc = load_project(root);
    doc.variables = variables
        .iter()
        .filter_map(|v| {
            let name = v.name.trim();
            (!name.is_empty()).then(|| KV {
                name: name.to_string(),
                value: v.value.clone(),
            })
        })
        .collect();
    save_project(root, &doc)
}

/// The built-in "本地" (local) environment: a manually configured entry is not
/// needed, so any `local` / `本地` entry is treated as the auto one.
fn is_local_env(e: &Environment) -> bool {
    e.id == "local" || e.name == "本地"
}

/// Environments in effect for a project and the active id.
pub fn effective(root: &str) -> (Vec<Environment>, String) {
    let global = load_global();
    let doc = load_project(root);
    let mut envs = merge(&global, &doc);
    // The local environment always exists and comes first. It is derived from
    // the project's Spring `server.port` / `context-path`, falling back to
    // localhost:8080, and is never persisted to the global library or the
    // project's own environments. Any manually configured `local`/`本地` entry
    // is redundant and is replaced by this auto one.
    let detected = detected_local_base(root);
    envs.retain(|e| !is_local_env(e));
    envs.insert(0, Environment {
        origin: "auto".to_string(),
        ..default_env(detected.as_deref())
    });
    // Default to the local environment; an explicit project choice wins.
    let active = doc
        .active
        .clone()
        .filter(|id| envs.iter().any(|e| &e.id == id))
        .unwrap_or_else(|| envs.first().map(|e| e.id.clone()).unwrap_or_default());
    (envs, active)
}

fn upsert(list: &mut Vec<Environment>, env: Environment) {
    if let Some(pos) = list.iter().position(|e| e.id == env.id) {
        list[pos] = env;
    } else {
        list.push(env);
    }
}

/// `scope` is `global` or `project` (project edits are overrides when the id
/// exists globally, otherwise project-only environments).
pub fn save_env(root: &str, scope: &str, env: &Environment) -> Result<(), Error> {
    let mut env = env.strip();
    if env.id.trim().is_empty() {
        env.id = format!("env-{}", fnv1a_hex(&format!("{}:{}", env.name, env.base_url)));
    }
    if scope == "global" {
        let mut global = load_global();
        upsert(&mut global, env);
        return save_global(&global);
    }
    let mut doc = load_project(root);
    let in_global = load_global().iter().any(|e| e.id == env.id);
    if in_global {
        let mut list = doc.overrides.clone();
        upsert(&mut list, env);
        doc.overrides = list;
    } else {
        let mut list = doc.envs.clone();
        upsert(&mut list, env);
        doc.envs = list;
    }
    save_project(root, &doc)
}

pub fn delete_env(root: &str, scope: &str, id: &str) -> Result<(), Error> {
    if scope == "global" {
        let mut global = load_global();
        global.retain(|e| e.id != id);
        save_global(&global)?;
        // a project that overrode it keeps its version as a project-only env
        let mut doc = load_project(root);
        if let Some(pos) = doc.overrides.iter().position(|e| e.id == id) {
            let mut e = doc.overrides.remove(pos);
            e.origin = String::new();
            e.overridden = false;
            upsert(&mut doc.envs, e);
        }
        return save_project(root, &doc);
    }
    let mut doc = load_project(root);
    if let Some(pos) = doc.overrides.iter().position(|e| e.id == id) {
        doc.overrides.remove(pos);
    } else {
        doc.envs.retain(|e| e.id != id);
    }
    save_project(root, &doc)
}

pub fn set_active(root: &str, id: &str) -> Result<(), Error> {
    let mut doc = load_project(root);
    doc.active = Some(id.to_string());
    save_project(root, &doc)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(id: &str, url: &str) -> Environment {
        Environment {
            id: id.to_string(),
            name: id.to_string(),
            base_url: url.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn reads_server_port_from_properties_and_yaml() {
        assert_eq!(properties_config("server.port=19037\n").port, Some(19037));
        let c = properties_config("# server.port=1\nserver.port: 9090\nserver.servlet.context-path=/gw\n");
        assert_eq!(c.port, Some(9090));
        assert_eq!(c.context_path.as_deref(), Some("/gw"));
        assert_eq!(properties_config("server.port=${SERVER_PORT:8181}").port, Some(8181));
        assert_eq!(properties_config("server.servlet.context-path=/api").port, None);
        assert_eq!(
            properties_config("server.servlet.context-path=api/").context_path.as_deref(),
            Some("/api")
        );
        let yml = "spring:\n  application:\n    name: demo\nserver:\n  address: 0.0.0.0\n  port: 19037 # gateway\n  servlet:\n    context-path: /gw/\n";
        let c = yaml_config(yml);
        assert_eq!(c.port, Some(19037));
        assert_eq!(c.context_path.as_deref(), Some("/gw"));
        let c = yaml_config("server: { port: 8081, servlet: { context-path: /api } }\n");
        assert_eq!(c.port, Some(8081));
        assert_eq!(c.context_path.as_deref(), Some("/api"));
        assert_eq!(yaml_config("server:\n  port: \"7070\"\n  servlet:\n    context-path: \"${APP_CTX:/base}\"\n").context_path.as_deref(), Some("/base"));
        assert_eq!(yaml_config("server.port: \"7070\"\nserver.servlet.context-path: /x\n").port, Some(7070));
        assert_eq!(yaml_config("server:\n  port: ${PORT:9000}\n").port, Some(9000));
        assert_eq!(yaml_config("server:\n  servlet:\n    context-path: /x\n").port, None);
        assert_eq!(yaml_config("other:\n  port: 1234\n").port, None);
    }

    #[test]
    fn project_doc_roundtrips_project_variables() {
        let doc = ProjectEnvDoc {
            variables: vec![KV {
                name: "projectPath".to_string(),
                value: "equipapp".to_string(),
            }],
            ..Default::default()
        };
        let text = serde_json::to_string(&doc).unwrap();
        let back: ProjectEnvDoc = serde_json::from_str(&text).unwrap();
        assert_eq!(back.variables.len(), 1);
        assert_eq!(back.variables[0].name, "projectPath");
        assert_eq!(back.variables[0].value, "equipapp");
        // Older saved documents without the field still load.
        let old: ProjectEnvDoc = serde_json::from_str(r#"{"overrides":[],"envs":[]}"#).unwrap();
        assert!(old.variables.is_empty());
    }

    #[test]
    fn project_override_beats_global_and_own_envs_are_appended() {
        let global = vec![env("local", "http://localhost:8080"), env("test", "http://test")];
        let mut doc = ProjectEnvDoc::default();
        doc.overrides.push(env("local", "http://localhost:19000"));
        doc.overrides.push(env("orphan", "http://orphan"));
        doc.envs.push(env("only-here", "http://x"));
        let m = merge(&global, &doc);
        assert_eq!(m.len(), 4);
        assert_eq!(m[0].base_url, "http://localhost:19000");
        assert_eq!(m[0].origin, "override");
        assert!(m[0].overridden);
        assert_eq!(m[1].origin, "global");
        assert_eq!(m[2].origin, "project");
        // Overrides whose global environment is gone remain usable per project.
        assert_eq!(m[3].id, "orphan");
        assert_eq!(m[3].origin, "project");
    }

    #[test]
    fn local_env_is_always_present_and_is_the_default() {
        use openidea_plugin::mock::MockHost;
        let _host = MockHost::install().with_capabilities(&["project.read", "storage", "events"]);
        _host.set_project_root(Some("/proj"));
        save_global(&[env("uat", "https://uat.example.com")]).unwrap();

        let (envs, active) = effective("/proj");
        assert_eq!(envs.len(), 2, "{envs:#?}");
        assert_eq!(envs[0].id, "local");
        assert_eq!(envs[0].origin, "auto");
        assert_eq!(envs[0].base_url, "http://localhost:8080");
        assert_eq!(envs[1].id, "uat");
        assert_eq!(envs[1].origin, "global");
        assert_eq!(active, "local");
    }

    #[test]
    fn explicit_project_active_is_respected_over_local_default() {
        use openidea_plugin::mock::MockHost;
        let _host = MockHost::install().with_capabilities(&["project.read", "storage", "events"]);
        _host.set_project_root(Some("/proj"));
        save_global(&[env("uat", "https://uat.example.com")]).unwrap();
        set_active("/proj", "uat").unwrap();

        let (envs, active) = effective("/proj");
        assert_eq!(envs[0].id, "local");
        assert_eq!(envs[1].id, "uat");
        assert_eq!(active, "uat", "an explicit project choice must win");
    }

    #[test]
    fn manually_configured_local_is_replaced_by_auto_local() {
        use openidea_plugin::mock::MockHost;
        let _host = MockHost::install().with_capabilities(&["project.read", "storage", "events"]);
        _host.set_project_root(Some("/proj"));
        save_global(&[
            env("local", "http://localhost:19000"),
            env("uat", "https://uat.example.com"),
        ])
        .unwrap();

        let (envs, active) = effective("/proj");
        assert_eq!(envs.len(), 2, "{envs:#?}");
        assert_eq!(envs[0].id, "local");
        assert_eq!(envs[0].origin, "auto");
        assert_eq!(envs[0].base_url, "http://localhost:8080", "manual local URL is replaced");
        assert_eq!(envs[1].id, "uat");
        assert_eq!(active, "local");
    }
}
