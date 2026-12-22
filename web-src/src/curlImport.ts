/**
 * Parser for the shell command produced by Chromium / Edge DevTools
 * "Copy as cURL (bash)". It uses POSIX shell tokenisation, then extracts the
 * parts ApiFire's request editor can replay: method, URL/query, headers,
 * cookies and JSON / urlencoded / multipart bodies.
 *
 * Kept dependency-free so the same module can be exercised with Node.
 */

export interface CurlField {
  name: string;
  value: string;
}

export interface CurlFileHint {
  name: string;
  value: string;
  hint: string;
}

export type CurlBodyKind = "none" | "json" | "text" | "form" | "multipart";

export interface ParsedCurl {
  method: string;
  /** Full URL including the original query string (no fragment). */
  url: string;
  /** URL without query/fragment: goes into the URL box, query rows fill the query. */
  baseUrl: string;
  query: CurlField[];
  headers: CurlField[];
  cookies: CurlField[];
  bodyKind: CurlBodyKind;
  bodyText: string;
  bodyContentType: string;
  form: CurlField[];
  files: CurlFileHint[];
  warnings: string[];
}

const LONG_ARG_OPTIONS = new Set([
  "url", "request", "header", "cookie", "data", "data-raw", "data-binary", "data-ascii",
  "data-urlencode", "json", "form", "form-string", "user", "oauth2-bearer", "user-agent",
  "referer", "output", "upload-file", "connect-timeout", "max-time", "proxy", "proxy-user",
  "cacert", "capath", "cert", "key", "resolve", "connect-to", "retry", "retry-delay",
  "retry-max-time", "limit-rate", "max-redirs", "dump-header", "write-out", "config",
  "cookie-jar", "interface", "local-port", "dns-servers", "tls-max", "ciphers", "range",
  "continue-at", "max-filesize", "keepalive-time", "expect100-timeout", "speed-limit",
  "speed-time", "time-cond", "proto", "proto-redir", "unix-socket", "abstract-unix-socket",
  "variable", "expand-url", "aws-sigv4", "hsts", "alt-svc", "mail-from", "mail-rcpt",
]);

const SHORT_ARG_FLAGS = new Set([
  "X", "H", "b", "d", "u", "F", "e", "A", "E", "U", "x", "o", "m", "w", "T", "K", "D", "c", "C", "r", "Y", "y", "z", "P", "Q", "t",
]);

function decodeAnsiC(s: string, start: number): { text: string; next: number } {
  let out = "";
  let i = start;
  const simple: Record<string, string> = {
    n: "\n", r: "\r", t: "\t", "\\": "\\", "'": "'", '"': '"', a: "\x07", b: "\b",
    e: "\x1b", E: "\x1b", f: "\f", v: "\v", "?": "?",
  };
  while (i < s.length && s[i] !== "'") {
    if (s[i] !== "\\") {
      out += s[i++];
      continue;
    }
    i++;
    if (i >= s.length) break;
    const esc = s[i++];
    if (Object.prototype.hasOwnProperty.call(simple, esc)) {
      out += simple[esc];
    } else if (esc === "x") {
      let hex = "";
      while (hex.length < 2 && i < s.length && /[0-9a-fA-F]/.test(s[i])) hex += s[i++];
      out += hex ? String.fromCharCode(parseInt(hex, 16)) : "x";
    } else if (esc === "u" || esc === "U") {
      const want = esc === "u" ? 4 : 8;
      let hex = "";
      while (hex.length < want && i < s.length && /[0-9a-fA-F]/.test(s[i])) hex += s[i++];
      if (hex.length === want) {
        const cp = parseInt(hex, 16);
        out += cp <= 0x10ffff ? String.fromCodePoint(cp) : "\\" + esc + hex;
      } else {
        out += "\\" + esc + hex;
      }
    } else if (/[0-7]/.test(esc)) {
      let oct = esc;
      while (oct.length < 3 && i < s.length && /[0-7]/.test(s[i])) oct += s[i++];
      out += String.fromCharCode(parseInt(oct, 8) & 0xff);
    } else {
      out += "\\" + esc;
    }
  }
  return { text: out, next: i };
}

