//! Spring MVC annotations -> Endpoint records.

use crate::dto::{DEFAULT_DEPTH, Resolver, kind_of, split_generic};
use crate::java::{Annotation, ArgVal, ParsedFile, TypeDecl, doc_summary};
use crate::model::{Endpoint, Param, fnv1a_hex};
use std::collections::HashMap;

const IGNORED_TYPES: &[&str] = &[
    "HttpServletRequest",
    "HttpServletResponse",
    "HttpSession",
    "ServletRequest",
    "ServletResponse",
    "MultipartHttpServletRequest",
    "Principal",
    "Authentication",
    "BindingResult",
    "Errors",
    "Model",
    "ModelAndView",
    "WebRequest",
    "UriComponentsBuilder",
    "RedirectAttributes",
    "HttpHeaders",
    "Locale",
    "TimeZone",
    "ZoneId",
];

const ALL_METHODS: &[&str] = &["GET", "POST", "PUT", "DELETE", "PATCH", "HEAD", "OPTIONS"];

fn is_mapping_annotation(name: &str) -> bool {
    matches!(
        name,
        "GetMapping" | "PostMapping" | "PutMapping" | "DeleteMapping" | "PatchMapping" | "RequestMapping"
    )
}

fn is_file_type(ty: &str) -> bool {
    let (outer, args) = split_generic(ty.trim());
    if matches!(simple_type(&outer).as_str(), "MultipartFile" | "Part") {
        return true;
    }
    args.iter().any(|a| is_file_type(a))
}

fn last_seg(name: &str) -> &str {
    let trimmed = name.trim().trim_end_matches("[]");
    name.rsplit('.').next().map(|_| trimmed).unwrap_or(trimmed)
}

fn simple_type(ty: &str) -> String {
    let (outer, _) = split_generic(ty.trim());
    outer.rsplit('.').next().unwrap_or(&outer).trim_end_matches("[]").to_string()
}

fn is_simple_type(ty: &str) -> bool {
    matches!(
        simple_type(ty).as_str(),
        "String"
            | "CharSequence"
            | "Character"
            | "char"
            | "int"
            | "Integer"
            | "long"
            | "Long"
            | "short"
            | "Short"
            | "byte"
            | "Byte"
            | "float"
            | "Float"
            | "double"
            | "Double"
            | "boolean"
            | "Boolean"
            | "BigDecimal"
            | "BigInteger"
            | "LocalDate"
            | "LocalDateTime"
            | "LocalTime"
            | "Date"
            | "Instant"
            | "ZonedDateTime"
            | "OffsetDateTime"
            | "UUID"
    )
}

fn annotation<'a>(anns: &'a [Annotation], name: &str) -> Option<&'a Annotation> {
    anns.iter().find(|a| a.name == name)
}

