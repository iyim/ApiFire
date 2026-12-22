//! ApiFire: scan Spring endpoints from Java Maven projects, send HTTP
//! requests, and manage environments (global library + per-project override).
//!
//! The UI is the web page in `web/`; this side answers its JSON messages.

use openidea_plugin::language_features::{Document, GutterAction, LanguageFeatures};
use openidea_plugin::views::{View, ViewEvent, Viewport, Views};
use openidea_plugin::{
    Context, Error, Event, Invocation, Plugin, Project, SubscriptionOptions, host, register_plugin,
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

mod dto;
mod envs;
mod http;
mod java;
mod model;
mod scan;
mod spring;

use model::Environment;

const VIEW: &str = "api";
/// Minimum gap between two incremental flushes of the same project. The panel
/// already syncs every ~1.2 s; this only collapses focus-triggered extra syncs.
const MIN_FLUSH: Duration = Duration::from_secs(1);

#[derive(Default)]
pub struct ApiFire {
    /// project root -> scan index (persistent, incrementally updated).
    index: HashMap<String, scan::Index>,
    /// project root -> Java paths changed since the last flush.
    dirty_java: HashMap<String, HashSet<String>>,
    /// project roots whose pom.xml changed (rebuild the module map only).
    pom_dirty: HashSet<String>,
    /// project roots whose Spring config changed (refresh the local env only).
    config_dirty: HashSet<String>,
    /// project root -> time of the last incremental flush.
    last_flush: HashMap<String, Instant>,
    /// Request id of the sync being answered; view messages are broadcast to
    /// every window, so sync replies carry it and pages ignore foreign ones.
    tag: Option<String>,
    /// (project root, endpoint id) asked for by a gutter click, delivered to
    /// the view on the next sync as well (the page may still be loading).
    pending_reveal: Option<(String, String)>,
}

fn send(v: Value) {
    if let Err(e) = host::post_view_message(VIEW, &v.to_string()) {
        // Never let a dropped view message leave the panel waiting forever.
        eprintln!("ApiFire: failed to post view message: {e}");
    }
}

fn send_error(request_id: Option<&str>, message: &str) {
    let mut v = json!({"type": "error", "message": message});
    if let Some(id) = request_id {
        v["requestId"] = json!(id);
    }
    send(v);
}

fn root_of(ctx: &Invocation) -> Option<String> {
    ctx.project().and_then(|p| p.root().ok())
}

impl ApiFire {
    fn send_tagged(&self, mut v: Value) {
        if let Some(tag) = &self.tag {
            v["reqId"] = json!(tag);
        }
        send(v);
    }

    fn push_envs(&self, root: &str) {
        let (envs, active) = envs::effective(root);
        // The raw global library is also sent so the manager can list it
        // independently of the current project's overrides.
        let global = envs::load_global();
        let project_variables = envs::project_variables(root);
        self.send_tagged(json!({
            "type": "envs",
            "root": root,
            "envs": envs,
            "global": global,
            "projectVariables": project_variables,
            "active": active
        }));
    }

    fn push_tree(&self, root: &str) {
        if let Some(index) = self.index.get(root) {
            let outcome = index.outcome();
            self.send_tagged(json!({
                "type": "tree",
                "root": root,
                "endpoints": outcome.endpoints,
                "count": outcome.endpoints.len(),
                "javaFiles": outcome.java_files,
                "controllers": outcome.controllers,
            }));
        }
    }

    fn announce_project(&self, root: &str) {
        self.send_tagged(json!({"type": "syncState", "root": root}));
    }

    /// Full rescan of one project (cold start, project switch, or manual refresh).
    fn full_rescan(&mut self, project: &Project, root: &str) {
        self.send_tagged(json!({"type": "status", "root": root, "text": "扫描接口中…"}));
        // Full scans can exceed the 5 s event/command budget on large projects:
        // an open task raises the ceiling to 60 s.
        let task = host::begin_task("ApiFire: 扫描项目", true);
        task.report(0, None, Some("扫描接口中…"));
        let result = scan::Index::full(project);
        task.report(1, Some(1), None);
        drop(task);
        match result {
            Ok(index) => {
                let summary = format!(
                    "找到 {} 个接口（{} 个控制器，{} 个 Java 文件）",
                    index.endpoint_count(),
                    index.controller_count(),
                    index.java_files_len()
                );
                self.index.insert(root.to_string(), index);
                self.dirty_java.get_mut(root).map(|s| s.clear());
                self.pom_dirty.remove(root);
                self.config_dirty.remove(root);
                self.push_tree(root);
                // Re-read server.port from application.*/bootstrap.* after a scan.
                self.push_envs(root);
                self.send_tagged(json!({"type": "status", "root": root, "text": summary}));
            }
            Err(e) => {
                self.index.remove(root);
                send_error(None, &format!("扫描失败：{e}"));
            }
        }
    }

    fn is_dirty(&self, root: &str) -> bool {
        self.dirty_java.get(root).is_some_and(|s| !s.is_empty())
            || self.pom_dirty.contains(root)
            || self.config_dirty.contains(root)
    }

    /// Applies queued file changes for one project (incremental) and pushes the
    /// updated tree/environments. Falls back to a full rescan when the index is gone.
    fn flush(&mut self, project: &Project, root: &str) {
        let java: Vec<String> = self
            .dirty_java
            .get(root)
            .map(|s| s.iter().cloned().collect())
            .unwrap_or_default();
        let pom = self.pom_dirty.remove(root);
        let config = self.config_dirty.remove(root);
        self.dirty_java.get_mut(root).map(|s| s.clear());
        if java.is_empty() && !pom && !config {
            return;
        }
        // A config-only change never alters the endpoint tree.
        if config && java.is_empty() && !pom {
            self.push_envs(root);
            return;
        }
        if !self.index.contains_key(root) {
            self.full_rescan(project, root);
            return;
        }
        if let Some(idx) = self.index.get_mut(root) {
            let task = host::begin_task("ApiFire: 更新接口", true);
            idx.apply(project, &java, pom);
            drop(task);
        }
        self.push_tree(root);
        self.push_envs(root);
    }

    fn scan_now(&mut self, ctx: &Invocation, force: bool) {
        let Some(project) = ctx.project() else {
            self.announce_project("");
            send_error(None, "没有打开的项目");
            return;
        };
        let Ok(root) = project.root() else {
            send_error(None, "无法读取项目根目录");
            return;
        };
        if force || !self.index.contains_key(&root) {
            self.full_rescan(&project, &root);
        } else {
            self.flush(&project, &root);
        }
    }

    /// Keeps the panel in step with the project of the window that owns the
    /// view. The page polls this with the root it currently shows; when the
    /// user switches project/window the roots differ and we re-announce,
    /// re-push environments and rescan.
    fn sync_project(&mut self, ctx: &Invocation, client_root: &str, req_id: &str) {
        let project = ctx.project();
        let root = project.as_ref().and_then(|p| p.root().ok());
        self.tag = if req_id.is_empty() { None } else { Some(req_id.to_string()) };
        // Always answer with the project this view's window belongs to.
        self.announce_project(root.as_deref().unwrap_or(""));
        if let (Some(project), Some(root)) = (project, root.as_ref()) {
            if client_root != root || !self.index.contains_key(root) {
                // Project switched (or first time): push envs and do a full scan.
                self.push_envs(root);
                self.full_rescan(&project, root);
            } else if self.is_dirty(root) {
                // Rate-limit incremental flushes; the sync cadence already batches.
                let due = self.last_flush.get(root).map_or(true, |t| t.elapsed() >= MIN_FLUSH);
                if due {
                    self.last_flush.insert(root.to_string(), Instant::now());
                    self.flush(&project, root);
                }
            }
        }
        // A gutter click may have happened while this page was still loading;
        // deliver the endpoint with the first sync from its project.
        if let (Some(root), Some((pending_root, endpoint_id))) = (root.as_ref(), self.pending_reveal.clone())
            && pending_root == *root
            && let Some(ep) = self.find_endpoint(Some(root), &endpoint_id)
        {
            self.send_tagged(json!({"type": "endpoint", "root": root, "endpoint": ep}));
        }
        self.tag = None;
    }

    fn find_endpoint_at(&self, root: &str, path: &str, line0: u32) -> Option<model::Endpoint> {
        self.index.get(root)?.find_at_line(path, line0 + 1)
    }

    /// Gutter arrow: reveal the panel, make sure the project is scanned, pick
    /// the endpoint on that line and remember it for the page.
    fn debug_endpoint(&mut self, ctx: &Invocation, arg: Option<&str>) {
        let Some(arg) = arg else {
            send_error(None, "缺少接口位置");
            return;
        };
        let Ok(v) = serde_json::from_str::<Value>(arg) else {
            send_error(None, "接口位置格式错误");
            return;
        };
        let path = v["path"].as_str().unwrap_or("");
        let line0 = v["line"].as_u64().unwrap_or(0) as u32;
        let Some(project) = ctx.project() else {
            send_error(None, "没有打开的项目");
            return;
        };
        let Ok(root) = project.root() else {
            send_error(None, "无法读取项目根目录");
            return;
        };
        let task = host::begin_task("ApiFire: 打开接口", true);
        let mut found = self.find_endpoint_at(&root, path, line0);
        if found.is_none() {
            // No index yet, or the endpoint is new/changed: rebuild and retry.
            self.full_rescan(&project, &root);
            found = self.find_endpoint_at(&root, path, line0);
        }
        drop(task);
        match found {
            Some(ep) => {
                self.pending_reveal = Some((root.clone(), ep.id.clone()));
                send(json!({"type": "endpoint", "root": root, "endpoint": ep}));
            }
            None => send_error(None, &format!("找不到 {path} 第 {} 行的接口", line0 + 1)),
        }
    }

    fn find_endpoint(&self, root: Option<&str>, endpoint_id: &str) -> Option<model::Endpoint> {
        if let Some(root) = root
            && let Some(index) = self.index.get(root)
            && let Some(ep) = index.find_by_id(endpoint_id)
        {
            return Some(ep);
        }
        self.index.values().find_map(|i| i.find_by_id(endpoint_id))
    }

    fn push_endpoint(&self, v: &Value, ctx: &Invocation) {
        let endpoint_id = v["endpointId"].as_str().unwrap_or("");
        let request_id = v["requestId"].as_str();
        let root = root_of(ctx);
        let Some(ep) = self.find_endpoint(root.as_deref(), endpoint_id) else {
            send_error(request_id, &format!("找不到接口 {endpoint_id}"));
            return;
        };
        let mut msg = json!({"type": "endpoint", "endpoint": ep});
        if let Some(id) = request_id {
            msg["requestId"] = json!(id);
        }
        send(msg);
    }

    fn handle_send(&self, v: &Value) {
        let request_id = v["requestId"].as_str().unwrap_or("").to_string();
        let req: http::SendRequest = match serde_json::from_value(v["request"].clone()) {
            Ok(r) => r,
            Err(e) => {
                send_error(Some(&request_id), &format!("请求格式错误：{e}"));
                return;
            }
        };
        send(json!({"type": "status", "text": format!("发送 {} {} …", req.method, req.url)}));
        // View-message calls have a 5 s wall-clock limit in OpenIDEA. While a
        // task is open the same call may run for up to 60 s, so slow servers
        // (or a permission-denied fetch followed by curl) don't get cut off.
        let task = host::begin_task("ApiFire: 发送请求", true);
        task.report(0, None, Some(&format!("{} {}", req.method, req.url)));
        let started = std::time::Instant::now();
        let result = http::send(&req);
        let elapsed_ms = started.elapsed().as_millis();
        task.report(1, Some(1), None);
        drop(task);
        match result {
            Ok(resp) => {
                let resp = http::for_view(resp);
                let mut msg = serde_json::to_value(&resp).unwrap_or_else(|_| json!({}));
                msg["type"] = json!("response");
                msg["requestId"] = json!(request_id);
                if let Err(e) = host::post_view_message(VIEW, &msg.to_string()) {
                    // The truncated response should always fit; if the host
                    // still rejects it, tell the page instead of hanging.
                    send_error(Some(&request_id), &format!("推送响应失败：{e}"));
                }
            }
            Err(e) => send_error(Some(&request_id), &format!("{e}\n（用时 {elapsed_ms} ms）")),
        }
    }
}

impl Plugin for ApiFire {
    fn activate(&mut self, _ctx: &Context) -> Result<(), Error> {
        // Filter on the host so it wakes us only for files that matter, and let
        // it debounce bursts. handle_events still re-checks paths as a second
        // line of defence (the host filter is best-effort across versions).
        let opts = SubscriptionOptions::new([
            "**/*.java",
            "**/pom.xml",
            "**/application.properties",
            "**/application.yml",
            "**/application.yaml",
            "**/bootstrap.properties",
            "**/bootstrap.yml",
            "**/bootstrap.yaml",
        ])
        .with_debounce_ms(800);
        host::subscribe_paths_with_options("files-changed", &opts)?;
        Ok(())
    }

    fn run_command(&mut self, id: &str, ctx: &Invocation, arg: Option<&str>) -> Result<Option<String>, Error> {
        match id {
            "open" => {
                host::reveal_view(VIEW)?;
                Ok(None)
            }
            "open-endpoint" => {
                host::reveal_view(VIEW)?;
                self.debug_endpoint(ctx, arg);
                Ok(None)
            }
            _ => Err(Error::NotFound(format!("command {id}"))),
        }
    }

    fn handle_events(&mut self, events: &[Event], ctx: &Invocation) {
        // Never scan here: only record what changed. The panel's sync (or a
        // user-triggered refresh) flushes the accumulated changes, so bursts of
        // file events collapse into one incremental update instead of many
        // full scans, and this callback returns well under its time limit.
        for e in events {
            let Event::FilesChanged(fc) = e else { continue };
            let Some(root) = fc.project.clone().or_else(|| root_of(ctx)) else { continue };
            let mut pom_hit = false;
            let mut config_hit = false;
            for p in fc.created.iter().chain(fc.modified.iter()).chain(fc.removed.iter()) {
                let base = p.rsplit(['/', '\\']).next().unwrap_or("");
                if p.ends_with(".java") {
                    self.dirty_java.entry(root.clone()).or_default().insert(p.clone());
                } else if base == "pom.xml" {
                    pom_hit = true;
                } else if matches!(
                    base,
                    "application.properties"
                        | "application.yml"
                        | "application.yaml"
                        | "bootstrap.properties"
                        | "bootstrap.yml"
                        | "bootstrap.yaml"
                ) {
                    config_hit = true;
                }
            }
            if pom_hit {
                self.pom_dirty.insert(root.clone());
            }
            if config_hit {
                self.config_dirty.insert(root.clone());
            }
        }
    }
}

impl Views for ApiFire {
    fn render(&mut self, view: &str, _viewport: Option<Viewport>, _ctx: &Invocation) -> Result<View, Error> {
        if view != VIEW {
            return Err(Error::NotFound(view.into()));
        }
        // The tool window is the plugin's web page; nothing is rendered here.
        Ok(View::message("ApiFire 界面由插件页面提供。"))
    }

    fn handle(&mut self, view: &str, event: ViewEvent, ctx: &Invocation) -> Result<(), Error> {
        if view != VIEW {
            return Err(Error::NotFound(view.into()));
        }
        let ViewEvent::Message(text) = event else { return Ok(()) };
        let Ok(v) = serde_json::from_str::<Value>(&text) else { return Ok(()) };
        let typ = v["type"].as_str().unwrap_or("").to_string();
        let root = root_of(ctx);
        match typ.as_str() {
            "ready" => {
                match &root {
                    Some(root) => {
                        self.announce_project(root);
                        self.push_envs(root);
                    }
                    None => self.announce_project(""),
                }
                self.scan_now(ctx, false);
            }
            "sync" => {
                let client_root = v["root"].as_str().unwrap_or("");
                let req_id = v["reqId"].as_str().unwrap_or("");
                self.sync_project(ctx, client_root, req_id);
            }
            "scan" => self.scan_now(ctx, true),
            "getEnvs" => {
                if let Some(root) = &root {
                    self.push_envs(root);
                }
            }
            "saveEnv" => {
                let Some(root) = &root else {
                    send_error(None, "没有打开的项目");
                    return Ok(());
                };
                let scope = v["scope"].as_str().unwrap_or("project");
                match serde_json::from_value::<Environment>(v["env"].clone()) {
                    Ok(env) => {
                        if let Err(e) = envs::save_env(root, scope, &env) {
                            send_error(None, &format!("保存环境失败：{e}"));
                        }
                    }
                    Err(e) => send_error(None, &format!("环境格式错误：{e}")),
                }
                self.push_envs(root);
            }
            "saveProjectVars" => {
                let Some(root) = &root else {
                    send_error(None, "没有打开的项目");
                    return Ok(());
                };
                match serde_json::from_value::<Vec<model::KV>>(v["variables"].clone()) {
                    Ok(variables) => {
                        if let Err(e) = envs::save_project_variables(root, &variables) {
                            send_error(None, &format!("保存项目变量失败：{e}"));
                        }
                    }
                    Err(e) => send_error(None, &format!("项目变量格式错误：{e}")),
                }
                self.push_envs(root);
            }
            "deleteEnv" => {
                let Some(root) = &root else {
                    send_error(None, "没有打开的项目");
                    return Ok(());
                };
                let scope = v["scope"].as_str().unwrap_or("project");
                let id = v["id"].as_str().unwrap_or("");
                if let Err(e) = envs::delete_env(root, scope, id) {
                    send_error(None, &format!("删除环境失败：{e}"));
                }
                self.push_envs(root);
            }
            "switchEnv" => {
                let Some(root) = &root else {
                    send_error(None, "没有打开的项目");
                    return Ok(());
                };
                let id = v["id"].as_str().unwrap_or("");
                if let Err(e) = envs::set_active(root, id) {
                    send_error(None, &format!("切换环境失败：{e}"));
                }
                self.push_envs(root);
            }
            "openEndpoint" => self.push_endpoint(&v, ctx),
            "endpointShown" => {
                let id = v["endpointId"].as_str().unwrap_or("");
                if let Some((pending_root, pending_id)) = &self.pending_reveal
                    && pending_id == id
                    && root.as_deref() == Some(pending_root.as_str())
                {
                    self.pending_reveal = None;
                }
            }
            "send" => self.handle_send(&v),
            "openSource" => {
                let id = v["endpointId"].as_str().unwrap_or("");
                let found = self.find_endpoint(root.as_deref(), id);
                match found {
                    Some(ep) => {
                        let line = ep.method_line.saturating_sub(1);
                        if let Err(e) = host::open_location(&ep.class_file, line, 0) {
                            send_error(None, &format!("打开源码失败：{e}"));
                        }
                    }
                    None => send_error(None, "找不到接口"),
                }
            }
            "copy" => {
                let text = v["text"].as_str().unwrap_or("");
                if let Err(e) = host::copy_to_clipboard(text) {
                    send_error(None, &format!("复制失败：{e}"));
                }
            }
            _ => {}
        }
        Ok(())
    }
}

impl LanguageFeatures for ApiFire {
    /// Left-gutter green arrow on every Spring mapping method.
    fn gutter_actions(&mut self, doc: &Document) -> Vec<GutterAction> {
        if !(doc.path.ends_with(".java") || doc.language == "java") {
            return Vec::new();
        }
        if !(doc.text.contains("@RestController") || doc.text.contains("@Controller")) {
            return Vec::new();
        }
        let file = java::parse_file(&doc.text);
        let mut out = Vec::new();
        for decl in &file.types {
            if !(decl.has_annotation("RestController") || decl.has_annotation("Controller")) {
                continue;
            }
            for m in &decl.methods {
                let has_mapping = m.annotations.iter().any(|a| {
                    matches!(
                        a.name.as_str(),
                        "GetMapping" | "PostMapping" | "PutMapping" | "DeleteMapping" | "PatchMapping" | "RequestMapping"
                    )
                });
                if !has_mapping {
                    continue;
                }
                let line = m.line.saturating_sub(1);
                out.push(GutterAction {
                    line,
                    icon: Some("icons/api-arrow.svg".to_string()),
                    tooltip: format!("用 ApiFire 调试 {}", m.name),
                    command: "open-endpoint".to_string(),
                    argument: Some(json!({"path": doc.path, "line": line}).to_string()),
                });
            }
        }
        out
    }
}

register_plugin!(ApiFire, views, language_features);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gutter_arrows_cover_mapping_methods_only() {
        let text = r#"
@RestController
@RequestMapping("/api")
public class DemoController {
    @GetMapping("/a")
    public String a() { return ""; }

    @PostMapping("/b")
    public String b() { return ""; }

    @RequestMapping(value = "/c", method = RequestMethod.GET)
    public String c() { return ""; }

    public String helper() { return ""; }
}
"#;
        let doc = Document {
            path: "/proj/DemoController.java".into(),
            language: "java".into(),
            version: 1,
            text: text.into(),
        };
        let actions = ApiFire::default().gutter_actions(&doc);
        assert_eq!(actions.len(), 3, "{actions:#?}");
        for a in &actions {
            assert_eq!(a.command, "open-endpoint");
            assert_eq!(a.icon.as_deref(), Some("icons/api-arrow.svg"));
            let arg: Value = serde_json::from_str(a.argument.as_deref().unwrap()).unwrap();
            assert_eq!(arg["path"], "/proj/DemoController.java");
            assert_eq!(arg["line"].as_u64().unwrap(), u64::from(a.line));
        }
        assert!(actions.iter().any(|a| a.tooltip.contains(" a")));
        assert!(actions.iter().any(|a| a.tooltip.contains(" c")));
        assert!(actions.iter().all(|a| !a.tooltip.contains("helper")));
        let none = ApiFire::default().gutter_actions(&Document {
            path: "/proj/Plain.java".into(),
            language: "java".into(),
            version: 1,
            text: "class Plain {}".into(),
        });
        assert!(none.is_empty());
    }
}