/** POSIX-ish shell word splitting: single/double quotes, $'...' and backslash. */
export function tokenizeShell(input: string): string[] {
  const s = input.replace(/^\uFEFF/, "");
  const tokens: string[] = [];
  let cur = "";
  let started = false;
  let i = 0;
  while (i < s.length) {
    const ch = s[i];
    if (ch === "\\") {
      const next = s[i + 1];
      if (next === "\n") {
        i += 2;
        continue;
      }
      if (next === "\r" && s[i + 2] === "\n") {
        i += 3;
        continue;
      }
      if (next !== undefined) {
        cur += next;
        started = true;
        i += 2;
        continue;
      }
      i++;
      continue;
    }
    if (ch === " " || ch === "\t" || ch === "\r" || ch === "\n") {
      if (started) {
        tokens.push(cur);
        cur = "";
        started = false;
      }
      i++;
      continue;
    }
    if (ch === "'") {
      started = true;
      i++;
      const begin = i;
      while (i < s.length && s[i] !== "'") i++;
      if (i >= s.length) throw new Error("cURL 文本中的单引号未闭合");
      cur += s.slice(begin, i);
      i++;
      continue;
    }
    if (ch === "$" && s[i + 1] === "'") {
      started = true;
      const decoded = decodeAnsiC(s, i + 2);
      if (decoded.next >= s.length && s[decoded.next] !== "'") throw new Error("cURL 文本中的 $'...' 引号未闭合");
      cur += decoded.text;
      i = decoded.next + 1;
      continue;
    }
    if (ch === '"') {
      started = true;
      i++;
      let closed = false;
      while (i < s.length) {
        const c = s[i];
        if (c === '"') {
          closed = true;
          i++;
          break;
        }
        if (c === "\\") {
          const next = s[i + 1];
          if (next === undefined) {
            i++;
            break;
          }
          if (next === "\n") {
            i += 2;
            continue;
          }
          if (next === "\r" && s[i + 2] === "\n") {
            i += 3;
            continue;
          }
          if (next === '"' || next === "\\" || next === "$" || next === "`") {
            cur += next;
            i += 2;
            continue;
          }
          cur += "\\" + next;
          i += 2;
          continue;
        }
        cur += c;
        i++;
      }
      if (!closed) throw new Error("cURL 文本中的双引号未闭合");
      continue;
    }
    cur += ch;
    started = true;
    i++;
  }
  if (started) tokens.push(cur);
  return tokens;
}

function decodePart(s: string): string {
  const spaced = s.replace(/\+/g, " ");
  try {
    return decodeURIComponent(spaced);
  } catch {
    return spaced;
  }
}

function parsePairs(text: string, separator: "&" | ";"): CurlField[] {
  const out: CurlField[] = [];
  for (const part of text.split(separator)) {
    const piece = part.trim();
    if (!piece) continue;
    const eq = piece.indexOf("=");
    const rawName = eq < 0 ? piece : piece.slice(0, eq);
    const rawValue = eq < 0 ? "" : piece.slice(eq + 1);
    const name = separator === "&" ? decodePart(rawName.trim()) : rawName.trim();
    const value = separator === "&" ? decodePart(rawValue) : rawValue.trim();
    if (name !== "") out.push({ name, value });
  }
  return out;
}

function cookiePairs(blob: string): CurlField[] {
  const out: CurlField[] = [];
  for (const part of blob.split(";")) {
    const piece = part.trim();
    if (!piece) continue;
    const eq = piece.indexOf("=");
    if (eq < 0) out.push({ name: piece, value: "" });
    else out.push({ name: piece.slice(0, eq).trim(), value: piece.slice(eq + 1).trim() });
  }
  return out;
}

function looksLikeJson(text: string): boolean {
  const t = text.trim();
  if (!(t.startsWith("{") || t.startsWith("["))) return false;
  try {
    JSON.parse(t);
    return true;
  } catch {
    return false;
  }
}

function base64Ascii(text: string): string {
  return btoa(text);
}