fn bool_arg(ann: &Annotation, key: &str) -> Option<bool> {
    match ann.arg(&[key])? {
        ArgVal::Ident(s) => match s.as_str() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        },
        ArgVal::Str(s) => match s.as_str() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

fn unwrap_optional(ty: &str) -> (String, bool) {
    let t = ty.trim();
    if let Some(inner) = t.strip_prefix("Optional<").and_then(|s| s.strip_suffix('>')) {
        return (inner.trim().to_string(), true);
    }
    (t.to_string(), false)
}

pub fn join_path(prefix: &str, path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for p in [prefix, path] {
        let t = p.trim().trim_matches('/');
        if !t.is_empty() {
            parts.push(t);
        }
    }
    if parts.is_empty() {
        "/".to_string()
    } else {
        format!("/{}", parts.join("/"))
    }
}

/// Spring path templates may carry regexes or optional markers
/// (`/{id:\d+}`, `/{id?}`). The editor only needs the variable name.
fn normalize_path(path: &str) -> String {
    let chars: Vec<char> = path.chars().collect();
    let mut out = String::with_capacity(path.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '{' {
            let start = i;
            let mut depth = 0i32;
            let mut j = i;
            while j < chars.len() {
                match chars[j] {
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            j += 1;
                            break;
                        }
                    }
                    _ => {}
                }
                j += 1;
            }
            if j > start && depth == 0 {
                let inner: String = chars[start + 1..j - 1].iter().collect();
                let name = inner.split([':', '?']).next().unwrap_or("").trim();
                if !name.is_empty() && !name.contains('/') {
                    out.push('{');
                    out.push_str(name);
                    out.push('}');
                    i = j;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn mapping_methods(ann: &Annotation) -> Vec<String> {
    match ann.name.as_str() {
        "GetMapping" => vec!["GET".to_string()],
        "PostMapping" => vec!["POST".to_string()],
        "PutMapping" => vec!["PUT".to_string()],
        "DeleteMapping" => vec!["DELETE".to_string()],
        "PatchMapping" => vec!["PATCH".to_string()],
        "RequestMapping" => {
            let ms = ann.enum_names(&["method"]);
            if ms.is_empty() {
                // Spring accepts every method when `method` is omitted; the
                // caller applies class-level constraints or ALL_METHODS.
                Vec::new()
            } else {
                ms.into_iter().map(|m| m.to_uppercase()).collect()
            }
        }
        _ => Vec::new(),
    }
}

fn media_values(ann: &Annotation, key: &str, consts: &HashMap<String, String>) -> Vec<String> {
    let plain = ann.strings(&[key], consts);
    if !plain.is_empty() {
        return plain;
    }
    fn walk(v: &ArgVal, out: &mut Vec<String>) {
        match v {
            ArgVal::Str(s) => out.push(s.clone()),
            ArgVal::Ident(s) | ArgVal::Other(s) => {
                let name = s.rsplit('.').next().unwrap_or(s);
                let mapped = match name {
                    "MULTIPART_FORM_DATA_VALUE" | "MULTIPART_FORM_DATA" => Some("multipart/form-data"),
                    "APPLICATION_FORM_URLENCODED_VALUE" | "APPLICATION_FORM_URLENCODED" => {
                        Some("application/x-www-form-urlencoded")
                    }
                    "APPLICATION_JSON_VALUE" | "APPLICATION_JSON" => Some("application/json"),
                    "APPLICATION_XML_VALUE" | "APPLICATION_XML" => Some("application/xml"),
                    "TEXT_PLAIN_VALUE" | "TEXT_PLAIN" => Some("text/plain"),
                    "TEXT_EVENT_STREAM_VALUE" | "TEXT_EVENT_STREAM" => Some("text/event-stream"),
                    "APPLICATION_OCTET_STREAM_VALUE" | "APPLICATION_OCTET_STREAM" => {
                        Some("application/octet-stream")
                    }
                    _ => None,
                };
                if let Some(m) = mapped {
                    out.push(m.to_string());
                }
            }
            ArgVal::Array(items) => items.iter().for_each(|i| walk(i, out)),
        }
    }
    let mut out = Vec::new();
    if let Some(v) = ann.arg(&[key]) {
        walk(v, &mut out);
    }
    out
}

fn mapping_paths(ann: &Annotation, consts: &HashMap<String, String>) -> Vec<String> {
    let ps = ann.strings(&["value", "path"], consts);
    if ps.is_empty() {
        vec![String::new()]
    } else {
        ps
    }
}

fn param_description(anns: &[Annotation], consts: &HashMap<String, String>) -> String {
    for a in anns {
        let key = match a.name.as_str() {
            "ApiParam" => "value",
            "Parameter" => "description",
            "Schema" => "description",
            _ => continue,
        };
        if let Some(v) = a.strings(&[key], consts).into_iter().next() {
            return v;
        }
    }
    String::new()
}

fn method_summary(m: &crate::java::MethodDecl, consts: &HashMap<String, String>) -> String {
    if let Some(d) = &m.doc
        && !d.is_empty()
    {
        return d.clone();
    }
    for a in &m.annotations {
        let key = match a.name.as_str() {
            "Operation" => "summary",
            "ApiOperation" => "value",
            _ => continue,
        };
        if let Some(v) = a.strings(&[key], consts).into_iter().next() {
            return v;
        }
    }
    String::new()
}

pub fn endpoints_of(
    file: &ParsedFile,
    file_path: &str,
    module: &str,
    resolver: &mut Resolver,
) -> Vec<Endpoint> {
    let mut out = Vec::new();
    for decl in &file.types {
        if !(decl.has_annotation("RestController") || decl.has_annotation("Controller")) {
            continue;
        }
        out.extend(class_endpoints(decl, file_path, module, resolver));
    }
    out
}

fn class_endpoints(
    decl: &TypeDecl,
    file_path: &str,
    module: &str,
    resolver: &mut Resolver,
) -> Vec<Endpoint> {
    let consts = decl.consts();
    let class_ann = decl.annotation("RequestMapping");
    let prefixes = match class_ann {
        Some(a) => mapping_paths(a, &consts),
        None => vec![String::new()],
    };
    let class_methods = class_ann.map(mapping_methods).unwrap_or_default();
    let class_consumes = class_ann
        .map(|a| media_values(a, "consumes", &consts))
        .unwrap_or_default();
    let class_produces = class_ann
        .map(|a| media_values(a, "produces", &consts))
        .unwrap_or_default();
    let class_summary = decl.doc.as_deref().map(doc_summary).unwrap_or_default();
    let mut out = Vec::new();
    for m in &decl.methods {
        let mut methods: Vec<String> = Vec::new();
        let mut paths: Vec<String> = Vec::new();
        let mut produces: Vec<String> = Vec::new();
        let mut consumes: Vec<String> = Vec::new();
        let mut mapping_found = false;
        for a in &m.annotations {
            if !is_mapping_annotation(&a.name) {
                continue;
            }
            mapping_found = true;
            let ms = mapping_methods(a);
            let effective: Vec<String> = if ms.is_empty() {
                if class_methods.is_empty() {
                    ALL_METHODS.iter().map(|m| (*m).to_string()).collect()
                } else {
                    class_methods.clone()
                }
            } else if !class_methods.is_empty() {
                let narrowed: Vec<String> = ms
                    .iter()
                    .filter(|m| class_methods.iter().any(|c| c == *m))
                    .cloned()
                    .collect();
                if narrowed.is_empty() { ms } else { narrowed }
            } else {
                ms
            };
            methods.extend(effective);
            for p in mapping_paths(a, &consts) {
                for prefix in &prefixes {
                    let full = normalize_path(&join_path(prefix, &p));
                    if !paths.contains(&full) {
                        paths.push(full);
                    }
                }
            }
            produces.extend(media_values(a, "produces", &consts));
            consumes.extend(media_values(a, "consumes", &consts));
        }
        if !mapping_found || paths.is_empty() {
            continue;
        }
        if produces.is_empty() {
            produces = class_produces.clone();
        }
        if consumes.is_empty() {
            consumes = class_consumes.clone();
        }
        let mut params: Vec<Param> = Vec::new();
        let mut body: Option<crate::model::BodySchema> = None;
        for p in &m.params {
            let (ty, _optional) = unwrap_optional(&p.ty);
            let simple = simple_type(&ty);
            if IGNORED_TYPES.contains(&simple.as_str()) {
                continue;
            }
            if annotation(&p.annotations, "AuthenticationPrincipal").is_some()
                || annotation(&p.annotations, "SessionAttribute").is_some()
                || annotation(&p.annotations, "RequestAttribute").is_some()
            {
                continue;
            }
            // Multipart file parts, whether spelled `@RequestParam MultipartFile`
            // or `@RequestPart(...) MultipartFile` / `Part`.
            if is_file_type(&ty) {
                let ann = annotation(&p.annotations, "RequestParam")
                    .or_else(|| annotation(&p.annotations, "RequestPart"));
                let name = ann
                    .and_then(|a| a.strings(&["value", "name"], &consts).into_iter().next())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| p.name.clone());
                let mut required = true;
                if let Some(r) = ann.and_then(|a| bool_arg(a, "required")) {
                    required = r;
                }
                params.push(Param {
                    name,
                    location: "file".to_string(),
                    java_type: ty.clone(),
                    kind: "file".to_string(),
                    required,
                    default_value: None,
                    description: param_description(&p.annotations, &consts),
                    line: p.line,
                });
                continue;
            }
            // RequestPart on a non-file type is a multipart/form-data field.
            if let Some(ann) = annotation(&p.annotations, "RequestPart") {
                let name = ann
                    .strings(&["value", "name"], &consts)
                    .into_iter()
                    .next()
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| p.name.clone());
                let mut required = true;
                if let Some(r) = bool_arg(ann, "required") {
                    required = r;
                }
                params.push(Param {
                    name,
                    location: "form".to_string(),
                    java_type: ty.clone(),
                    kind: kind_of(&ty).to_string(),
                    required,
                    default_value: None,
                    description: param_description(&p.annotations, &consts),
                    line: p.line,
                });
                continue;
            }
            if annotation(&p.annotations, "RequestBody").is_some() {
                body = Some(resolver.schema(&ty, &decl.package, DEFAULT_DEPTH));
                continue;
            }
            let located = ["PathVariable", "RequestParam", "RequestHeader", "CookieValue"]
                .iter()
                .find_map(|n| annotation(&p.annotations, n).map(|a| (*n, a)));
            if let Some((ann_name, ann)) = located {
                let location = match ann_name {
                    "PathVariable" => "path",
                    "RequestParam" => "query",
                    "RequestHeader" => "header",
                    _ => "cookie",
                };
                let name = ann
                    .strings(&["value", "name"], &consts)
                    .into_iter()
                    .next()
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| p.name.clone());
                let mut required = match ann_name {
                    "PathVariable" => true,
                    _ => !_optional,
                };
                if let Some(r) = bool_arg(ann, "required") {
                    required = r;
                }
                let default_value = ann.strings(&["defaultValue"], &consts).into_iter().next().filter(|s| !s.is_empty());
                if default_value.is_some() {
                    required = false;
                }
                if p.annotations
                    .iter()
                    .any(|a| matches!(a.name.as_str(), "NotNull" | "NotEmpty" | "NotBlank" | "Nonnull"))
                {
                    required = true;
                }
                params.push(Param {
                    name,
                    location: location.to_string(),
                    java_type: ty.clone(),
                    kind: kind_of(&ty).to_string(),
                    required,
                    default_value,
                    description: param_description(&p.annotations, &consts),
                    line: p.line,
                });
                continue;
            }
            // No binding annotation: simple values are optional query params;
            // objects behave like @ModelAttribute and are expanded field by field.
            if is_simple_type(&ty) {
                params.push(Param {
                    name: p.name.clone(),
                    location: "query".to_string(),
                    java_type: ty.clone(),
                    kind: kind_of(&ty).to_string(),
                    required: false,
                    default_value: None,
                    description: param_description(&p.annotations, &consts),
                    line: p.line,
                });
            } else {
                let schema = resolver.schema(&ty, &decl.package, 2);
                for f in schema.fields {
                    if f.kind == "object" {
                        continue;
                    }
                    params.push(Param {
                        location: "query".to_string(),
                        ..f
                    });
                }
            }
        }
        let form_body = consumes.iter().any(|c| {
            let c = c.to_ascii_lowercase();
            c.contains("multipart/form-data") || c.contains("application/x-www-form-urlencoded")
        }) || params.iter().any(|p| p.location == "file");
        if form_body {
            for p in &mut params {
                if p.location == "query" {
                    p.location = "form".to_string();
                }
            }
        }
        let deprecated = m.annotations.iter().any(|a| a.name == "Deprecated");
        let summary = method_summary(m, &consts);
        let id = fnv1a_hex(&format!("{}#{}#{}", file_path, m.name, paths.join("|")));
        out.push(Endpoint {
            id,
            module: module.to_string(),
            package: decl.package.clone(),
            class_name: decl.name.clone(),
            class_file: file_path.to_string(),
            class_line: decl.line,
            class_summary: class_summary.clone(),
            method_name: m.name.clone(),
            http_methods: methods,
            paths,
            summary,
            method_line: m.line,
            deprecated,
            params,
            body,
            produces,
            consumes,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_paths() {
        assert_eq!(join_path("/api/user", "/list"), "/api/user/list");
        assert_eq!(join_path("api", "list"), "/api/list");
        assert_eq!(join_path("", ""), "/");
        assert_eq!(join_path("/", "/x/"), "/x");
    }
}
