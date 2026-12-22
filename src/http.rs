//! Sending requests: `host::fetch` first, optionally curl as a fallback
//! (plain HTTP to non-loopback hosts is not covered by `net:ask`).

use openidea_plugin::{HttpRequest, ProcessOutput, host};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultipartFilePart {
    pub field: String,
    pub name: String,
    #[serde(default)]
    pub content_type: String,
    pub data_base64: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultipartPayload {
    /// `(form field name, value)` pairs.
    #[serde(default)]
    pub fields: Vec<(String, String)>,
    #[serde(default)]
    pub files: Vec<MultipartFilePart>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendRequest {
    #[serde(default)]
    pub method: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub multipart: Option<MultipartPayload>,
    #[serde(default)]
    pub timeout_ms: Option<u32>,
    /// `auto` (fetch, curl on failure) | `fetch` | `curl`
    #[serde(default)]
    pub transport: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SendResponse {
    pub status: u16,
    pub time_ms: u64,
    pub size: usize,
    pub headers: Vec<(String, String)>,
    pub body: String,
    pub truncated: bool,
    pub transport: String,
    /// curl phase breakdown (ms), for the "why is this slow" question.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dns_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connect_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tls_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ttfb_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub curl_total_ms: Option<u64>,
}

fn fetch(req: &SendRequest, body: Option<&[u8]>, extra_content_type: Option<&str>) -> Result<SendResponse, String> {
    let mut headers = req.headers.clone();
    if let Some(ct) = extra_content_type {
        headers.retain(|(k, _)| !k.eq_ignore_ascii_case("content-type"));
        headers.push(("Content-Type".to_string(), ct.to_string()));
    }
    let mut hr = HttpRequest {
        method: req.method.to_uppercase(),
        url: req.url.clone(),
        headers,
        body: body.map(|b| b.to_vec()),
        timeout_ms: req.timeout_ms,
    };
    if body.is_some() {
        let has_ct = hr.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type"));
        if !has_ct {
            hr.headers.push(("Content-Type".to_string(), "application/json".to_string()));
        }
    }
    let start = Instant::now();
    let resp = host::fetch(&hr).map_err(|e| e.to_string())?;
    let elapsed = start.elapsed().as_millis() as u64;
    Ok(SendResponse {
        status: resp.status,
        time_ms: elapsed,
        size: resp.body.len(),
        headers: resp.headers,
        body: String::from_utf8_lossy(&resp.body).into_owned(),
        truncated: false,
        transport: "fetch".to_string(),
        dns_ms: None,
        connect_ms: None,
        tls_ms: None,
        ttfb_ms: None,
        curl_total_ms: None,
    })
}

/// Whether the resolved `curl` understands `--compressed`:
/// 0 = not tried yet, 1 = supported, 2 = unsupported (retry without it).
static CURL_COMPRESSED: AtomicU8 = AtomicU8::new(0);

/// Windows' built-in curl is sometimes linked without a compression library
/// (e.g. 8.0.1 with only Schannel), so `--compressed` makes it exit with code 2
/// before sending anything. Detect that specific refusal to retry without it.
fn compressed_option_unsupported(out: &ProcessOutput) -> bool {
    out.status == Some(2) && out.stderr.to_ascii_lowercase().contains("--compressed")
}

fn curl_args(
    req: &SendRequest,
    body: Option<&[u8]>,
    extra_content_type: Option<&str>,
    body_path: &str,
    request_path: &str,
    head_path: &str,
    timeout_secs: u64,
    compressed: bool,
) -> Vec<String> {
    let mut args: Vec<String> = vec!["-sS".into()];
    if compressed {
        // Ask for gzip/deflate; big JSON APIs are often ~10× smaller on the wire.
        args.push("--compressed".into());
    }
    args.extend([
        "--max-time".to_string(),
        timeout_secs.to_string(),
        "-o".to_string(),
        body_path.to_string(),
        "-D".to_string(),
        head_path.to_string(),
        "-w".to_string(),
        "%{http_code} %{time_total} %{time_namelookup} %{time_connect} %{time_appconnect} %{time_starttransfer}".to_string(),
        "-X".to_string(),
        req.method.to_uppercase(),
    ]);
    // Closed loopback ports on Windows make curl/.NET/native connect() retry
    // for ~2 s; a 0.2 s connect timeout matches Java's instant refusal much
    // more closely (a local listener accepts in well under 0.2 s).
    if let Some(connect_timeout) = curl_connect_timeout(&req.url) {
        args.push("--connect-timeout".into());
        args.push(connect_timeout.into());
    }
    let mut curl_headers = req.headers.clone();
    if let Some(ct) = extra_content_type {
        curl_headers.retain(|(k, _)| !k.eq_ignore_ascii_case("content-type"));
        curl_headers.push(("Content-Type".to_string(), ct.to_string()));
    }
    for (k, v) in &curl_headers {
        args.push("-H".into());
        args.push(format!("{k}: {v}"));
    }
    if body.is_some() {
        args.push("--data-binary".into());
        args.push(format!("@{request_path}"));
    }
    args.push(req.url.clone());
    args
}

fn curl(req: &SendRequest, body: Option<&[u8]>, extra_content_type: Option<&str>) -> Result<SendResponse, String> {
    let dir = host::fs::plugin_dir().map_err(|e| e.to_string())?;
    let body_path = format!("{dir}/apifire-body.tmp");
    let request_path = format!("{dir}/apifire-request.tmp");
    let head_path = format!("{dir}/apifire-head.tmp");
    let timeout_secs = (u64::from(req.timeout_ms.unwrap_or(30_000)).max(1_000) + 999) / 1000;
    if let Some(bytes) = body {
        // Binary-safe request bodies (multipart, files) can't go through the
        // UTF-8 stdin path, so always stage them in a temp file.
        host::fs::write_bytes(&request_path, bytes).map_err(|e| e.to_string())?;
    }
    let mut compressed = CURL_COMPRESSED.load(Ordering::Relaxed) != 2;
    loop {
        let args = curl_args(
            req,
            body,
            extra_content_type,
            &body_path,
            &request_path,
            &head_path,
            timeout_secs,
            compressed,
        );
        let start = Instant::now();
        let out = host::run_process("curl", &args, None).map_err(|e| e.to_string())?;
        if compressed {
            if compressed_option_unsupported(&out) {
                CURL_COMPRESSED.store(2, Ordering::Relaxed);
                compressed = false;
                continue;
            }
            if out.status == Some(0) {
                CURL_COMPRESSED.store(1, Ordering::Relaxed);
            }
        }
        let elapsed = start.elapsed().as_millis() as u64;
        if out.status != Some(0) {
            return Err(format!("curl exited with {:?}: {}", out.status, out.stderr.trim()));
        }
        let parts: Vec<&str> = out.stdout.split_whitespace().collect();
        let status: u16 = parts
            .first()
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| format!("cannot read curl status from {:?}", out.stdout))?;
        let ms = |i: usize| parts.get(i).and_then(|s| s.parse::<f64>().ok()).map(|s| (s * 1000.0).round() as u64);
        let body_bytes = host::fs::read_bytes(&body_path).unwrap_or_default();
        let head_text = host::fs::read_file(&head_path).unwrap_or_default();
        let headers = parse_last_header_block(&head_text);
        return Ok(SendResponse {
            status,
            time_ms: elapsed,
            size: body_bytes.len(),
            headers,
            body: String::from_utf8_lossy(&body_bytes).into_owned(),
            truncated: false,
            transport: "curl".to_string(),
            dns_ms: ms(2),
            connect_ms: ms(3),
            tls_ms: ms(4),
            ttfb_ms: ms(5),
            curl_total_ms: ms(1),
        });
    }
}

/// View messages are capped by OpenIDEA (8 MiB per message). Keep a margin for
/// JSON escaping and headers; the full byte count stays in `size`.
pub const MAX_VIEW_BODY_BYTES: usize = 2 * 1024 * 1024;

/// Truncates `body` to what can safely cross the web-view message boundary and
/// marks the response as truncated. `size` keeps the original response byte count.
pub fn for_view(mut resp: SendResponse) -> SendResponse {
    if resp.body.len() > MAX_VIEW_BODY_BYTES {
        let mut cut = MAX_VIEW_BODY_BYTES;
        while cut > 0 && !resp.body.is_char_boundary(cut) {
            cut -= 1;
        }
        resp.body.truncate(cut);
        resp.truncated = true;
    }
    resp
}

fn parse_last_header_block(text: &str) -> Vec<(String, String)> {
    let mut block: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        if line.to_ascii_uppercase().starts_with("HTTP/") {
            block.clear();
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            block.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    block
}

fn header_escape(s: &str) -> String {
    s.chars()
        .map(|c| if matches!(c, '"' | '\\' | '\r' | '\n') { '_' } else { c })
        .collect()
}

/// Standard base64 (as produced by FileReader.readAsDataURL), ignoring
/// whitespace. Padding is optional at the end.
fn decode_base64(text: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits = 0u32;
    for b in text.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'=' {
            break;
        }
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return Err("文件内容不是有效的 base64".to_string()),
        } as u32;
        buf = (buf << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    Ok(out)
}

fn build_multipart(mp: &MultipartPayload) -> Result<(Vec<u8>, String), String> {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let boundary = format!("----ApiFireBoundary{nonce:x}");
    let mut out = Vec::new();
    for (name, value) in &mp.fields {
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        out.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"\r\n\r\n",
                header_escape(name)
            )
            .as_bytes(),
        );
        out.extend_from_slice(value.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    for f in &mp.files {
        if f.field.trim().is_empty() || f.name.trim().is_empty() {
            continue;
        }
        let data = decode_base64(&f.data_base64)?;
        let ct = if f.content_type.trim().is_empty() {
            "application/octet-stream"
        } else {
            f.content_type.as_str()
        };
        out.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"; filename=\"{}\"\r\nContent-Type: {}\r\n\r\n",
                header_escape(f.field.trim()),
                header_escape(f.name.trim()),
                header_escape(ct)
            )
            .as_bytes(),
        );
        out.extend_from_slice(&data);
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    Ok((out, format!("multipart/form-data; boundary={boundary}")))
}

/// Bytes actually sent plus a Content-Type that must be added unless the
/// caller already provided one.
fn prepared_body(req: &SendRequest) -> Result<(Option<Vec<u8>>, Option<String>), String> {
    if let Some(mp) = &req.multipart {
        let (bytes, content_type) = build_multipart(mp)?;
        return Ok((Some(bytes), Some(content_type)));
    }
    Ok((req.body.as_ref().map(|b| b.as_bytes().to_vec()), None))
}

pub fn send(req: &SendRequest) -> Result<SendResponse, String> {
    let transport = req.transport.as_deref().unwrap_or("auto");
    if req.url.trim().is_empty() {
        return Err("URL 为空".to_string());
    }
    let (prepared, extra_content_type) = prepared_body(req)?;
    let body = prepared.as_deref();
    let target = parse_target(&req.url);
    if transport == "curl" {
        return curl(req, body, extra_content_type.as_deref())
            .map_err(|ce| format!("curl 发送失败：{}", explain_curl(&ce, target.as_ref())));
    }
    if transport == "fetch" {
        return fetch(req, body, extra_content_type.as_deref())
            .map_err(|e| explain_fetch(&e, target.as_ref()));
    }
    // auto: always try fetch first, including loopback. Curl is only the
    // fallback when fetch is not granted or the IDE's own socket is blocked
    // by local security policy (see below).
    match fetch(req, body, extra_content_type.as_deref()) {
        Ok(r) => Ok(r),
        Err(e) => {
            // A denied/missing host grant and a socket blocked by local
            // security policy (WSAEACCES 10013, often a firewall rule for
            // openidea.exe) are the cases where curl, a separate process,
            // can still succeed. Other network errors would only make curl
            // wait on the same dead endpoint again.
            if !is_denied(&e) && !is_socket_blocked(&e) {
                return Err(explain_fetch(&e, target.as_ref()));
            }
            match curl(req, body, extra_content_type.as_deref()) {
                Ok(r) => Ok(r),
                Err(ce) => {
                    let host = target.as_ref().map(|t| t.host.as_str()).unwrap_or("该主机");
                    let mut lines = vec![if is_socket_blocked(&e) {
                        format!(
                            "fetch 被本机网络策略拦截（WSAEACCES 10013）：openidea.exe 的套接字访问被拒绝，常见于终端安全软件（如 ZtsmEnt / 无边界安全系统防护）或 Windows 防火墙拦截 IDE 出站连接。已改用 curl（独立进程）发送；把 openidea.exe 加入放行/信任规则后 fetch 可直接使用。"
                        )
                    } else {
                        format!(
                            "fetch 未获主机授权（{host} 不在插件已声明/已批准的主机列表里）。面板消息属于无人值守调用，IDE 不会弹 net:ask 授权框；localhost / 127.0.0.1 可在 设置 › 插件 › ApiFire 勾选对应 net: 主机权限后走 fetch，其他主机用 curl 兜底（需要 process:curl）。"
                        )
                    }];
                    lines.push(format!("curl 兜底失败：{}", explain_curl(&ce, target.as_ref())));
                    if let Some(t) = &target
                        && !t.loopback
                        && !t.https
                    {
                        lines.push("提示：非本机明文 HTTP 主机走 curl 需要 process:curl 权限；也可以把 net.http:<host> 加进插件清单改用 fetch。".to_string());
                    }
                    Err(lines.join("\n"))
                }
            }
        }
    }
}

#[derive(Clone, Debug)]
struct Target {
    host: String,
    port: u16,
    https: bool,
    loopback: bool,
}

fn parse_target(url: &str) -> Option<Target> {
    let (scheme, rest) = match url.split_once("://") {
        Some((s, r)) => (s.to_ascii_lowercase(), r),
        None => ("http".to_string(), url),
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    let https = scheme == "https";
    let default_port = if https { 443 } else { 80 };
    let (host, port) = if let Some(inner) = authority.strip_prefix('[') {
        let (h, tail) = inner.split_once(']').unwrap_or((inner, ""));
        let port = tail.strip_prefix(':').and_then(|p| p.parse().ok()).unwrap_or(default_port);
        (h.to_string(), port)
    } else if let Some((h, p)) = authority.rsplit_once(':')
        && let Ok(port) = p.parse::<u16>()
    {
        (h.to_string(), port)
    } else {
        (authority.to_string(), default_port)
    };
    if host.is_empty() {
        return None;
    }
    let lower = host.to_ascii_lowercase();
    let loopback = lower == "localhost" || lower == "::1" || lower.starts_with("127.");
    Some(Target { host, port, https, loopback })
}

/// Connect timeout for curl: 0.2 s on loopback so a closed port fails fast.
fn curl_connect_timeout(url: &str) -> Option<&'static str> {
    parse_target(url).is_some_and(|t| t.loopback).then_some("0.2")
}

fn is_denied(message: &str) -> bool {
    message.contains("permission denied") || message.contains("not granted")
}

/// Windows WSAEACCES (10013): the socket call was forbidden by access
/// permissions, typically a firewall or endpoint-security rule on the IDE.
fn is_socket_blocked(message: &str) -> bool {
    message.contains("10013") || message.contains("forbidden by its access permissions")
}

fn where_target(target: Option<&Target>) -> String {
    match target {
        Some(t) => format!("{}:{}", t.host, t.port),
        None => "目标地址".to_string(),
    }
}

fn explain_fetch(message: &str, target: Option<&Target>) -> String {
    if is_denied(message) {
        let host = target.map(|t| t.host.as_str()).unwrap_or("该主机");
        return format!(
            "{message}\n面板消息属于无人值守调用，net:ask 不会弹授权框。localhost / 127.0.0.1 可在 设置 › 插件 › ApiFire 勾选对应 net: 主机权限；其他主机请在清单声明 net:<host>（明文 HTTP 为 net.http:<host>），或改用 curl 发送。"
        );
    }
    let lower = message.to_ascii_lowercase();
    let at = where_target(target);
    if is_socket_blocked(message) || message.contains("访问套接字") {
        return format!(
            "fetch 无法连接 {at}：本机网络策略/安全软件阻止了 openidea.exe 的套接字访问（WSAEACCES 10013，例如 ZtsmEnt / 无边界安全系统防护或防火墙）。把 openidea.exe 加入放行规则，或改用 curl 发送。原始信息：{message}"
        );
    }
    if lower.contains("connection refused") || lower.contains("10061") || message.contains("积极拒绝") {
        return format!("fetch 无法连接 {at}（连接被拒绝，服务可能未启动或端口不对）：{message}");
    }
    if lower.contains("tcp connect error") {
        return format!("fetch 无法连接 {at}（连接失败）：{message}");
    }
    if lower.contains("dns error") || lower.contains("failed to lookup") {
        return format!("fetch 无法解析主机 {at}：{message}");
    }
    if lower.contains("timed out") || lower.contains("timeout") {
        return format!("fetch 请求超时（{at}）：{message}");
    }
    format!("fetch 发送失败：{message}")
}

fn curl_exit_code(message: &str) -> Option<i32> {
    let rest = message.split("exited with").nth(1)?.trim_start();
    let inside = rest.strip_prefix("Some(")?;
    inside.split(')').next()?.trim().parse().ok()
}

fn explain_curl(message: &str, target: Option<&Target>) -> String {
    if is_denied(message) {
        return format!("{message}\n到 设置 › 插件 里给 ApiFire 勾选 process:curl（curl 发送）后重试。");
    }
    let at = where_target(target);
    match curl_exit_code(message) {
        Some(7) => format!("无法连接 {at}（连接被拒绝，通常是服务没有启动或端口不对）。原始信息：{message}"),
        Some(6) => format!("无法解析主机名（{at}）。原始信息：{message}"),
        Some(28) if message.contains("Connection timed out") => format!(
            "无法连接 {at}（在连接阶段超时，通常是服务没有启动或端口不对）。原始信息：{message}"
        ),
        Some(28) => format!("请求超时（{at}）。原始信息：{message}"),
        Some(3) => format!("URL 格式错误：{message}"),
        Some(code @ (35 | 51 | 53 | 54 | 58 | 59 | 60 | 66 | 77 | 90)) => {
            format!("TLS/证书握手失败（curl exit {code}）：{message}")
        }
        _ => message.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_the_last_redirect_header_block() {
        let text = "HTTP/1.1 302 Found\r\nLocation: /x\r\n\r\nHTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n";
        let h = parse_last_header_block(text);
        assert_eq!(h, vec![("Content-Type".to_string(), "application/json".to_string())]);
    }

    #[test]
    fn parses_the_target_host_and_port() {
        let t = parse_target("http://localhost:8080/api/x?y=1").unwrap();
        assert_eq!(t.host, "localhost");
        assert_eq!(t.port, 8080);
        assert!(t.loopback && !t.https);
        let t = parse_target("https://example.com/a").unwrap();
        assert_eq!((t.host.as_str(), t.port), ("example.com", 443));
        assert!(t.https && !t.loopback);
        let t = parse_target("http://[::1]:9000/").unwrap();
        assert_eq!((t.host.as_str(), t.port), ("::1", 9000));
        assert!(t.loopback);
        assert!(parse_target("http://user:pw@127.0.0.1:1/x").unwrap().loopback);
    }

    #[test]
    fn explains_curl_connection_refused() {
        let target = parse_target("http://localhost:8080/x");
        let msg = "curl exited with Some(7): curl: (7) Failed to connect to localhost port 8080: Could not connect to server";
        let out = explain_curl(msg, target.as_ref());
        assert!(out.contains("无法连接 localhost:8080"), "{out}");
        assert!(out.contains("服务没有启动"), "{out}");
        assert!(explain_curl("permission denied: process:curl is not granted", None).contains("process:curl"));
        let f = explain_fetch("permission denied: net:localhost is not granted", target.as_ref());
        assert!(f.contains("主机") && f.contains("不会弹授权框"), "{f}");
    }

    #[test]
    fn auto_mode_uses_fetch_first_even_for_loopback() {
        use openidea_plugin::HttpResponse;
        use openidea_plugin::mock::MockHost;

        let mock = MockHost::install().with_capabilities(&["net:localhost", "process:curl"]);
        mock.on_fetch(|r| {
            Ok(HttpResponse {
                status: 200,
                headers: vec![("Content-Type".into(), "application/json".into())],
                body: format!("fetch:{}", r.url).into_bytes(),
            })
        });
        let req = SendRequest {
            method: "GET".into(),
            url: "http://localhost:8080/api/ping".into(),
            transport: Some("auto".into()),
            ..Default::default()
        };
        let resp = send(&req).unwrap();
        assert_eq!(resp.transport, "fetch");
        assert_eq!(resp.body, "fetch:http://localhost:8080/api/ping");
        assert!(mock.process_runs().is_empty(), "curl must not run when fetch succeeds");
    }

    #[test]
    fn recognizes_firewall_blocked_sockets() {
        let t = parse_target("https://nslink-uat.sany.com.cn:443/gateway/x");
        let msg = "error sending request: client error (Connect): tcp connect error: 以一种访问权限不允许的方式做了一个访问套接字的尝试。 (os error 10013)";
        assert!(is_socket_blocked(msg));
        let out = explain_fetch(msg, t.as_ref());
        assert!(out.contains("10013") && out.contains("防火墙"), "{out}");
        assert!(!is_socket_blocked("tcp connect error: os error 10061"));
    }

    #[test]
    fn builds_multipart_with_fields_and_files() {
        let payload = MultipartPayload {
            fields: vec![("company".to_string(), "acme".to_string())],
            files: vec![MultipartFilePart {
                field: "file".to_string(),
                name: "a.txt".to_string(),
                content_type: "text/plain".to_string(),
                data_base64: "aGVsbG8=".to_string(),
            }],
        };
        let (bytes, content_type) = build_multipart(&payload).unwrap();
        assert!(content_type.starts_with("multipart/form-data; boundary="));
        let body = String::from_utf8_lossy(&bytes);
        assert!(body.contains("name=\"company\""));
        assert!(body.contains("filename=\"a.txt\""));
        assert!(body.contains("hello"));
        assert_eq!(decode_base64("aGVsbG8=").unwrap(), b"hello");
    }

    #[test]
    fn large_bodies_are_truncated_for_the_view() {
        let mut body = "a".repeat(MAX_VIEW_BODY_BYTES + 10);
        body.push('中');
        let resp = SendResponse {
            status: 200,
            size: body.len(),
            body,
            ..Default::default()
        };
        let full_size = resp.size;
        let out = for_view(resp);
        assert!(out.truncated);
        assert_eq!(out.size, full_size);
        assert!(out.body.len() <= MAX_VIEW_BODY_BYTES);
        assert!(out.body.ends_with('a'));
        assert!(std::str::from_utf8(out.body.as_bytes()).is_ok());
    }

    #[test]
    fn loopback_gets_a_short_curl_connect_timeout() {
        assert_eq!(curl_connect_timeout("http://localhost:8080/x"), Some("0.2"));
        assert_eq!(curl_connect_timeout("http://127.0.0.1:9/"), Some("0.2"));
        assert_eq!(curl_connect_timeout("http://[::1]:9/"), Some("0.2"));
        assert_eq!(curl_connect_timeout("https://example.com/"), None);
        let t = parse_target("http://localhost:8080");
        let out = explain_curl(
            "curl exited with Some(28): curl: (28) Connection timed out after 203 milliseconds",
            t.as_ref(),
        );
        assert!(out.contains("无法连接 localhost:8080") && out.contains("服务没有启动"), "{out}");
    }

    #[test]
    fn recognizes_curl_without_compressed_support() {
        let legacy = ProcessOutput {
            status: Some(2),
            stdout: String::new(),
            stderr: "curl: option --compressed: the installed libcurl version doesn't support this\ncurl: try 'curl --help' for more information".into(),
        };
        assert!(compressed_option_unsupported(&legacy));
        assert!(!compressed_option_unsupported(&ProcessOutput {
            status: Some(2),
            stderr: "curl: (2) something else".into(),
            ..Default::default()
        }));
        assert!(!compressed_option_unsupported(&ProcessOutput {
            status: Some(7),
            stderr: "curl: option --compressed".into(),
            ..Default::default()
        }));
    }

    #[test]
    fn retries_without_compressed_when_curl_lacks_it() {
        use openidea_plugin::mock::MockHost;
        use std::cell::RefCell;
        use std::rc::Rc;

        let mock = MockHost::install().with_capabilities(&["process:curl"]);
        let seen = Rc::new(RefCell::new(Vec::<Vec<String>>::new()));
        let seen_by_curl = seen.clone();
        mock.on_process("curl", move |args, _| {
            seen_by_curl.borrow_mut().push(args.to_vec());
            if args.iter().any(|a| a == "--compressed") {
                Ok(ProcessOutput {
                    status: Some(2),
                    stdout: String::new(),
                    stderr: "curl: option --compressed: the installed libcurl version doesn't support this\ncurl: try 'curl --help' for more information".into(),
                })
            } else {
                Ok(ProcessOutput {
                    status: Some(0),
                    stdout: "200 0.084 0.001 0.002 0.030 0.040".into(),
                    stderr: String::new(),
                })
            }
        });
        CURL_COMPRESSED.store(0, Ordering::Relaxed);
        let req = SendRequest {
            method: "GET".into(),
            url: "http://127.0.0.1:8080/x".into(),
            ..Default::default()
        };
        let resp = curl(&req, None, None).expect("retry without --compressed should succeed");
        assert_eq!(resp.status, 200);
        assert_eq!(resp.transport, "curl");
        {
            let runs = seen.borrow();
            assert_eq!(runs.len(), 2, "{runs:?}");
            assert!(runs[0].iter().any(|a| a == "--compressed"));
            assert!(!runs[1].iter().any(|a| a == "--compressed"));
        }
        // The refusal is remembered: later requests skip the unsupported flag.
        curl(&req, None, None).unwrap();
        {
            let runs = seen.borrow();
            assert_eq!(runs.len(), 3, "{runs:?}");
            assert!(!runs[2].iter().any(|a| a == "--compressed"));
        }
        CURL_COMPRESSED.store(0, Ordering::Relaxed);
    }
}
