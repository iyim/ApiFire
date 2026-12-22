//! Project scan: Java files under `src/main/java`, Maven modules from pom.xml.
//!
//! [`Index`] is the persistent, incrementally-updated view used at runtime;
//! [`scan`] is a one-shot full scan kept for tests and simple callers.

use crate::dto::{DtoCache, Resolver};
use crate::java::{TypeDecl, parse_file};
use crate::model::Endpoint;
use crate::spring::endpoints_of;
use openidea_plugin::host::Project;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, Default)]
pub struct ScanOutcome {
    pub endpoints: Vec<Endpoint>,
    pub java_files: usize,
    pub controllers: usize,
}

/// In-memory, per-project scan index. It survives across events: file-changed
/// events re-parse only the changed files and reuse the DTO cache, instead of
/// re-reading the whole project every time.
#[derive(Default)]
pub struct Index {
    /// Project root, in host IPC form (`/`-separated), for canonicalising paths.
    root: String,
    java_files: Vec<String>,
    poms: Vec<String>,
    /// Java simple name -> file path, first file wins on a name collision.
    by_name: HashMap<String, String>,
    /// (pom directory, artifactId), longest directory first.
    modules: Vec<(String, String)>,
    /// Controller file path -> the endpoints it produced.
    endpoints_by_file: HashMap<String, Vec<Endpoint>>,
    /// Controller file path -> how many controller types it declared.
    controllers_by_file: HashMap<String, usize>,
    /// Type simple name -> controller files whose endpoints reference it.
    /// Used to refresh only the affected controllers when a DTO/enum changes.
    dependents: HashMap<String, HashSet<String>>,
    /// Controller file path -> type simple names it resolved.
    controller_deps: HashMap<String, HashSet<String>>,
    /// Parsed DTO/type declarations, shared across incremental updates.
    dto_cache: DtoCache,
}

fn file_stem(path: &str) -> String {
    path.rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
        .trim_end_matches(".java")
        .to_string()
}

fn is_controller(t: &TypeDecl) -> bool {
    t.has_annotation("RestController") || t.has_annotation("Controller")
}

fn first_artifact_id(text: &str) -> Option<String> {
    // skip the <parent> block: the project's own artifactId comes after it
    let start = text.find("</parent>").map(|i| i + "</parent>".len()).unwrap_or(0);
    let rest = &text[start..];
    let open = rest.find("<artifactId>")? + "<artifactId>".len();
    let close = rest[open..].find("</artifactId>")? + open;
    let v = rest[open..close].trim();
    if v.is_empty() { None } else { Some(v.to_string()) }
}

fn module_of(path: &str, modules: &[(String, String)]) -> String {
    for (dir, name) in modules {
        if dir.is_empty() || path.starts_with(dir.as_str()) {
            return name.clone();
        }
    }
    String::new()
}

impl Index {
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds the index from scratch (cold start or a manual full refresh).
    pub fn full(project: &Project) -> Result<Self, String> {
        let mut idx = Self::new();
        idx.root = project.root().unwrap_or_default();
        idx.java_files = project.find_files("**/*.java", 3000).map_err(|e| e.to_string())?;
        idx.poms = project.find_files("**/pom.xml", 200).unwrap_or_default();
        idx.rebuild_by_name();
        idx.rebuild_modules(project);
        let paths = idx.java_files.clone();
        for path in paths {
            idx.reparse_file(project, &path);
        }
        Ok(idx)
    }

    /// Normalises a path to the host IPC form used by `find_files` and
    /// `files-changed` events: `/`-separated and absolute. This lets an event
    /// path (absolute) and a caller-supplied relative path land on the same key.
    fn canonicalize(&self, path: &str) -> String {
        let p = path.replace('\\', "/");
        if p.starts_with('/') || (p.len() >= 2 && p.as_bytes()[1] == b':') {
            p
        } else {
            format!("{}/{}", self.root.replace('\\', "/").trim_end_matches('/'), p)
        }
    }

    fn rebuild_by_name(&mut self) {
        self.by_name.clear();
        for f in &self.java_files {
            self.by_name.entry(file_stem(f)).or_insert_with(|| f.clone());
        }
    }