export function parseCurl(input: string): ParsedCurl {
  const text = input.replace(/^\uFEFF/, "").trim();
  if (!text) throw new Error("请先粘贴 cURL 文本");
  const tokens = tokenizeShell(text);
  if (!tokens.length) throw new Error("请先粘贴 cURL 文本");
  const exe = (tokens[0].split(/[\\/]/).pop() ?? "").toLowerCase();
  if (exe === "curl" || exe === "curl.exe") tokens.shift();
  if (!tokens.length) throw new Error("cURL 文本中缺少参数");

  const urls: string[] = [];
  const headers: CurlField[] = [];
  const cookieBlobs: string[] = [];
  const dataArgs: { value: string; literal: boolean; flag: string }[] = [];
  const formArgs: { value: string; literal: boolean }[] = [];
  const warnings: string[] = [];
  let method = "";
  let getFlag = false;
  let headFlag = false;
  let jsonFlag = false;

  const hasHeader = (name: string) => headers.some((h) => h.name.toLowerCase() === name.toLowerCase());
  const pushHeader = (name: string, value: string) => {
    const n = name.trim();
    if (!n) return;
    if (n.toLowerCase() === "cookie") {
      cookieBlobs.push(value);
      return;
    }
    headers.push({ name: n, value: value.trim() });
  };
  const addHeaderLine = (raw: string) => {
    const idx = raw.indexOf(":");
    if (idx <= 0) {
      warnings.push(`无法解析请求头：${raw.slice(0, 60)}`);
      return;
    }
    pushHeader(raw.slice(0, idx), raw.slice(idx + 1).trim());
  };
  const addBasicAuth = (value: string) => {
    if (hasHeader("authorization")) return;
    try {
      pushHeader("Authorization", "Basic " + base64Ascii(value));
    } catch {
      warnings.push("无法编码 -u/--user 凭据（仅支持 Latin-1 字符）");
    }
  };

  for (let i = 0; i < tokens.length; i++) {
    const tok = tokens[i];
    if (tok === "--") {
      for (let j = i + 1; j < tokens.length; j++) if (!tokens[j].startsWith("-")) urls.push(tokens[j]);
      break;
    }
    if (!tok.startsWith("-") || tok === "-") {
      urls.push(tok);
      continue;
    }
    if (tok.startsWith("--")) {
      let name = tok;
      let value: string | undefined;
      const eq = tok.indexOf("=");
      if (eq > 1) {
        name = tok.slice(0, eq);
        value = tok.slice(eq + 1);
      }
      const shortName = name.slice(2);
      if (LONG_ARG_OPTIONS.has(shortName) && value === undefined) {
        if (i + 1 >= tokens.length) throw new Error(`cURL 选项 ${name} 缺少参数`);
        value = tokens[++i];
      }
      switch (name) {
        case "--url":
          urls.push(value ?? "");
          break;
        case "--request":
          method = (value ?? "").trim().toUpperCase();
          break;
        case "--header":
          addHeaderLine(value ?? "");
          break;
        case "--cookie":
          cookieBlobs.push(value ?? "");
          break;
        case "--data":
        case "--data-ascii":
        case "--data-binary":
          dataArgs.push({ value: value ?? "", literal: false, flag: name });
          break;
        case "--data-raw":
          dataArgs.push({ value: value ?? "", literal: true, flag: name });
          break;
        case "--data-urlencode":
          dataArgs.push({ value: value ?? "", literal: true, flag: name });
          warnings.push("--data-urlencode 按原始文本填入，请检查 Body 编码");
          break;
        case "--json":
          jsonFlag = true;
          dataArgs.push({ value: value ?? "", literal: true, flag: name });
          break;
        case "--form":
        case "--form-string":
          formArgs.push({ value: value ?? "", literal: name === "--form-string" });
          break;
        case "--user":
          addBasicAuth(value ?? "");
          break;
        case "--oauth2-bearer":
          if (!hasHeader("authorization")) pushHeader("Authorization", "Bearer " + (value ?? ""));
          break;
        case "--user-agent":
          if (!hasHeader("user-agent")) pushHeader("User-Agent", value ?? "");
          break;
        case "--referer":
          if (!hasHeader("referer")) pushHeader("Referer", value ?? "");
          break;
        case "--get":
          getFlag = true;
          break;
        case "--head":
          headFlag = true;
          break;
        case "--upload-file":
          warnings.push(`不支持自动读取 --upload-file 的本地文件：${value ?? ""}`);
          break;
        default:
          break;
      }
      continue;
    }

    // Short option, possibly with its argument attached (-XPOST, -H'...').
    const flag = tok[1];
    const attached = tok.slice(2);
    let value = "";
    if (SHORT_ARG_FLAGS.has(flag)) {
      if (attached !== "") value = attached;
      else {
        if (i + 1 >= tokens.length) throw new Error(`cURL 选项 -${flag} 缺少参数`);
        value = tokens[++i];
      }
    }
    switch (flag) {
      case "X":
        method = value.trim().toUpperCase();
        break;
      case "H":
        addHeaderLine(value);
        break;
      case "b":
        cookieBlobs.push(value);
        break;
      case "d":
        dataArgs.push({ value, literal: false, flag: "-d" });
        break;
      case "F":
        formArgs.push({ value, literal: false });
        break;
      case "G":
        getFlag = true;
        break;
      case "I":
        headFlag = true;
        break;
      case "u":
        addBasicAuth(value);
        break;
      case "A":
        if (!hasHeader("user-agent")) pushHeader("User-Agent", value);
        break;
      case "e":
        if (!hasHeader("referer")) pushHeader("Referer", value);
        break;
      case "T":
        warnings.push(`不支持自动读取 -T 上传的本地文件：${value}`);
        break;
      default:
        // -sS, -k, -L, -i, -v, -m/--max-time, -o/--output, -x/--proxy, ...
        break;
    }
  }

  let url = urls[0]?.trim() ?? "";
  if (!url) throw new Error("没有在 cURL 文本中找到 URL");
  const hashAt = url.indexOf("#");
  if (hashAt >= 0) url = url.slice(0, hashAt);

  if (jsonFlag) {
    if (!hasHeader("content-type")) pushHeader("Content-Type", "application/json");
    if (!hasHeader("accept")) pushHeader("Accept", "application/json");
  }

  const dataPieces: string[] = [];
  for (const part of dataArgs) {
    if (!part.literal && part.value.startsWith("@")) {
      warnings.push(`未读取 ${part.flag} 引用的本地文件：${part.value.slice(1)}`);
      continue;
    }
    dataPieces.push(part.value);
  }
  let data = dataPieces.join("&");
  if (getFlag && data) {
    url += (url.includes("?") ? "&" : "?") + data;
    data = "";
  }

  const form: CurlField[] = [];
  const files: CurlFileHint[] = [];
  for (const part of formArgs) {
    const eq = part.value.indexOf("=");
    if (eq <= 0) {
      warnings.push(`无法解析表单字段：${part.value.slice(0, 60)}`);
      continue;
    }
    const name = part.value.slice(0, eq);
    let raw = part.value.slice(eq + 1);
    if (!part.literal && (raw.startsWith("@") || raw.startsWith("<"))) {
      const path = raw.slice(1).split(";")[0];
      const filename = path.split(/[\\/]/).pop() || path;
      files.push({ name, value: filename, hint: path });
    } else {
      if (!part.literal) raw = raw.replace(/;type=[^;]*/i, "");
      form.push({ name, value: raw });
    }
  }
  if (files.length) {
    warnings.push(
      "cURL 不包含上传文件内容，multipart 文件字段需在 Body 里重新选择：" +
        files.map((f) => `${f.name}（${f.hint}）`).join("、"),
    );
  }

  const ctField = [...headers].reverse().find((h) => h.name.toLowerCase() === "content-type")?.value ?? "";
  const mime = ctField.split(";")[0].trim().toLowerCase();
  let bodyKind: CurlBodyKind = "none";
  let bodyText = "";
  let bodyContentType = ctField || "application/json";
  let formRows: CurlField[] = [];

  if (formArgs.length > 0 || mime === "multipart/form-data") {
    bodyKind = "multipart";
    bodyContentType = "multipart/form-data";
    formRows = form;
    // The editor builds its own multipart body and boundary.
    for (let i = headers.length - 1; i >= 0; i--) {
      if (headers[i].name.toLowerCase() === "content-type") headers.splice(i, 1);
    }
  } else if (data.length > 0) {
    if (mime === "application/x-www-form-urlencoded") {
      const rows = parsePairs(data, "&");
      if (rows.length) {
        bodyKind = "form";
        formRows = rows;
        bodyContentType = ctField || "application/x-www-form-urlencoded";
      } else {
        bodyKind = "text";
        bodyText = data;
        bodyContentType = ctField || "text/plain";
      }
    } else if (mime === "application/json" || mime.endsWith("+json") || (!mime && looksLikeJson(data))) {
      bodyKind = "json";
      bodyText = data;
      bodyContentType = ctField || "application/json";
    } else {
      bodyKind = "text";
      bodyText = data;
      bodyContentType = ctField || "text/plain";
    }
  }

  // Content-Length is recomputed from the replayed body; never copy it.
  for (let i = headers.length - 1; i >= 0; i--) {
    if (headers[i].name.toLowerCase() === "content-length") headers.splice(i, 1);
  }

  const cookies = cookieBlobs.flatMap(cookiePairs);

  let baseUrl = url;
  let rawQuery = "";
  const qAt = url.indexOf("?");
  if (qAt >= 0) {
    baseUrl = url.slice(0, qAt);
    rawQuery = url.slice(qAt + 1);
  }
  const query = parsePairs(rawQuery, "&");

  const finalMethod = method || (headFlag ? "HEAD" : (dataArgs.length > 0 || formArgs.length > 0) && !getFlag ? "POST" : "GET");

  return {
    method: finalMethod,
    url,
    baseUrl,
    query,
    headers,
    cookies,
    bodyKind,
    bodyText,
    bodyContentType,
    form: formRows,
    files,
    warnings: Array.from(new Set(warnings)),
  };
}
