//! Turns a Java type into the JSON the Body editor starts with.

use crate::java::{FieldDecl, TypeDecl, parse_file};
use crate::model::{BodySchema, Param};
use openidea_plugin::host::Project;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};

pub const DEFAULT_DEPTH: u32 = 4;

type Bindings = HashMap<String, String>;

/// Persistent cache of parsed DTO/type declarations, shared across scans so an
/// incremental rescan re-reads only the changed files.
#[derive(Default)]
pub struct DtoCache {
    /// Type simple name -> parsed declaration (`None` = looked up, not found).
    by_type: HashMap<String, Option<TypeDecl>>,
    /// File path -> simple names of the types that file defines, for invalidation.
    types_by_file: HashMap<String, Vec<String>>,
}

impl DtoCache {
    /// Drops everything a file contributed and returns the type names it defined.
    /// Call before re-parsing a changed file.
    pub fn invalidate_file(&mut self, path: &str) -> Vec<String> {
        let Some(names) = self.types_by_file.remove(path) else {
            return Vec::new();
        };
        for name in &names {
            self.by_type.remove(name);
        }
        names
    }
}

pub struct Resolver<'a> {
    project: &'a Project,
    by_name: &'a HashMap<String, String>,
    cache: &'a mut DtoCache,
    /// Simple names of the types resolved while building the current file's
    /// endpoints, so the caller can record which DTOs a controller depends on.
    resolved: HashSet<String>,
}

fn strip_optional(ty: &str) -> &str {
    let t = ty.trim();
    if let Some(inner) = t.strip_prefix("Optional<").and_then(|s| s.strip_suffix('>')) {
        return inner.trim();
    }
    t
}