    fn rebuild_modules(&mut self, project: &Project) {
        let mut modules: Vec<(String, String)> = Vec::new();
        for pom in &self.poms {
            let Ok(text) = project.read_file(pom) else { continue };
            let name = first_artifact_id(&text)
                .or_else(|| pom.rsplit(['/', '\\']).nth(1).map(str::to_string))
                .unwrap_or_default();
            if name.is_empty() {
                continue;
            }
            let dir = pom.rfind(['/', '\\']).map(|i| pom[..i].to_string()).unwrap_or_default();
            modules.push((dir, name));
        }
        // longest directory first, so a nested module wins over the root
        modules.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
        self.modules = modules;
    }

    fn module_for(&self, path: &str) -> String {
        module_of(path, &self.modules)
    }

    /// Regenerate one controller file's endpoints and refresh its dependency
    /// edges. `read_file` failing (deleted) or the file no longer declaring a
    /// controller both clear its previous contribution.
    fn regen_controller(&mut self, project: &Project, path: &str) {
        let Ok(src) = project.read_file(path) else {
            self.drop_deps(path);
            self.endpoints_by_file.remove(path);
            self.controllers_by_file.remove(path);
            return;
        };
        let file = parse_file(&src);
        let controllers = file.types.iter().filter(|t| is_controller(t)).count();
        if controllers == 0 {
            self.drop_deps(path);
            self.endpoints_by_file.remove(path);
            self.controllers_by_file.remove(path);
            return;
        }
        let module = self.module_for(path);
        let mut resolver = Resolver::new(project, &self.by_name, &mut self.dto_cache);
        let eps = endpoints_of(&file, path, &module, &mut resolver);
        let deps = resolver.take_resolved();
        drop(resolver);
        self.record_deps(path, deps);
        self.controllers_by_file.insert(path.to_string(), controllers);
        if eps.is_empty() {
            self.endpoints_by_file.remove(path);
        } else {
            self.endpoints_by_file.insert(path.to_string(), eps);
        }
    }

    /// Records the set of DTO/enum type names a controller resolved to.
    fn record_deps(&mut self, controller: &str, deps: HashSet<String>) {
        self.drop_deps(controller);
        self.controller_deps.insert(controller.to_string(), deps.clone());
        for t in deps {
            self.dependents.entry(t).or_default().insert(controller.to_string());
        }
    }

    /// Removes a controller from the reverse dependency map.
    fn drop_deps(&mut self, controller: &str) {
        let Some(old) = self.controller_deps.remove(controller) else { return };
        let mut emptied: Vec<String> = Vec::new();
        for t in old {
            if let Some(set) = self.dependents.get_mut(&t) {
                set.remove(controller);
                if set.is_empty() {
                    emptied.push(t);
                }
            }
        }
        for t in emptied {
            self.dependents.remove(&t);
        }
    }

    /// Regenerates the controllers whose endpoints referenced any of `types`
    /// (i.e. a changed file previously defined those types). `changed` itself
    /// is skipped because the caller has already re-parsed it.
    fn refresh_dependents(&mut self, project: &Project, types: &[String], changed: &str) {
        let mut to_refresh: HashSet<String> = HashSet::new();
        for t in types {
            if let Some(deps) = self.dependents.get(t) {
                for c in deps {
                    if c != changed {
                        to_refresh.insert(c.clone());
                    }
                }
            }
        }
        for c in to_refresh {
            self.regen_controller(project, &c);
        }
    }

    /// Re-parse one Java file and replace whatever it contributed before.
    fn reparse_file(&mut self, project: &Project, path: &str) {
        let path = self.canonicalize(path);
        // A changed file may have defined DTOs/records/enums others reference.
        let invalidated = self.dto_cache.invalidate_file(&path);

        let Ok(src) = project.read_file(&path) else {
            // Deleted: drop it from the file list and the name map.
            self.drop_deps(&path);
            self.endpoints_by_file.remove(&path);
            self.controllers_by_file.remove(&path);
            let before = self.java_files.len();
            self.java_files.retain(|p| p != &path);
            if self.java_files.len() != before {
                self.rebuild_by_name();
            }
            self.refresh_dependents(project, &invalidated, &path);
            return;
        };
        if !self.java_files.iter().any(|p| p == &path) {
            self.java_files.push(path.clone());
            self.rebuild_by_name();
        }
        // Cheap prefilter: most Java files are not controllers.
        if src.contains("@RestController") || src.contains("@Controller") {
            self.regen_controller(project, &path);
        } else {
            self.drop_deps(&path);
            self.endpoints_by_file.remove(&path);
            self.controllers_by_file.remove(&path);
        }
        // Refresh any controller that referenced a type this file (used to) define.
        self.refresh_dependents(project, &invalidated, &path);
    }

