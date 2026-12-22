//! A deliberately small Java reader: package/imports, type declarations,
//! annotations, fields, methods and parameters. It is not a compiler and does
//! not look inside method bodies.

use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Ident(String),
    Str(String),
    Punct(char),
    Doc(String),
    Other(String),
}

#[derive(Clone, Debug)]
pub struct Token {
    pub tok: Tok,
    pub line: u32,
}

fn unescape(c: char) -> char {
    match c {
        'n' => '\n',
        't' => '\t',
        'r' => '\r',
        '0' => '\0',
        other => other,
    }
}

pub fn lex(src: &str) -> Vec<Token> {
    let cs: Vec<char> = src.chars().collect();
    let n = cs.len();
    let mut out = Vec::new();
    let mut i = 0usize;
    let mut line = 1u32;
    while i < n {
        let c = cs[i];
        if c == '\n' {
            line += 1;
            i += 1;
            continue;
        }
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c == '/' && i + 1 < n && cs[i + 1] == '/' {
            while i < n && cs[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && i + 1 < n && cs[i + 1] == '*' {
            let start_line = line;
            let is_doc = i + 2 < n && cs[i + 2] == '*';
            let mut j = i + 2;
            let mut text = String::new();
            while j + 1 < n && !(cs[j] == '*' && cs[j + 1] == '/') {
                if cs[j] == '\n' {
                    line += 1;
                }
                text.push(cs[j]);
                j += 1;
            }
            i = if j + 1 < n { j + 2 } else { n };
            if is_doc {
                out.push(Token { tok: Tok::Doc(text), line: start_line });
            }
            continue;
        }
        if c == '"' {
            let start_line = line;
            if i + 2 < n && cs[i + 1] == '"' && cs[i + 2] == '"' {
                let mut j = i + 3;
                let mut text = String::new();
                while j < n {
                    if cs[j] == '"' && j + 2 < n && cs[j + 1] == '"' && cs[j + 2] == '"' {
                        j += 3;
                        break;
                    }
                    if cs[j] == '\n' {
                        line += 1;
                    }
                    text.push(cs[j]);
                    j += 1;
                }
                out.push(Token { tok: Tok::Str(text.trim().to_string()), line: start_line });
                i = j;
                continue;
            }
            let mut j = i + 1;
            let mut text = String::new();
            while j < n {
                let ch = cs[j];
                if ch == '\\' && j + 1 < n {
                    text.push(unescape(cs[j + 1]));
                    j += 2;
                    continue;
                }
                if ch == '"' {
                    j += 1;
                    break;
                }
                if ch == '\n' {
                    line += 1;
                }
                text.push(ch);
                j += 1;
            }
            out.push(Token { tok: Tok::Str(text), line: start_line });
            i = j;
            continue;
        }
        if c == '\'' {
            let mut j = i + 1;
            let mut ch = '\0';
            if j < n {
                if cs[j] == '\\' && j + 1 < n {
                    ch = cs[j + 1];
                    j += 2;
                } else {
                    ch = cs[j];
                    j += 1;
                }
            }
            while j < n && cs[j] != '\'' {
                j += 1;
            }
            if j < n {
                j += 1;
            }
            out.push(Token { tok: Tok::Other(ch.to_string()), line });
            i = j;
            continue;
        }
        if c.is_alphabetic() || c == '_' || c == '$' {
            let mut j = i + 1;
            while j < n && (cs[j].is_alphanumeric() || cs[j] == '_' || cs[j] == '$') {
                j += 1;
            }
            let s: String = cs[i..j].iter().collect();
            out.push(Token { tok: Tok::Ident(s), line });
            i = j;
            continue;
        }
        if c.is_ascii_digit() {
            let mut j = i + 1;
            while j < n && (cs[j].is_ascii_alphanumeric() || cs[j] == '.' || cs[j] == '_') {
                j += 1;
            }
            let s: String = cs[i..j].iter().collect();
            out.push(Token { tok: Tok::Other(s), line });
            i = j;
            continue;
        }
        out.push(Token { tok: Tok::Punct(c), line });
        i += 1;
    }
    out
}

#[derive(Clone, Debug, PartialEq)]
pub enum ArgVal {
    Str(String),
    Array(Vec<ArgVal>),
    Ident(String),
    Other(String),
}

#[derive(Clone, Debug, Default)]
pub struct Annotation {
    pub name: String,
    pub args: Vec<(String, ArgVal)>,
    pub line: u32,
}

impl Annotation {
    pub fn arg(&self, keys: &[&str]) -> Option<&ArgVal> {
        self.args.iter().find(|(k, _)| keys.contains(&k.as_str())).map(|(_, v)| v)
    }

    /// Plain string values of `value`/`path`-style arguments, resolving
    /// `static final String` constants of the declaring type.
    pub fn strings(&self, keys: &[&str], consts: &HashMap<String, String>) -> Vec<String> {
        match self.arg(keys) {
            Some(v) => value_strings(v, consts),
            None => Vec::new(),
        }
    }

    pub fn string(&self, keys: &[&str], consts: &HashMap<String, String>) -> Option<String> {
        self.strings(keys, consts).into_iter().next()
    }

    /// First plain value without constant resolution (used for names).
    pub fn literal(&self, keys: &[&str]) -> Option<String> {
        let mut out = Vec::new();
        plain_strings(self.arg(keys)?, &mut out);
        out.into_iter().next()
    }

    /// `RequestMethod.GET`-style values: the last segment of each.
    pub fn enum_names(&self, keys: &[&str]) -> Vec<String> {
        let Some(v) = self.arg(keys) else { return Vec::new() };
        enum_names(v)
    }
}

fn plain_strings(v: &ArgVal, out: &mut Vec<String>) {
    match v {
        ArgVal::Str(s) => out.push(s.clone()),
        ArgVal::Array(items) => items.iter().for_each(|i| plain_strings(i, out)),
        _ => {}
    }
}

fn value_strings(v: &ArgVal, consts: &HashMap<String, String>) -> Vec<String> {
    match v {
        ArgVal::Str(s) => vec![s.clone()],
        ArgVal::Ident(name) => consts.get(name).cloned().into_iter().collect(),
        ArgVal::Array(items) => items.iter().flat_map(|i| value_strings(i, consts)).collect(),
        // `BASE + "/list"`-style concatenations of constants and literals
        ArgVal::Other(text) => eval_concat(text, consts).into_iter().collect(),
    }
}

fn eval_concat(text: &str, consts: &HashMap<String, String>) -> Option<String> {
    let mut out = String::new();
    for part in text.split('+') {
        let p = part.trim();
        if p.len() >= 2 && p.starts_with('"') && p.ends_with('"') {
            out.push_str(&p[1..p.len() - 1]);
        } else if let Some(v) = consts.get(p) {
            out.push_str(v);
        } else {
            return None;
        }
    }
    Some(out)
}

fn enum_names(v: &ArgVal) -> Vec<String> {
    match v {
        ArgVal::Str(s) => vec![s.clone()],
        ArgVal::Ident(s) => vec![s.rsplit('.').next().unwrap_or(s).to_string()],
        ArgVal::Other(s) => s.rsplit('.').next().map(|x| vec![x.to_string()]).unwrap_or_default(),
        ArgVal::Array(items) => items.iter().flat_map(enum_names).collect(),
    }
}

#[derive(Clone, Debug, Default)]
pub struct ParamDecl {
    pub name: String,
    pub ty: String,
    pub annotations: Vec<Annotation>,
    pub line: u32,
}

#[derive(Clone, Debug, Default)]
pub struct MethodDecl {
    pub name: String,
    pub line: u32,
    pub annotations: Vec<Annotation>,
    pub return_type: String,
    pub params: Vec<ParamDecl>,
    pub doc: Option<String>,
    pub deprecated: bool,
}

#[derive(Clone, Debug, Default)]
pub struct FieldDecl {
    pub name: String,
    pub ty: String,
    pub annotations: Vec<Annotation>,
    pub line: u32,
    pub is_static: bool,
    pub is_final: bool,
    /// A string literal initializer (`static final String X = "...";`).
    pub const_value: Option<String>,
    /// A simple literal initializer (`10`, `true`, `"x"`, `ENUM_VALUE`).
    pub initial_value: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct TypeDecl {
    pub name: String,
    pub kind: String,
    pub line: u32,
    pub annotations: Vec<Annotation>,
    pub fields: Vec<FieldDecl>,
    pub methods: Vec<MethodDecl>,
    pub enum_constants: Vec<String>,
    pub doc: Option<String>,
    pub package: String,
    pub file: String,
    /// Generic parameters (`T`, `K`, `V`, ...) for DTO type substitution.
    pub type_params: Vec<String>,
    /// Superclass type expression (`Base<T>`); used to merge inherited DTO fields.
    pub extends: Option<String>,
}

impl TypeDecl {
    pub fn consts(&self) -> HashMap<String, String> {
        let mut m = HashMap::new();
        for f in &self.fields {
            if f.is_static && let Some(v) = &f.const_value {
                m.insert(f.name.clone(), v.clone());
            }
        }
        m
    }

    pub fn has_annotation(&self, name: &str) -> bool {
        self.annotations.iter().any(|a| a.name == name)
    }

    pub fn annotation(&self, name: &str) -> Option<&Annotation> {
        self.annotations.iter().find(|a| a.name == name)
    }
}

#[derive(Clone, Debug, Default)]
pub struct ParsedFile {
    pub package: String,
    pub imports: Vec<String>,
    pub types: Vec<TypeDecl>,
}

pub fn join_type(tokens: &[Token]) -> String {
    let mut s = String::new();
    for t in tokens {
        match &t.tok {
            Tok::Ident(x) => s.push_str(x),
            Tok::Other(x) => s.push_str(x),
            Tok::Punct(',') => s.push_str(", "),
            Tok::Punct(c) => s.push(*c),
            Tok::Str(x) => {
                s.push('"');
                s.push_str(x);
                s.push('"');
            }
            Tok::Doc(_) => {}
        }
    }
    s.trim().to_string()
}

fn is_modifier(s: &str) -> bool {
    matches!(
        s,
        "public"
            | "private"
            | "protected"
            | "static"
            | "final"
            | "abstract"
            | "synchronized"
            | "native"
            | "default"
            | "strictfp"
            | "transient"
            | "volatile"
            | "sealed"
            | "non-sealed"
    )
}

pub fn doc_summary(doc: &str) -> String {
    for raw in doc.lines() {
        let line = raw.trim().trim_start_matches('*').trim();
        if line.is_empty() || line.starts_with('@') {
            continue;
        }
        return line.trim_end_matches(['.', '。']).to_string();
    }
    String::new()
}

struct P<'a> {
    t: &'a [Token],
    i: usize,
}

impl<'a> P<'a> {
    fn peek(&self) -> Option<&Token> {
        self.t.get(self.i)
    }
    fn next(&mut self) -> Option<Token> {
        let t = self.t.get(self.i).cloned();
        if t.is_some() {
            self.i += 1;
        }
        t
    }
    fn is_punct(&self, c: char) -> bool {
        matches!(self.peek(), Some(Token { tok: Tok::Punct(x), .. }) if *x == c)
    }
    fn is_ident(&self, s: &str) -> bool {
        matches!(self.peek(), Some(Token { tok: Tok::Ident(x), .. }) if x == s)
    }
    fn take_ident(&mut self) -> Option<String> {
        if let Some(Token { tok: Tok::Ident(s), .. }) = self.peek().cloned() {
            self.next();
            Some(s)
        } else {
            None
        }
    }
    /// Consumes the opening `open` at the cursor and returns the tokens up to
    /// (not including) its matching `close`.
    fn take_balanced(&mut self, open: char, close: char) -> Vec<Token> {
        let mut out = Vec::new();
        let mut depth = 0i32;
        while let Some(tok) = self.next() {
            match tok.tok {
                Tok::Punct(c) if c == open => {
                    depth += 1;
                    if depth > 1 {
                        out.push(tok);
                    }
                }
                Tok::Punct(c) if c == close => {
                    depth -= 1;
                    if depth <= 0 {
                        break;
                    }
                    out.push(tok);
                }
                _ => out.push(tok),
            }
        }
        out
    }
    fn skip_braces(&mut self) {
        let _ = self.take_balanced('{', '}');
    }

    fn parse_annotation(&mut self) -> Annotation {
        let line = self.peek().map(|t| t.line).unwrap_or(0);
        self.next(); // '@'
        let mut name = String::new();
        if let Some(Token { tok: Tok::Ident(s), .. }) = self.peek().cloned() {
            name = s;
            self.next();
        }
        while self.is_punct('.') {
            self.next();
            if let Some(Token { tok: Tok::Ident(s), .. }) = self.peek().cloned() {
                name = s;
                self.next();
            } else {
                break;
            }
        }
        let mut args = Vec::new();
        if self.is_punct('(') {
            let inner = self.take_balanced('(', ')');
            args = parse_annotation_args(&inner);
        }
        Annotation { name, args, line }
    }

    fn parse_type(&mut self, kind: &str, anns: Vec<Annotation>, doc: Option<String>, line: u32, package: &str, out: &mut Vec<TypeDecl>) {
        self.next(); // keyword
        let Some(name) = self.take_ident() else { return };
        let mut decl = TypeDecl {
            name,
            kind: kind.to_string(),
            line,
            annotations: anns,
            package: package.to_string(),
            doc,
            ..Default::default()
        };
        // type parameters
        if self.is_punct('<') {
            let inner = self.take_balanced('<', '>');
            let mut depth = 0i32;
            let mut expect_name = true;
            for t in inner {
                match t.tok {
                    Tok::Ident(s) if depth == 0 && expect_name => {
                        decl.type_params.push(s);
                        expect_name = false;
                    }
                    Tok::Punct(',') if depth == 0 => expect_name = true,
                    Tok::Punct('<') => depth += 1,
                    Tok::Punct('>') => depth -= 1,
                    _ => {}
                }
            }
        }
        // record components
        if kind == "record" && self.is_punct('(') {
            let inner = self.take_balanced('(', ')');
            for seg in split_top(&inner, ',') {
                if let Some(pd) = parse_param_seg(&seg) {
                    decl.fields.push(FieldDecl {
                        name: pd.name,
                        ty: pd.ty,
                        annotations: pd.annotations,
                        line: pd.line,
                        ..Default::default()
                    });
                }
            }
        }
        // extends / implements / permits: keep the superclass, skip the rest to the body
        let mut header: Vec<Token> = Vec::new();
        loop {
            match self.peek() {
                Some(Token { tok: Tok::Punct('{'), .. }) => {
                    self.next();
                    break;
                }
                Some(Token { tok: Tok::Punct(';'), .. }) => {
                    self.next();
                    return;
                }
                None => return,
                Some(_) => {
                    if let Some(t) = self.next() {
                        header.push(t);
                    }
                }
            }
        }
        if let Some(pos) = header
            .iter()
            .position(|t| matches!(&t.tok, Tok::Ident(s) if s == "extends"))
        {
            let rest = &header[pos + 1..];
            let mut depth = 0i32;
            let mut end = rest.len();
            for (i, t) in rest.iter().enumerate() {
                match &t.tok {
                    Tok::Punct('<') => depth += 1,
                    Tok::Punct('>') => depth -= 1,
                    Tok::Ident(s) if depth == 0 && (s == "implements" || s == "permits") => {
                        end = i;
                        break;
                    }
                    _ => {}
                }
            }
            let text = tokens_to_type(&rest[..end]);
            if !text.is_empty() {
                decl.extends = Some(text);
            }
        }
        if kind == "enum" {
            let mut in_const = true;
            loop {
                let Some(tok) = self.peek().cloned() else { break };
                match tok.tok {
                    Tok::Punct('}') => {
                        self.next();
                        break;
                    }
                    Tok::Punct(';') => {
                        self.next();
                        in_const = false;
                    }
                    Tok::Doc(_) | Tok::Punct(',') => {
                        self.next();
                    }
                    Tok::Punct('@') if in_const => {
                        let _ = self.parse_annotation();
                    }
                    Tok::Ident(s) if in_const => {
                        decl.enum_constants.push(s);
                        self.next();
                        if self.is_punct('(') {
                            let _ = self.take_balanced('(', ')');
                        }
                        if self.is_punct('{') {
                            self.skip_braces();
                        }
                    }
                    _ if in_const => {
                        self.next();
                    }
                    _ => {
                        // members after the enum constants: no need for them
                        let mut depth = 1i32;
                        while depth > 0 {
                            match self.next() {
                                Some(Token { tok: Tok::Punct('{'), .. }) => depth += 1,
                                Some(Token { tok: Tok::Punct('}'), .. }) => depth -= 1,
                                Some(_) => {}
                                None => break,
                            }
                        }
                        break;
                    }
                }
            }
            out.push(decl);
            return;
        }
        self.parse_members(&mut decl, package, out);
        out.push(decl);
    }

    fn parse_members(&mut self, decl: &mut TypeDecl, package: &str, out: &mut Vec<TypeDecl>) {
        loop {
            let mut anns: Vec<Annotation> = Vec::new();
            let mut doc: Option<String> = None;
            let mut is_static = false;
            let mut is_final = false;
            loop {
                let Some(tok) = self.peek().cloned() else { return };
                match tok.tok {
                    Tok::Doc(d) => {
                        doc = Some(d);
                        self.next();
                    }
                    Tok::Punct('@') => {
                        if matches!(self.t.get(self.i + 1), Some(Token { tok: Tok::Ident(s), .. }) if s == "interface") {
                            break;
                        }
                        anns.push(self.parse_annotation());
                    }
                    Tok::Ident(s) if is_modifier(&s) => {
                        if s == "static" {
                            is_static = true;
                        }
                        if s == "final" {
                            is_final = true;
                        }
                        self.next();
                    }
                    _ => break,
                }
            }
            let Some(tok) = self.peek().cloned() else { return };
            match tok.tok {
                Tok::Punct('}') => {
                    self.next();
                    return;
                }
                Tok::Punct(';') => {
                    self.next();
                    continue;
                }
                Tok::Punct('{') => {
                    self.skip_braces();
                    continue;
                }
                Tok::Ident(k) if matches!(k.as_str(), "class" | "interface" | "enum" | "record") => {
                    let line = tok.line;
                    let nested_name = k.clone();
                    // nested type declarations share the package
                    self.parse_type(&nested_name, anns, doc, line, package, out);
                    continue;
                }
                _ => {}
            }

            // gather the member header up to '(' / '=' / ';' / '{'
            let mut header: Vec<Token> = Vec::new();
            let mut term: Option<char> = None;
            loop {
                let Some(t) = self.peek().cloned() else { break };
                match t.tok {
                    Tok::Punct(c @ ('(' | '=' | ';' | '{')) => {
                        term = Some(c);
                        break;
                    }
                    _ => {
                        header.push(t);
                        self.next();
                    }
                }
            }
            match term {
                Some('(') => {
                    let param_tokens = self.take_balanced('(', ')');
                    let params = parse_params(&param_tokens);
                    let name = header
                        .iter()
                        .rev()
                        .find_map(|t| match &t.tok {
                            Tok::Ident(s) => Some(s.clone()),
                            _ => None,
                        })
                        .unwrap_or_default();
                    let ret = if let Some(pos) = header.iter().rposition(|t| matches!(&t.tok, Tok::Ident(s) if *s == name)) {
                        join_type(&header[..pos])
                    } else {
                        String::new()
                    };
                    // skip `throws ...` and the body
                    loop {
                        let Some(t) = self.peek().cloned() else { break };
                        match t.tok {
                            Tok::Punct('{') => {
                                self.skip_braces();
                                break;
                            }
                            Tok::Punct(';') => {
                                self.next();
                                break;
                            }
                            _ => {
                                self.next();
                            }
                        }
                    }
                    decl.methods.push(MethodDecl {
                        name,
                        line: tok.line,
                        annotations: anns,
                        return_type: ret,
                        params,
                        doc: doc.map(|d| doc_summary(&d)),
                        deprecated: false,
                    });
                }
                Some('=') => {
                    self.next();
                    let (name, ty) = split_field_header(&header);
                    let mut init: Vec<Token> = Vec::new();
                    let mut depth = 0i32;
                    loop {
                        let Some(t) = self.peek().cloned() else { break };
                        match t.tok {
                            Tok::Punct('(') | Tok::Punct('{') | Tok::Punct('[') => {
                                depth += 1;
                                init.push(t);
                                self.next();
                            }
                            Tok::Punct(')') | Tok::Punct('}') | Tok::Punct(']') => {
                                depth -= 1;
                                init.push(t);
                                self.next();
                            }
                            Tok::Punct(';') if depth <= 0 => {
                                self.next();
                                break;
                            }
                            _ => {
                                init.push(t);
                                self.next();
                            }
                        }
                    }
                    let const_value = if is_static && is_final && init.len() == 1 {
                        match &init[0].tok {
                            Tok::Str(s) => Some(s.clone()),
                            _ => None,
                        }
                    } else {
                        None
                    };
                    decl.fields.push(FieldDecl {
                        name,
                        ty,
                        annotations: anns,
                        line: tok.line,
                        is_static,
                        is_final,
                        const_value,
                        initial_value: literal_initial(&init),
                    });
                }
                Some(';') => {
                    self.next();
                    let (name, ty) = split_field_header(&header);
                    if !name.is_empty() {
                        decl.fields.push(FieldDecl {
                            name,
                            ty,
                            annotations: anns,
                            line: tok.line,
                            is_static,
                            is_final,
                            const_value: None,
                            initial_value: None,
                        });
                    }
                }
                Some('{') => {
                    self.skip_braces();
                }
                _ => break,
            }
        }
    }
}

fn split_field_header(header: &[Token]) -> (String, String) {
    let Some(pos) = header.iter().rposition(|t| matches!(&t.tok, Tok::Ident(_))) else {
        return (String::new(), String::new());
    };
    let name = match &header[pos].tok {
        Tok::Ident(s) => s.clone(),
        _ => String::new(),
    };
    let ty = join_type(&header[..pos]);
    (name, ty)
}

fn parse_params(tokens: &[Token]) -> Vec<ParamDecl> {
    split_top(tokens, ',')
        .into_iter()
        .filter_map(|seg| parse_param_seg(&seg))
        .collect()
}

fn parse_param_seg(seg: &[Token]) -> Option<ParamDecl> {
    let mut p = P { t: seg, i: 0 };
    let mut anns: Vec<Annotation> = Vec::new();
    loop {
        let Some(tok) = p.peek().cloned() else { break };
        match tok.tok {
            Tok::Doc(_) => {
                p.next();
            }
            Tok::Punct('@') => anns.push(p.parse_annotation()),
            Tok::Ident(s) if s == "final" => {
                p.next();
            }
            _ => break,
        }
    }
    let rest = &seg[p.i..];
    let pos = rest.iter().rposition(|t| matches!(&t.tok, Tok::Ident(_)))?;
    let name = match &rest[pos].tok {
        Tok::Ident(s) => s.clone(),
        _ => return None,
    };
    let mut ty = join_type(&rest[..pos]);
    if ty.ends_with("...") {
        ty.truncate(ty.len() - 3);
        ty.push_str("[]");
    }
    let line = seg.last().map(|t| t.line).unwrap_or(0);
    Some(ParamDecl { name, ty, annotations: anns, line })
}

fn parse_annotation_args(tokens: &[Token]) -> Vec<(String, ArgVal)> {
    split_top(tokens, ',')
        .into_iter()
        .filter(|s| !s.is_empty())
        .map(|seg| {
            let eq = find_top(&seg, '=');
            match eq {
                Some(pos) if pos > 0 => {
                    let key = match &seg[pos - 1].tok {
                        Tok::Ident(k) => k.clone(),
                        _ => "value".to_string(),
                    };
                    let key_start = pos - 1;
                    // `foo = value` — the key is the ident right before '='
                    let value_tokens = &seg[pos + 1..];
                    let _ = key_start;
                    (key, parse_value(value_tokens))
                }
                _ => ("value".to_string(), parse_value(&seg)),
            }
        })
        .collect()
}

fn parse_value(seg: &[Token]) -> ArgVal {
    let seg: Vec<&Token> = seg.iter().filter(|t| !matches!(t.tok, Tok::Doc(_))).collect();
    if seg.is_empty() {
        return ArgVal::Str(String::new());
    }
    if seg.len() >= 2 && matches!(seg[0].tok, Tok::Punct('{')) && matches!(seg[seg.len() - 1].tok, Tok::Punct('}')) {
        let inner: Vec<Token> = seg[1..seg.len() - 1].iter().map(|t| (*t).clone()).collect();
        return ArgVal::Array(split_top(&inner, ',').into_iter().map(|s| parse_value(&s)).collect());
    }
    if seg.len() == 1 {
        return match &seg[0].tok {
            Tok::Str(s) => ArgVal::Str(s.clone()),
            Tok::Ident(s) => ArgVal::Ident(s.clone()),
            Tok::Other(s) => ArgVal::Other(s.clone()),
            Tok::Punct(c) => ArgVal::Other(c.to_string()),
            Tok::Doc(d) => ArgVal::Str(d.clone()),
        };
    }
    // `RequestMethod.GET` or an expression: keep the joined text
    let text = join_type(&seg.into_iter().cloned().collect::<Vec<_>>());
    ArgVal::Other(text)
}

fn find_top(tokens: &[Token], want: char) -> Option<usize> {
    let mut depth = 0i32;
    for (i, t) in tokens.iter().enumerate() {
        match &t.tok {
            Tok::Punct(c) if *c == '<' || *c == '(' || *c == '{' || *c == '[' => depth += 1,
            Tok::Punct(c) if *c == '>' || *c == ')' || *c == '}' || *c == ']' => depth -= 1,
            Tok::Punct(c) if *c == want && depth == 0 => return Some(i),
            _ => {}
        }
    }
    None
}

fn literal_initial(tokens: &[Token]) -> Option<String> {
    let only = |t: &Token| match &t.tok {
        Tok::Str(s) => Some(s.clone()),
        Tok::Ident(s) | Tok::Other(s) => Some(s.rsplit('.').next()?.to_string()),
        _ => None,
    };
    match tokens {
        [t] => only(t),
        [Token { tok: Tok::Punct('-'), .. }, t] => only(t).map(|n| format!("-{n}")),
        _ => None,
    }
}

fn tokens_to_type(tokens: &[Token]) -> String {
    let mut s = String::new();
    for t in tokens {
        match &t.tok {
            Tok::Ident(x) | Tok::Other(x) => s.push_str(x),
            Tok::Str(x) => s.push_str(x),
            Tok::Punct(c) => s.push(*c),
            Tok::Doc(_) => {}
        }
    }
    s.trim().to_string()
}

fn split_top(tokens: &[Token], sep: char) -> Vec<Vec<Token>> {
    let mut out = Vec::new();
    let mut cur = Vec::new();
    let mut depth = 0i32;
    for t in tokens {
        match &t.tok {
            Tok::Punct(c) if *c == '<' || *c == '(' || *c == '{' || *c == '[' => {
                depth += 1;
                cur.push(t.clone());
            }
            Tok::Punct(c) if *c == '>' || *c == ')' || *c == '}' || *c == ']' => {
                depth -= 1;
                cur.push(t.clone());
            }
            Tok::Punct(c) if *c == sep && depth == 0 => {
                out.push(std::mem::take(&mut cur));
            }
            _ => cur.push(t.clone()),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

pub fn parse_file(src: &str) -> ParsedFile {
    let toks = lex(src);
    let mut p = P { t: &toks, i: 0 };
    let mut file = ParsedFile::default();
    let mut anns: Vec<Annotation> = Vec::new();
    let mut doc: Option<String> = None;
    loop {
        let Some(tok) = p.peek().cloned() else { break };
        match tok.tok {
            Tok::Doc(d) => {
                doc = Some(d);
                p.next();
            }
            Tok::Ident(s) if s == "package" => {
                p.next();
                let mut name = String::new();
                while let Some(t) = p.next() {
                    match t.tok {
                        Tok::Punct(';') => break,
                        Tok::Ident(x) => name.push_str(&x),
                        Tok::Punct('.') => name.push('.'),
                        _ => {}
                    }
                }
                file.package = name;
            }
            Tok::Ident(s) if s == "import" => {
                p.next();
                let mut name = String::new();
                while let Some(t) = p.next() {
                    match t.tok {
                        Tok::Punct(';') => break,
                        Tok::Ident(x) => name.push_str(&x),
                        Tok::Punct('.') => name.push('.'),
                        Tok::Punct('*') => name.push('*'),
                        _ => {}
                    }
                }
                file.imports.push(name);
            }
            Tok::Punct('@') => {
                if matches!(p.t.get(p.i + 1), Some(Token { tok: Tok::Ident(s), .. }) if s == "interface") {
                    p.next(); // '@'
                    p.next(); // 'interface'
                    let kind = "interface".to_string();
                    let pkg = file.package.clone();
                    p.parse_type(&kind, std::mem::take(&mut anns), doc.take(), tok.line, &pkg, &mut file.types);
                } else {
                    anns.push(p.parse_annotation());
                }
            }
            Tok::Ident(s) if is_modifier(&s) => {
                p.next();
            }
            Tok::Ident(s) if matches!(s.as_str(), "class" | "interface" | "enum" | "record") => {
                let pkg = file.package.clone();
                p.parse_type(&s, std::mem::take(&mut anns), doc.take(), tok.line, &pkg, &mut file.types);
            }
            Tok::Punct(';') => {
                p.next();
                anns.clear();
                doc = None;
            }
            _ => {
                p.next();
            }
        }
    }
    file
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_controller_with_annotations_and_params() {
        let src = r#"
package com.example.web;

import java.util.List;

@RestController
@RequestMapping("/api/user")
public class UserController {
    private static final String BASE = "/v1";

    /** List users. */
    @GetMapping({BASE + "/list", "/all"})
    public List<UserDto> list(@RequestParam(value = "page", defaultValue = "1") int page,
                              @RequestParam(required = false) String name) {
        return null;
    }

    @PostMapping("/save")
    public void save(@RequestBody @Valid UserDto body) {}
}
"#;
        let f = parse_file(src);
        assert_eq!(f.package, "com.example.web");
        assert_eq!(f.types.len(), 1);
        let t = &f.types[0];
        assert_eq!(t.name, "UserController");
        assert!(t.has_annotation("RestController"));
        assert_eq!(t.consts().get("BASE").map(String::as_str), Some("/v1"));
        assert_eq!(t.methods.len(), 2);
        let m = &t.methods[0];
        assert_eq!(m.name, "list");
        assert_eq!(m.params.len(), 2);
        assert_eq!(m.params[0].name, "page");
        assert_eq!(m.params[0].ty, "int");
    }
}