/// Replaces generic type variables (`T`, `R`, ...) in a type expression with
/// their bound arguments, e.g. `List<T>` + {T: User} -> `List<User>`.
fn substitute_type(ty: &str, bindings: &Bindings) -> String {
    if bindings.is_empty() {
        return ty.to_string();
    }
    let mut out = String::with_capacity(ty.len());
    let mut i = 0;
    while i < ty.len() {
        let ch = ty[i..].chars().next().unwrap();
        if ch.is_ascii_alphabetic() || ch == '_' || ch == '$' {
            let start = i;
            let mut j = i + ch.len_utf8();
            while j < ty.len() {
                let c = ty[j..].chars().next().unwrap();
                if c.is_ascii_alphanumeric() || c == '_' || c == '$' {
                    j += c.len_utf8();
                } else {
                    break;
                }
            }
            let word = &ty[start..j];
            out.push_str(bindings.get(word).map(String::as_str).unwrap_or(word));
            i = j;
        } else {
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn local_bindings(outer: &Bindings, decl: &TypeDecl, args: &[String]) -> Bindings {
    let mut local = outer.clone();
    for (i, name) in decl.type_params.iter().enumerate() {
        if let Some(arg) = args.get(i) {
            local.insert(name.clone(), substitute_type(arg, outer));
        }
    }
    local
}

/// Own fields first, then inherited fields (so a subclass field wins on the
/// same JSON name). Each field carries the bindings and package of the class
/// that declares it.
type ResolvedField = (FieldDecl, Bindings, String);

impl<'a> Resolver<'a> {
    fn collect_fields(
        &mut self,
        decl: &TypeDecl,
        bindings: &Bindings,
        stack: &mut Vec<String>,
    ) -> Vec<ResolvedField> {
        let mut out: Vec<ResolvedField> = Vec::new();
        for f in &decl.fields {
            out.push((f.clone(), bindings.clone(), decl.package.clone()));
        }
        if stack.iter().any(|s| s == &decl.name) {
            return out;
        }
        let Some(base_ty) = &decl.extends else { return out };
        let base_ty = substitute_type(base_ty, bindings);
        let (base_outer, base_args) = split_generic(&base_ty);
        let Some(base) = self.decl(&base_outer) else { return out };
        let base_bindings = local_bindings(bindings, &base, &base_args);
        stack.push(decl.name.clone());
        out.extend(self.collect_fields(&base, &base_bindings, stack));
        stack.pop();
        out
    }
}

/// `List<User>` -> ("List", ["User"])
pub fn split_generic(ty: &str) -> (String, Vec<String>) {
    let t = ty.trim();
    let Some(open) = t.find('<') else {
        return (t.to_string(), Vec::new());
    };
    let outer = t[..open].trim().to_string();
    let Some(close) = t.rfind('>') else {
        return (outer, Vec::new());
    };
    let inner = &t[open + 1..close];
    let mut args = Vec::new();
    let mut depth = 0i32;
    let mut cur = String::new();
    for c in inner.chars() {
        match c {
            '<' => {
                depth += 1;
                cur.push(c);
            }
            '>' => {
                depth -= 1;
                cur.push(c);
            }
            ',' if depth == 0 => {
                args.push(cur.trim().to_string());
                cur.clear();
            }
            _ => cur.push(c),
        }
    }
    if !cur.trim().is_empty() {
        args.push(cur.trim().to_string());
    }
    (outer, args)
}

fn initial_example(ty: &str, initial: Option<&str>) -> Option<Value> {
    let v = initial?.trim();
    if v.is_empty() {
        return None;
    }
    match kind_of(ty) {
        "string" => Some(Value::String(v.to_string())),
        "integer" => v.parse::<i64>().ok().map(|n| Value::Number(n.into())),
        "number" => v
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map(Value::Number),
        "boolean" => match v {
            "true" => Some(Value::Bool(true)),
            "false" => Some(Value::Bool(false)),
            _ => None,
        },
        _ if !is_known_builtin(ty) => Some(Value::String(v.to_string())),
        _ => None,
    }
}

fn last_segment(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name).trim()
}

pub fn kind_of(ty: &str) -> &'static str {
    let t = ty.trim().trim_start_matches("final ").trim();
    if t.ends_with("[]") {
        return "array";
    }
    let (outer, _) = split_generic(t);
    let o = last_segment(&outer);
    match o {
        "String" | "CharSequence" | "Character" | "char" | "StringBuilder" | "StringBuffer" | "LocalDate"
        | "LocalDateTime" | "LocalTime" | "Date" | "Instant" | "ZonedDateTime" | "OffsetDateTime" | "Timestamp"
        | "UUID" | "URI" | "URL" => "string",
        "int" | "Integer" | "long" | "Long" | "short" | "Short" | "byte" | "Byte" | "BigInteger" => "integer",
        "float" | "Float" | "double" | "Double" | "BigDecimal" | "Number" => "number",
        "boolean" | "Boolean" => "boolean",
        "List" | "ArrayList" | "LinkedList" | "Set" | "HashSet" | "LinkedHashSet" | "Collection" | "Iterable"
        | "Stream" | "Vector" => "array",
        "Map" | "HashMap" | "LinkedHashMap" | "TreeMap" | "JSONObject" | "JsonNode" | "ObjectNode" => "object",
        _ => "object",
    }
}

fn is_array_type(ty: &str) -> Option<String> {
    let t = ty.trim();
    if let Some(inner) = t.strip_suffix("[]") {
        return Some(inner.to_string());
    }
    let (outer, args) = split_generic(t);
    let o = last_segment(&outer);
    if matches!(
        o,
        "List" | "ArrayList" | "LinkedList" | "Set" | "HashSet" | "LinkedHashSet" | "Collection" | "Iterable" | "Stream" | "Vector"
    ) {
        return Some(args.into_iter().next().unwrap_or_else(|| "Object".to_string()));
    }
    None
}

impl<'a> Resolver<'a> {
    pub fn new(project: &'a Project, by_name: &'a HashMap<String, String>, cache: &'a mut DtoCache) -> Self {
        Self { project, by_name, cache, resolved: HashSet::new() }
    }

    /// Types this resolver looked up (and found a file for) since it was built.
    pub fn take_resolved(&mut self) -> HashSet<String> {
        std::mem::take(&mut self.resolved)
    }

    fn decl(&mut self, name: &str) -> Option<TypeDecl> {
        let key = last_segment(name).to_string();
        if let Some(v) = self.cache.by_type.get(&key) {
            if v.is_some() {
                self.resolved.insert(key.clone());
            }
            return v.clone();
        }
        let path = self.by_name.get(&key).cloned();
        let found = match path {
            Some(path) => match self.project.read_file(&path).ok() {
                Some(src) => {
                    let file = parse_file(&src);
                    let names: Vec<String> = file.types.iter().map(|t| t.name.clone()).collect();
                    self.cache.types_by_file.insert(path, names);
                    file.types.into_iter().find(|t| t.name == key)
                }
                None => None,
            },
            None => None,
        };
        if found.is_some() {
            self.resolved.insert(key.clone());
        }
        self.cache.by_type.insert(key, found.clone());
        found
    }

    pub fn schema(&mut self, ty: &str, pkg: &str, depth: u32) -> BodySchema {
        self.schema_with(ty, pkg, depth, &Bindings::new())
    }

    fn schema_with(&mut self, ty: &str, pkg: &str, depth: u32, bindings: &Bindings) -> BodySchema {
        let raw = ty.trim().to_string();
        let ty = substitute_type(strip_optional(ty), bindings);
        let (outer, args) = split_generic(&ty);
        if let Some(inner) = is_array_type(&ty) {
            let item = self.example_with(&inner, pkg, depth.saturating_sub(1), &mut Vec::new(), bindings);
            return BodySchema {
                json_type: "array".to_string(),
                raw_type: raw,
                fields: Vec::new(),
                example: Value::Array(vec![item]),
                missing: false,
            };
        }
        let o = last_segment(&outer);
        if matches!(o, "Map" | "HashMap" | "LinkedHashMap" | "TreeMap" | "JSONObject" | "JsonNode" | "ObjectNode") {
            return BodySchema {
                json_type: "object".to_string(),
                raw_type: raw,
                fields: Vec::new(),
                example: Value::Object(Map::new()),
                missing: false,
            };
        }
        if let Some(decl) = self.decl(&outer) {
            if decl.kind == "enum" {
                return BodySchema {
                    json_type: "string".to_string(),
                    raw_type: raw,
                    fields: Vec::new(),
                    example: Value::String(decl.enum_constants.first().cloned().unwrap_or_default()),
                    missing: false,
                };
            }
            let local = local_bindings(bindings, &decl, &args);
            let mut fields = Vec::new();
            let mut map = Map::new();
            let mut seen = vec![decl.name.clone()];
            let consts = decl.consts();
            let field_list = self.collect_fields(&decl, &local, &mut Vec::new());
            for (f, fb, fpkg) in field_list {
                if f.is_static || f.name == "serialVersionUID" {
                    continue;
                }
                if f.annotations.iter().any(|a| a.name == "JsonIgnore") {
                    continue;
                }
                let json_name = f
                    .annotations
                    .iter()
                    .find(|a| a.name == "JsonProperty")
                    .and_then(|a| a.strings(&["value"], &consts).into_iter().next())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| f.name.clone());
                if map.contains_key(&json_name) {
                    continue;
                }
                let fty = substitute_type(&f.ty, &fb);
                let kind = kind_of(&fty);
                let required = f.annotations.iter().any(|a| {
                    matches!(a.name.as_str(), "NotNull" | "NotEmpty" | "NotBlank" | "Nonnull")
                        || (a.name == "JsonProperty" && a.args.iter().any(|(k, v)| k == "required" && matches!(v, crate::java::ArgVal::Ident(s) if s == "true")))
                });
                let description = f
                    .annotations
                    .iter()
                    .find_map(|a| {
                        let key = match a.name.as_str() {
                            "Schema" => Some("description"),
                            "ApiModelProperty" | "ApiParam" => Some("value"),
                            "Parameter" => Some("description"),
                            _ => None,
                        }?;
                        a.strings(&[key], &consts).into_iter().next()
                    })
                    .unwrap_or_default();
                fields.push(Param {
                    name: json_name.clone(),
                    location: "body".to_string(),
                    java_type: fty.clone(),
                    kind: kind.to_string(),
                    required,
                    default_value: None,
                    description,
                    line: f.line,
                });
                let value = if depth <= 1 {
                    Value::Object(Map::new())
                } else if let Some(v) = initial_example(&fty, f.initial_value.as_deref()) {
                    v
                } else {
                    self.example_with(&fty, &fpkg, depth - 1, &mut seen, &fb)
                };
                map.insert(json_name, value);
            }
            return BodySchema {
                json_type: "object".to_string(),
                raw_type: raw,
                fields,
                example: Value::Object(map),
                missing: false,
            };
        }
        BodySchema {
            json_type: kind_of(&ty).to_string(),
            raw_type: raw.clone(),
            fields: Vec::new(),
            example: self.example_with(&ty, pkg, depth, &mut Vec::new(), bindings),
            missing: !matches!(
                kind_of(&ty),
                "string" | "integer" | "number" | "boolean" | "array" | "object"
            ) || !is_known_builtin(&ty),
        }
    }

    fn example_with(
        &mut self,
        ty: &str,
        pkg: &str,
        depth: u32,
        seen: &mut Vec<String>,
        bindings: &Bindings,
    ) -> Value {
        let ty = substitute_type(strip_optional(ty), bindings);
        if let Some(inner) = is_array_type(&ty) {
            if depth <= 1 {
                return Value::Array(Vec::new());
            }
            let item = self.example_with(&inner, pkg, depth - 1, seen, bindings);
            return Value::Array(vec![item]);
        }
        let (outer, args) = split_generic(&ty);
        let o = last_segment(&outer);
        if o == "Map" || o == "HashMap" || o == "LinkedHashMap" || o == "JSONObject" || o == "JsonNode" {
            let mut m = Map::new();
            if let (Some(k), Some(v)) = (args.first(), args.get(1))
                && depth > 1
            {
                m.insert(k.clone(), self.example_with(v, pkg, depth - 1, seen, bindings));
            }
            return Value::Object(m);
        }
        if let Some(decl) = self.decl(&outer) {
            if decl.kind == "enum" {
                return Value::String(decl.enum_constants.first().cloned().unwrap_or_default());
            }
            if seen.iter().any(|s| s == &decl.name) || depth <= 1 {
                return Value::Object(Map::new());
            }
            let local = local_bindings(bindings, &decl, &args);
            let mut map = Map::new();
            seen.push(decl.name.clone());
            let consts = decl.consts();
            let field_list = self.collect_fields(&decl, &local, &mut Vec::new());
            for (f, fb, fpkg) in field_list {
                if f.is_static || f.name == "serialVersionUID" {
                    continue;
                }
                if f.annotations.iter().any(|a| a.name == "JsonIgnore") {
                    continue;
                }
                let json_name = f
                    .annotations
                    .iter()
                    .find(|a| a.name == "JsonProperty")
                    .and_then(|a| a.strings(&["value"], &consts).into_iter().next())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| f.name.clone());
                if map.contains_key(&json_name) {
                    continue;
                }
                let fty = substitute_type(&f.ty, &fb);
                let v = initial_example(&fty, f.initial_value.as_deref())
                    .unwrap_or_else(|| self.example_with(&fty, &fpkg, depth - 1, seen, &fb));
                map.insert(json_name, v);
            }
            seen.pop();
            return Value::Object(map);
        }
        match kind_of(&ty) {
            "string" => {
                let example = match last_segment(&outer) {
                    "LocalDate" => "2026-01-01",
                    "LocalDateTime" | "ZonedDateTime" | "OffsetDateTime" | "Timestamp" => "2026-01-01T00:00:00",
                    "LocalTime" => "00:00:00",
                    "Instant" => "2026-01-01T00:00:00Z",
                    _ => "",
                };
                Value::String(example.to_string())
            }
            "integer" => serde_json::json!(0),
            "number" => serde_json::json!(0),
            "boolean" => Value::Bool(false),
            "array" => Value::Array(Vec::new()),
            _ => Value::Object(Map::new()),
        }
    }
}

fn is_known_builtin(ty: &str) -> bool {
    let t = ty.trim();
    if t.ends_with("[]") {
        return true;
    }
    let (outer, _) = split_generic(t);
    let o = last_segment(&outer);
    matches!(
        o,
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
            | "Number"
            | "List"
            | "ArrayList"
            | "LinkedList"
            | "Set"
            | "HashSet"
            | "Collection"
            | "Iterable"
            | "Map"
            | "HashMap"
            | "LinkedHashMap"
            | "JSONObject"
            | "JsonNode"
            | "Object"
            | "LocalDate"
            | "LocalDateTime"
            | "LocalTime"
            | "Date"
            | "Instant"
            | "ZonedDateTime"
            | "OffsetDateTime"
            | "Timestamp"
            | "UUID"
    )
}