    /// Apply a batch of file changes. `dirty_java` are changed Java paths;
    /// `pom_dirty` means at least one `pom.xml` changed (only the module map
    /// is rebuilt, Java files are not re-read).
    pub fn apply(&mut self, project: &Project, dirty_java: &[String], pom_dirty: bool) {
        if pom_dirty {
            self.rebuild_modules(project);
            let modules = &self.modules;
            for (file, eps) in self.endpoints_by_file.iter_mut() {
                let m = module_of(file, modules);
                for e in eps.iter_mut() {
                    e.module = m.clone();
                }
            }
        }
        for path in dirty_java {
            self.reparse_file(project, path);
        }
    }

    pub fn outcome(&self) -> ScanOutcome {
        let mut endpoints: Vec<Endpoint> = self.endpoints_by_file.values().flatten().cloned().collect();
        endpoints.sort_by(|a, b| {
            (&a.package, &a.class_name, &a.paths.first(), &a.method_name).cmp(&(
                &b.package,
                &b.class_name,
                &b.paths.first(),
                &b.method_name,
            ))
        });
        ScanOutcome {
            endpoints,
            java_files: self.java_files.len(),
            controllers: self.controllers_by_file.values().sum(),
        }
    }

    pub fn endpoint_count(&self) -> usize {
        self.endpoints_by_file.values().map(|v| v.len()).sum()
    }

    pub fn controller_count(&self) -> usize {
        self.controllers_by_file.values().sum()
    }

    pub fn java_files_len(&self) -> usize {
        self.java_files.len()
    }

    pub fn find_by_id(&self, id: &str) -> Option<Endpoint> {
        self.endpoints_by_file.values().flatten().find(|e| e.id == id).cloned()
    }

    /// Endpoint on `path` at `line` (1-based, as stored in `Endpoint::method_line`).
    pub fn find_at_line(&self, path: &str, line: u32) -> Option<Endpoint> {
        let norm = |p: &str| p.replace('\\', "/").trim_end_matches('/').to_ascii_lowercase();
        let pn = norm(path);
        self.endpoints_by_file
            .values()
            .flatten()
            .find(|e| e.method_line == line && norm(&e.class_file) == pn)
            .cloned()
    }
}

/// One-shot full scan (kept for tests and simple callers).
#[cfg_attr(not(test), allow(dead_code))]
pub fn scan(project: &Project) -> Result<ScanOutcome, String> {
    Ok(Index::full(project)?.outcome())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_projects_own_artifact_id() {
        let pom = r#"<project>
  <parent><artifactId>spring-boot-starter-parent</artifactId></parent>
  <artifactId>order-service</artifactId>
</project>"#;
        assert_eq!(first_artifact_id(pom).as_deref(), Some("order-service"));
    }

    #[test]
    fn substitutes_generic_body_type_arguments() {
        use openidea_plugin::mock::MockHost;
        let host = MockHost::install().with_capabilities(&["project.read", "storage", "events"]);
        host.set_project_root(Some("/proj"));
        host.add_file("pom.xml", "<project><artifactId>demo</artifactId></project>");
        host.add_file(
            "src/main/java/com/example/PageController.java",
            r#"
package com.example;
@RestController
public class PageController {
    @PostMapping("/page")
    public Object page(@RequestBody PageRequest<QueryDto> request) { return null; }
}
"#,
        );
        host.add_file(
            "src/main/java/com/example/PageRequest.java",
            r#"
package com.example;
public class PageRequest<T> {
    private int pageNum;
    private int pageSize = 10;
    private T query;
}
"#,
        );
        host.add_file(
            "src/main/java/com/example/QueryDto.java",
            r#"
package com.example;
public class QueryDto extends BaseQuery {
    private String keyword;
    private Integer status;
}
"#,
        );
        host.add_file(
            "src/main/java/com/example/BaseQuery.java",
            r#"
package com.example;
public class BaseQuery {
    private String tenantId;
}
"#,
        );
        let inv = host.invocation();
        let project = inv.project().expect("project");
        let outcome = scan(&project).unwrap();
        let ep = outcome.endpoints.iter().find(|e| e.method_name == "page").unwrap();
        let body = ep.body.as_ref().expect("request body");
        let obj = body.example.as_object().expect("object");
        assert_eq!(obj["pageNum"], serde_json::json!(0));
        assert_eq!(obj["pageSize"], serde_json::json!(10));
        let query = obj["query"].as_object().expect("query object");
        assert!(query.contains_key("keyword"), "substituted query: {query:?}");
        assert!(query.contains_key("status"));
        assert!(query.contains_key("tenantId"), "inherited field: {query:?}");
    }

    #[test]
    fn handles_multipart_class_mapping_and_path_regex() {
        use openidea_plugin::mock::MockHost;
        let host = MockHost::install().with_capabilities(&["project.read", "storage", "events"]);
        host.set_project_root(Some("/proj"));
        host.add_file("pom.xml", "<project><artifactId>demo</artifactId></project>");
        host.add_file(
            "src/main/java/com/example/UploadController.java",
            r#"
package com.example;
@RestController
@RequestMapping(value = "/api", method = RequestMethod.POST, consumes = MediaType.MULTIPART_FORM_DATA_VALUE)
public class UploadController {
    @RequestMapping("/upload")
    public Object upload(@RequestParam("file") MultipartFile file,
                         @RequestParam String company) { return null; }

    @GetMapping("/x/{id:[0-9]{2}}")
    public Object item(@PathVariable Long id) { return null; }
}
"#,
        );
        let inv = host.invocation();
        let project = inv.project().expect("project");
        let outcome = scan(&project).unwrap();
        let upload = outcome.endpoints.iter().find(|e| e.method_name == "upload").unwrap();
        assert_eq!(upload.http_methods, vec!["POST".to_string()]);
        assert_eq!(upload.paths, vec!["/api/upload".to_string()]);
        assert_eq!(upload.consumes, vec!["multipart/form-data".to_string()]);
        let file = upload.params.iter().find(|p| p.name == "file").unwrap();
        assert_eq!(file.location, "file");
        let company = upload.params.iter().find(|p| p.name == "company").unwrap();
        assert_eq!(company.location, "form");

        let item = outcome.endpoints.iter().find(|e| e.method_name == "item").unwrap();
        assert_eq!(item.paths, vec!["/api/x/{id}".to_string()]);
        assert_eq!(item.params[0].location, "path");
    }

    #[test]
    fn scans_a_controller_with_paths_params_and_a_dto_body() {
        use openidea_plugin::mock::MockHost;
        let host = MockHost::install().with_capabilities(&["project.read", "storage", "events"]);
        host.set_project_root(Some("/proj"));
        host.add_file("pom.xml", "<project><artifactId>demo</artifactId></project>");
        host.add_file(
            "src/main/java/com/example/UserController.java",
            r#"
package com.example;
@RestController
@RequestMapping("/api/users")
public class UserController {
    /** Create a user. */
    @PostMapping("/{orgId}")
    public UserDto create(@PathVariable Long orgId,
                          @RequestParam(value = "dry", defaultValue = "false") boolean dry,
                          @RequestBody UserDto body) { return body; }

    @GetMapping({"/list", "/all"})
    public java.util.List<UserDto> list(@RequestParam(required = false) String q) { return null; }
}
"#,
        );
        host.add_file(
            "src/main/java/com/example/UserDto.java",
            r#"
package com.example;
public class UserDto {
    @JsonProperty("user_name")
    private String name;
    private Long id;
    private List<String> tags;
    private Integer age;
}
"#,
        );
        let inv = host.invocation();
        let project = inv.project().expect("project");
        let outcome = scan(&project).unwrap();
        assert_eq!(outcome.controllers, 1);
        assert_eq!(outcome.endpoints.len(), 2, "{:#?}", outcome.endpoints);

        let create = outcome.endpoints.iter().find(|e| e.method_name == "create").unwrap();
        assert_eq!(create.module, "demo");
        assert_eq!(create.http_methods, vec!["POST".to_string()]);
        assert_eq!(create.paths, vec!["/api/users/{orgId}".to_string()]);
        assert_eq!(create.summary, "Create a user");
        assert!(create.class_file.ends_with("com/example/UserController.java"));

        let path_param = create.params.iter().find(|p| p.name == "orgId").unwrap();
        assert_eq!(path_param.location, "path");
        assert!(path_param.required);
        let dry = create.params.iter().find(|p| p.name == "dry").unwrap();
        assert_eq!(dry.location, "query");
        assert!(!dry.required);
        assert_eq!(dry.default_value.as_deref(), Some("false"));

        let body = create.body.as_ref().expect("request body");
        assert_eq!(body.raw_type, "UserDto");
        let obj = body.example.as_object().expect("body example object");
        assert!(obj.contains_key("user_name"), "JsonProperty name: {obj:?}");
        assert!(obj.contains_key("id"));
        assert!(obj.contains_key("age"));
        assert_eq!(obj["tags"], serde_json::json!([""]));

        let list = outcome.endpoints.iter().find(|e| e.method_name == "list").unwrap();
        assert_eq!(list.http_methods, vec!["GET".to_string()]);
        assert_eq!(
            list.paths,
            vec!["/api/users/list".to_string(), "/api/users/all".to_string()]
        );
        let q = list.params.iter().find(|p| p.name == "q").unwrap();
        assert!(!q.required);
    }

    #[test]
    fn incremental_edit_reparses_only_changed_controller() {
        use openidea_plugin::mock::MockHost;
        let host = MockHost::install().with_capabilities(&["project.read", "storage", "events"]);
        host.set_project_root(Some("/proj"));
        host.add_file("pom.xml", "<project><artifactId>demo</artifactId></project>");
        host.add_file(
            "src/main/java/com/example/ApiController.java",
            "@RestController\npublic class ApiController {\n  @GetMapping(\"/a\") public String a(){return null;}\n}",
        );
        let project = host.invocation().project().expect("project");
        let mut index = Index::full(&project).unwrap();
        assert_eq!(index.endpoint_count(), 1);

        // Edit the existing controller (add a mapping) and create a new one.
        host.add_file(
            "src/main/java/com/example/ApiController.java",
            "@RestController\npublic class ApiController {\n  @GetMapping(\"/a\") public String a(){return null;}\n  @PostMapping(\"/b\") public String b(){return null;}\n}",
        );
        host.add_file(
            "src/main/java/com/example/NewController.java",
            "@RestController\npublic class NewController {\n  @GetMapping(\"/n\") public String n(){return null;}\n}",
        );
        index.apply(
            &project,
            &[
                "src/main/java/com/example/ApiController.java".to_string(),
                "src/main/java/com/example/NewController.java".to_string(),
            ],
            false,
        );

        let out = index.outcome();
        assert_eq!(out.endpoints.len(), 3, "{:#?}", out.endpoints);
        assert_eq!(out.java_files, 2, "new controller is part of the file list");
        assert_eq!(out.controllers, 2);
        let paths: Vec<&str> = out.endpoints.iter().map(|e| e.paths[0].as_str()).collect();
        assert!(paths.contains(&"/a") && paths.contains(&"/b") && paths.contains(&"/n"));
    }

    #[test]
    fn dto_edit_is_picked_up_when_its_controller_is_rescanned() {
        use openidea_plugin::mock::MockHost;
        let host = MockHost::install().with_capabilities(&["project.read", "storage", "events"]);
        host.set_project_root(Some("/proj"));
        host.add_file("pom.xml", "<project><artifactId>demo</artifactId></project>");
        host.add_file(
            "src/main/java/com/example/UserController.java",
            "package com.example;\n@RestController\npublic class UserController {\n  @PostMapping(\"/u\") public Object u(@RequestBody UserDto d){return d;}\n}",
        );
        host.add_file(
            "src/main/java/com/example/UserDto.java",
            "package com.example;\npublic class UserDto { private String name; }",
        );
        let project = host.invocation().project().expect("project");
        let mut index = Index::full(&project).unwrap();
        let body = index.outcome().endpoints[0].body.clone().expect("body");
        assert!(body.example.as_object().unwrap().contains_key("name"));

        // The DTO field is renamed; both files are dirty in one batch. The DTO
        // cache must be invalidated so the controller reparse sees the new field.
        host.add_file(
            "src/main/java/com/example/UserDto.java",
            "package com.example;\npublic class UserDto { private Integer age; }",
        );
        index.apply(
            &project,
            &[
                "src/main/java/com/example/UserDto.java".to_string(),
                "src/main/java/com/example/UserController.java".to_string(),
            ],
            false,
        );
        let body = index.outcome().endpoints[0].body.clone().expect("body");
        let obj = body.example.as_object().unwrap();
        assert!(!obj.contains_key("name"), "stale DTO field still present: {obj:?}");
        assert!(obj.contains_key("age"), "new DTO field missing: {obj:?}");
    }

    #[test]
    fn pom_edit_updates_module_without_rereading_java() {
        use openidea_plugin::mock::MockHost;
        let host = MockHost::install().with_capabilities(&["project.read", "storage", "events"]);
        host.set_project_root(Some("/proj"));
        host.add_file("pom.xml", "<project><artifactId>demo</artifactId></project>");
        host.add_file(
            "src/main/java/com/example/ApiController.java",
            "@RestController\npublic class ApiController {\n  @GetMapping(\"/a\") public String a(){return null;}\n}",
        );
        let project = host.invocation().project().expect("project");
        let mut index = Index::full(&project).unwrap();
        assert_eq!(index.outcome().endpoints[0].module, "demo");

        host.add_file("pom.xml", "<project><artifactId>demo-renamed</artifactId></project>");
        index.apply(&project, &[], true);
        let out = index.outcome();
        assert_eq!(out.endpoints.len(), 1, "Java files must not be re-read");
        assert_eq!(out.endpoints[0].module, "demo-renamed");
    }

    #[test]
    fn dto_edit_refreshes_its_dependents_without_a_controller_edit() {
        use openidea_plugin::mock::MockHost;
        let host = MockHost::install().with_capabilities(&["project.read", "storage", "events"]);
        host.set_project_root(Some("/proj"));
        host.add_file("pom.xml", "<project><artifactId>demo</artifactId></project>");
        host.add_file(
            "src/main/java/com/example/UserController.java",
            "package com.example;\n@RestController\npublic class UserController {\n  @PostMapping(\"/u\") public Object u(@RequestBody UserDto d){return d;}\n}",
        );
        host.add_file(
            "src/main/java/com/example/UserDto.java",
            "package com.example;\npublic class UserDto { private String name; }",
        );
        let project = host.invocation().project().expect("project");
        let mut index = Index::full(&project).unwrap();
        let body = index.outcome().endpoints[0].body.clone().expect("body");
        assert!(body.example.as_object().unwrap().contains_key("name"));

        // Only the DTO file changes — the controller is not re-saved. The
        // reverse dependency map must re-run just that controller.
        host.add_file(
            "src/main/java/com/example/UserDto.java",
            "package com.example;\npublic class UserDto { private Integer age; }",
        );
        index.apply(&project, &["src/main/java/com/example/UserDto.java".to_string()], false);

        let body = index.outcome().endpoints[0].body.clone().expect("body");
        let obj = body.example.as_object().unwrap();
        assert!(!obj.contains_key("name"), "stale DTO field still present: {obj:?}");
        assert!(obj.contains_key("age"), "new DTO field missing: {obj:?}");
    }

    #[test]
    fn base_class_edit_refreshes_dependent_controllers() {
        use openidea_plugin::mock::MockHost;
        let host = MockHost::install().with_capabilities(&["project.read", "storage", "events"]);
        host.set_project_root(Some("/proj"));
        host.add_file("pom.xml", "<project><artifactId>demo</artifactId></project>");
        host.add_file(
            "src/main/java/com/example/UserController.java",
            "package com.example;\n@RestController\npublic class UserController {\n  @PostMapping(\"/u\") public Object u(@RequestBody UserDto d){return d;}\n}",
        );
        host.add_file(
            "src/main/java/com/example/UserDto.java",
            "package com.example;\npublic class UserDto extends BaseDto { private String name; }",
        );
        host.add_file(
            "src/main/java/com/example/BaseDto.java",
            "package com.example;\npublic class BaseDto { private String tenantId; }",
        );
        let project = host.invocation().project().expect("project");
        let mut index = Index::full(&project).unwrap();
        let obj = index.outcome().endpoints[0].body.clone().unwrap().example;
        assert!(obj.as_object().unwrap().contains_key("tenantId"));

        // Change only the base class; inherited fields must be refreshed.
        host.add_file(
            "src/main/java/com/example/BaseDto.java",
            "package com.example;\npublic class BaseDto { private Long orgId; }",
        );
        index.apply(&project, &["src/main/java/com/example/BaseDto.java".to_string()], false);

        let obj = index.outcome().endpoints[0].body.clone().unwrap().example;
        let m = obj.as_object().unwrap();
        assert!(!m.contains_key("tenantId"), "stale base field still present: {m:?}");
        assert!(m.contains_key("orgId"), "new base field missing: {m:?}");
    }
}
