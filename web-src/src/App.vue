<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, reactive, ref, watch } from "vue";
import { parseCurl } from "./curlImport";

interface KV { name: string; value: string }
interface Env {
  id: string; name: string; baseUrl: string;
  headers: KV[]; variables: KV[]; origin: string; overridden: boolean;
}
interface Param {
  name: string; location: string; javaType: string; kind: string;
  required: boolean; defaultValue?: string; description: string; line: number;
}
interface BodySchema {
  jsonType: string; rawType: string; fields: Param[]; example: unknown; missing?: boolean;
}
interface Endpoint {
  id: string; module: string; package: string; className: string; classFile: string;
  classLine: number; classSummary: string; methodName: string; httpMethods: string[];
  paths: string[]; summary: string; methodLine: number; deprecated: boolean;
  params: Param[]; body?: BodySchema; produces: string[]; consumes: string[];
}
interface Row {
  enabled: boolean; name: string; value: string; kind: string; required: boolean; description: string;
  file?: File; dataBase64?: string; fileSize?: number;
}
interface Resp {
  status: number; timeMs: number; size: number; headers: string[][]; body: string;
  transport: string; requestId?: string; truncated?: boolean;
  dnsMs?: number; connectMs?: number; tlsMs?: number; ttfbMs?: number; curlTotalMs?: number;
}

interface FolderNode {
  key: string;
  label: string;
  kind: "module" | "pkg" | "class";
  summary: string;
  children: FolderNode[];
  endpoints: Endpoint[];
}
type TreeRow =
  | { kind: "folder"; key: string; depth: number; node: FolderNode; open: boolean }
  | { kind: "endpoint"; key: string; depth: number; ep: Endpoint };

const bridge = (window as unknown as { openidea?: { postMessage(t: string): void; onMessage(fn: (t: string) => void): void } }).openidea;
function post(msg: unknown) { bridge?.postMessage(JSON.stringify(msg)); }

const endpoints = ref<Endpoint[]>([]);
const count = ref(0);
const status = ref("");
const filter = ref("");
const selectedId = ref<string | null>(null);
/** The request editor is always shown; with no endpoint selected it is a blank external request. */
const draftOpen = ref(true);
const envs = ref<Env[]>([]);
const globalEnvs = ref<Env[]>([]);
const projectVariables = ref<KV[]>([]);
const projectVarsText = ref("");
const projectVarsDirty = ref(false);
const activeEnvId = ref("");
const showEnv = ref(false);
const projectRoot = ref("");
const projectLabel = computed(() => {
  const parts = projectRoot.value.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? "";
});

type ReqTab = "Header" | "Query" | "Path" | "Body" | "Cookie" | "Response";
const reqTabs: ReqTab[] = ["Header", "Query", "Path", "Body", "Cookie", "Response"];
const activeReqTab = ref<ReqTab>("Query");
const respTab = ref<"Body" | "Headers">("Body");
const sending = ref(false);
const sendingElapsed = ref(0);
let sendingTimer: number | undefined;
let sendingStartedAt = 0;
const resp = ref<Resp | null>(null);
const sendError = ref("");
const pageError = ref("");

const draft = reactive({
  endpointId: "",
  method: "GET",
  pathTemplate: "",
  url: "",
  customUrl: true,
  path: [] as Row[],
  query: [] as Row[],
  header: [] as Row[],
  cookie: [] as Row[],
  form: [] as Row[],
  files: [] as Row[],
  bodyKind: "none" as "json" | "text" | "form" | "multipart" | "none",
  bodyText: "",
  bodyContentType: "application/json",
});

const showPlusMenu = ref(false);
const showCurlImport = ref(false);
const curlImportText = ref("");
const curlImportError = ref("");
const curlImportRef = ref<HTMLTextAreaElement | null>(null);

watch(() => draft.bodyKind, (kind) => {
  if (kind === "json") draft.bodyContentType = "application/json";
  else if (kind === "text" && draft.bodyContentType === "application/json") draft.bodyContentType = "text/plain";
  else if (kind === "form") draft.bodyContentType = "application/x-www-form-urlencoded";
  else if (kind === "multipart") draft.bodyContentType = "multipart/form-data";
});

/** Unique per view instance: view messages are broadcast to every window. */
const clientId = Math.random().toString(36).slice(2, 10);
let seq = 0;
const pending = new Map<string, "send">();
const typeOptions = ["string", "integer", "number", "boolean", "object", "array"];

function envOriginText(e: Env): string {
  if (e.origin === "auto") return "自动本地";
  if (e.origin === "project") return "项目独有";
  if (e.origin === "override") return "项目覆盖";
  return "全局继承";
}

function envOptionLabel(e: Env): string {
  const tag = e.origin === "auto" ? "自动" : e.origin === "project" ? "项目" : e.origin === "override" ? "覆盖" : "全局";
  return `${e.name}（${tag}）`;
}

const currentEnv = computed<Env | undefined>(() => envs.value.find((e) => e.id === activeEnvId.value));
const selected = computed<Endpoint | undefined>(() => endpoints.value.find((e) => e.id === selectedId.value));

const allMethods = ["GET", "POST", "PUT", "DELETE", "PATCH", "HEAD", "OPTIONS"];
const methodOptions = computed<string[]>(() => {
  const out = [...allMethods];
  if (selected.value) {
    for (const m of selected.value.httpMethods) if (!out.includes(m)) out.push(m);
  }
  return out;
});

/* ---------- Folder tree (module > package > class > endpoints) ---------- */

function buildTree(list: Endpoint[]): FolderNode[] {
  const roots: FolderNode[] = [];
  const getChild = (arr: FolderNode[], key: string, make: () => FolderNode) => {
    let n = arr.find((x) => x.key === key);
    if (!n) { n = make(); arr.push(n); }
    return n;
  };
  for (const ep of list) {
    const modLabel = ep.module || "（默认模块）";
    const mod = getChild(roots, "m:" + modLabel, () => ({
      key: "m:" + modLabel, label: modLabel, kind: "module", summary: "", children: [], endpoints: [],
    }));
    let parent = mod;
    const segs = ep.package ? ep.package.split(".").filter(Boolean) : [];
    let path = "";
    for (const seg of segs) {
      path += (path ? "." : "") + seg;
      const key = mod.key + "|p:" + path;
      parent = getChild(parent.children, key, () => ({
        key, label: seg, kind: "pkg", summary: "", children: [], endpoints: [],
      }));
    }
    const clsKey = parent.key + "|c:" + ep.classFile + "#" + ep.className;
    let cls = parent.children.find((c) => c.key === clsKey);
    if (!cls) {
      cls = { key: clsKey, label: ep.className, kind: "class", summary: ep.classSummary, children: [], endpoints: [] };
      parent.children.push(cls);
    }
    cls.endpoints.push(ep);
  }
  const sortNodes = (arr: FolderNode[]) => {
    arr.sort((a, b) => a.label.localeCompare(b.label));
    for (const n of arr) if (n.kind !== "class") sortNodes(n.children);
  };
  sortNodes(roots);
  return roots;
}

/**
 * Apipost/IDEA style: fold the module's leading package chain (the segments
 * every controller of the module shares, e.g. com.example.equipapp.modules)
 * into one folder; the branches below it stay separate folders.
 */
function compactModule(node: FolderNode): FolderNode {
  if (node.kind !== "module" || node.children.length !== 1) return node;
  let cur = node.children[0];
  if (cur.kind !== "pkg" || cur.endpoints.length > 0) return node;
  const key = cur.key;
  let label = cur.label;
  while (cur.children.length === 1 && cur.children[0].kind === "pkg" && cur.children[0].endpoints.length === 0) {
    cur = cur.children[0];
    label += "." + cur.label;
  }
  return {
    ...node,
    children: [{ key, label, kind: "pkg", summary: "", children: cur.children, endpoints: cur.endpoints }],
  };
}

const filtered = computed(() => {
  const q = filter.value.trim().toLowerCase();
  if (!q) return endpoints.value;
  return endpoints.value.filter((ep) => {
    const hay = [ep.paths.join(" "), ep.className, ep.package, ep.summary, ep.methodName, ep.classSummary, ep.module]
      .join(" ").toLowerCase();
    return hay.includes(q);
  });
});
const tree = computed(() => buildTree(filtered.value).map(compactModule));
const visibleCount = computed(() => (filter.value.trim() ? filtered.value.length : count.value || endpoints.value.length));

/** Explicit open/closed overrides. Default: class folders collapsed, others open. */
const panelState = reactive<Record<string, boolean>>({});
function isOpen(n: FolderNode): boolean {
  if (n.key in panelState) return panelState[n.key];
  if (filter.value.trim()) return true;
  return false;
}
function toggleFolder(n: FolderNode) {
  panelState[n.key] = !isOpen(n);
}

const treeRows = computed<TreeRow[]>(() => {
  const rows: TreeRow[] = [];
  const walk = (nodes: FolderNode[], depth: number) => {
    for (const n of nodes) {
      const open = isOpen(n);
      rows.push({ kind: "folder", key: n.key, depth, node: n, open });
      if (open) {
        walk(n.children, depth + 1);
        for (const ep of n.endpoints) rows.push({ kind: "endpoint", key: ep.id, depth: depth + 1, ep });
      }
    }
  };
  walk(tree.value, 0);
  return rows;
});

/* ---------- Splitter between tree and editor ---------- */
const splitPct = ref(38);
const mainRef = ref<HTMLElement | null>(null);
function startSplit(e: PointerEvent) {
  e.preventDefault();
  const move = (ev: PointerEvent) => {
    const el = mainRef.value;
    if (!el) return;
    const r = el.getBoundingClientRect();
    if (r.height <= 0) return;
    const pct = ((ev.clientY - r.top) / r.height) * 100;
    splitPct.value = Math.min(80, Math.max(15, pct));
  };
  const up = () => {
    window.removeEventListener("pointermove", move);
    window.removeEventListener("pointerup", up);
  };
  window.addEventListener("pointermove", move);
  window.addEventListener("pointerup", up);
}

const currentRows = computed<Row[]>(() => {
  switch (activeReqTab.value) {
    case "Header": return draft.header;
    case "Query": return draft.query;
    case "Path": return draft.path;
    case "Cookie": return draft.cookie;
    default: return [];
  }
});

function methodClass(m: string): string {
  const u = m.toUpperCase();
  return ["GET", "POST", "PUT", "DELETE", "PATCH"].includes(u) ? "m-" + u : "m-OTHER";
}
function methodLetter(m: string): string {
  const u = m.toUpperCase();
  return u === "DELETE" ? "D" : u === "OPTIONS" ? "O" : u === "HEAD" ? "H" : u.charAt(0);
}

/** Project variables win over same-named environment variables. Values may
 * reference other variables; cycles / overly deep chains stop resolving. */
function substituteWith(s: string, env: Env | undefined): string {
  const resolve = (text: string, seen: Set<string>): string =>
    text.replace(/\{\{\s*([\w.\-]+)\s*\}\}/g, (m, k: string) => {
      if (seen.has(k) || seen.size >= 8) return m;
      const v = projectVariables.value.find((x) => x.name === k) ?? env?.variables.find((x) => x.name === k);
      if (!v) return m;
      const next = new Set(seen);
      next.add(k);
      return resolve(v.value, next);
    });
  return resolve(s, new Set());
}

function substitute(s: string): string {
  return substituteWith(s, currentEnv.value);
}

/** Base URL as it will actually be sent, with project/env variables filled in. */
function envBasePreview(e: Env): string {
  return substituteWith(e.baseUrl, e);
}

function pathSubstituted(path: string): string {
  return path.replace(/\{([A-Za-z_][\w]*)\}/g, (m, name: string) => {
    const row = draft.path.find((r) => r.name === name);
    return row && row.value !== "" ? encodeURIComponent(row.value) : m;
  });
}

function buildUrl(): string {
  const env = currentEnv.value;
  const base = env ? substitute(env.baseUrl).replace(/\/+$/, "") : "";
  const path = pathSubstituted(substitute(draft.pathTemplate));
  return base + (path.startsWith("/") ? path : "/" + path);
}

function refreshUrl() {
  if (!draft.customUrl) draft.url = buildUrl();
}

function paramRow(p: Param): Row {
  return {
    enabled: true,
    name: p.name,
    value: p.defaultValue ?? "",
    kind: p.kind,
    required: p.required,
    description: p.description,
  };
}

function fileRow(p: Param): Row {
  return {
    enabled: true,
    name: p.name || "file",
    value: "",
    kind: "file",
    required: p.required,
    description: p.description,
  };
}

function isTextBody(consumes: string[], jsonType: string): boolean {
  return jsonType === "string" || consumes.some((c) => /xml|text\/|octet-stream/.test(c.toLowerCase()));
}

function buildDraft(ep: Endpoint) {
  selectedId.value = ep.id;
  draftOpen.value = false;
  draft.endpointId = ep.id;
  draft.method = ep.httpMethods[0] ?? "GET";
  draft.pathTemplate = ep.paths[0] ?? "/";
  draft.path = ep.params.filter((p) => p.location === "path").map(paramRow);
  draft.query = ep.params.filter((p) => p.location === "query").map(paramRow);
  draft.header = ep.params.filter((p) => p.location === "header").map(paramRow);
  draft.cookie = ep.params.filter((p) => p.location === "cookie").map(paramRow);
  draft.form = ep.params.filter((p) => p.location === "form").map(paramRow);
  draft.files = ep.params.filter((p) => p.location === "file").map(fileRow);

  const consumes = ep.consumes ?? [];
  const lowered = consumes.map((c) => c.toLowerCase()).join(",");
  const multipart = draft.files.length > 0 || lowered.includes("multipart/form-data");
  const form = !multipart && (draft.form.length > 0 || lowered.includes("application/x-www-form-urlencoded"));
  if (multipart) {
    draft.bodyKind = "multipart";
    draft.bodyText = "";
    draft.bodyContentType = "multipart/form-data";
  } else if (form) {
    draft.bodyKind = "form";
    draft.bodyText = "";
    draft.bodyContentType = "application/x-www-form-urlencoded";
  } else if (ep.body) {
    const text = isTextBody(consumes, ep.body.jsonType);
    draft.bodyKind = text ? "text" : "json";
    draft.bodyText = text
      ? (typeof ep.body.example === "string" ? ep.body.example : JSON.stringify(ep.body.example, null, 2))
      : JSON.stringify(ep.body.example, null, 2);
    const declared = consumes.find((c) => /xml|text\//.test(c.toLowerCase()));
    draft.bodyContentType = declared || (text ? "text/plain" : "application/json");
  } else {
    draft.bodyKind = "none";
    draft.bodyText = "";
    draft.bodyContentType = "application/json";
  }
  draft.customUrl = false;
  draft.url = buildUrl();
  resp.value = null;
  sendError.value = "";
  activeReqTab.value = multipart || form || ep.body ? "Body" : "Query";
}

function selectEndpoint(ep: Endpoint) {
  buildDraft(ep);
}

/** Expand every ancestor folder of an endpoint and scroll its row into view. */
function revealEndpoint(ep: Endpoint) {
  filter.value = "";
  const modLabel = ep.module || "（默认模块）";
  const modKey = "m:" + modLabel;
  panelState[modKey] = true;
  let parentKey = modKey;
  let pkgPath = "";
  for (const seg of ep.package.split(".").filter(Boolean)) {
    pkgPath += (pkgPath ? "." : "") + seg;
    const key = modKey + "|p:" + pkgPath;
    panelState[key] = true;
    parentKey = key;
  }
  panelState[parentKey + "|c:" + ep.classFile + "#" + ep.className] = true;
  nextTick(() => {
    document.querySelector(".ep-row.active")?.scrollIntoView({ block: "nearest" });
  });
}

/** Open a blank editor so an external URL can be pasted and sent directly. */
function newRequest() {
  selectedId.value = null;
  draftOpen.value = true;
  draft.endpointId = "";
  draft.method = "GET";
  draft.pathTemplate = "";
  draft.url = "";
  draft.customUrl = true;
  draft.path = [];
  draft.query = [];
  draft.header = [];
  draft.cookie = [];
  draft.form = [];
  draft.files = [];
  draft.bodyKind = "none";
  draft.bodyText = "";
  draft.bodyContentType = "application/json";
  resp.value = null;
  sendError.value = "";
  respTab.value = "Body";
  activeReqTab.value = "Query";
}

/* ---------- Plus menu: blank request / import browser "Copy as cURL" ---------- */
function togglePlusMenu() {
  showPlusMenu.value = !showPlusMenu.value;
}

function plusNewBlank() {
  showPlusMenu.value = false;
  newRequest();
}

function openCurlImport() {
  showPlusMenu.value = false;
  curlImportText.value = "";
  curlImportError.value = "";
  showCurlImport.value = true;
  nextTick(() => curlImportRef.value?.focus());
}

function closeCurlImport() {
  showCurlImport.value = false;
  curlImportError.value = "";
}

function importCurlText() {
  try {
    const parsed = parseCurl(curlImportText.value);
    // Start from a clean external request, then fill every recognised part.
    newRequest();
    draft.method = parsed.method;
    draft.url = parsed.baseUrl;
    draft.customUrl = true;
    draft.query = parsed.query.map((p) => ({
      enabled: true, name: p.name, value: p.value, kind: "string", required: false, description: "",
    }));
    draft.header = parsed.headers.map((h) => ({
      enabled: true, name: h.name, value: h.value, kind: "string", required: false, description: "",
    }));
    draft.cookie = parsed.cookies.map((c) => ({
      enabled: true, name: c.name, value: c.value, kind: "string", required: false, description: "",
    }));
    draft.form = parsed.form.map((f) => ({
      enabled: true, name: f.name, value: f.value, kind: "string", required: false, description: "来自 cURL 导入",
    }));
    draft.files = parsed.files.map((f) => ({
      enabled: true, name: f.name, value: f.value, kind: "file", required: false,
      description: `原文件：${f.hint}，请重新选择`,
    }));
    draft.bodyKind = parsed.bodyKind;
    draft.bodyText = parsed.bodyText;
    draft.bodyContentType = parsed.bodyContentType;
    resp.value = null;
    sendError.value = "";
    respTab.value = "Body";
    activeReqTab.value = parsed.bodyKind !== "none"
      ? "Body"
      : parsed.query.length ? "Query"
        : parsed.headers.length ? "Header"
          : parsed.cookies.length ? "Cookie" : "Query";

    const parts: string[] = [];
    if (parsed.query.length) parts.push(`${parsed.query.length} 个查询参数`);
    if (parsed.headers.length) parts.push(`${parsed.headers.length} 个请求头`);
    if (parsed.cookies.length) parts.push(`${parsed.cookies.length} 个 Cookie`);
    if (parsed.bodyKind !== "none") parts.push(`${parsed.bodyKind} Body`);
    let msg = `已从 cURL 导入 ${parsed.method} 请求` + (parts.length ? `：${parts.join("、")}` : "");
    if (parsed.warnings.length) msg += `。注意：${parsed.warnings.join("；")}`;
    status.value = msg;
    closeCurlImport();
  } catch (e) {
    curlImportError.value = e instanceof Error ? e.message : String(e);
  }
}

/** Clear the editor back to a fresh external request (new/blank request). */
function backToTree() {
  newRequest();
}

function addRow() {
  if (activeReqTab.value === "Body" || activeReqTab.value === "Response") return;
  currentRows.value.push({ enabled: true, name: "", value: "", kind: "string", required: false, description: "" });
}

function addFormRow() {
  draft.form.push({ enabled: true, name: "", value: "", kind: "string", required: false, description: "" });
}

function addFileRow() {
  draft.files.push({ enabled: true, name: "file", value: "", kind: "file", required: false, description: "" });
}

const MAX_UPLOAD_BYTES = 5 * 1024 * 1024;

async function pickUpload(row: Row, event: Event) {
  const input = event.target as HTMLInputElement;
  const file = input.files?.[0];
  if (!file) return;
  if (file.size > MAX_UPLOAD_BYTES) {
    status.value = `文件过大：${file.name}（${formatBytes(file.size)}），单个文件上限 5 MB`;
    input.value = "";
    return;
  }
  try {
    const dataUrl = await new Promise<string>((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => resolve(String(reader.result ?? ""));
      reader.onerror = () => reject(reader.error);
      reader.readAsDataURL(file);
    });
    const comma = dataUrl.indexOf(",");
    if (comma < 0) throw new Error("无法读取文件内容");
    row.file = file;
    row.fileSize = file.size;
    row.value = file.name;
    row.dataBase64 = dataUrl.slice(comma + 1);
    status.value = `已选择文件：${file.name}（${formatBytes(file.size)}）`;
  } catch (e) {
    status.value = `读取文件失败：${e instanceof Error ? e.message : String(e)}`;
    input.value = "";
  }
}

function removeRow(idx: number) {
  currentRows.value.splice(idx, 1);
}

function formatBody() {
  try {
    draft.bodyText = JSON.stringify(JSON.parse(draft.bodyText), null, 2);
  } catch {
    sendError.value = "Body 不是合法 JSON";
  }
}

/* ---------- Environments ---------- */
function switchEnv(id: string) {
  activeEnvId.value = id;
  post({ type: "switchEnv", id });
  refreshUrl();
}

type EnvScope = "project" | "global";
type EnvEditMode = "new" | "edit" | "override";

const envTab = ref<EnvScope>("project");
const editEnv = ref<Env | null>(null);
const editHeaders = ref("");
const editVars = ref("");
const editorScope = ref<EnvScope>("project");
const editorMode = ref<EnvEditMode>("new");
const editorNew = ref(true);
const editorGlobalName = ref("");
const envErr = ref("");
const envConfirm = ref<{ action: "delete" | "restore"; scope: EnvScope; id: string; name: string } | null>(null);

function openEnvManager() {
  showEnv.value = true;
  envTab.value = "project";
  editEnv.value = null;
  envErr.value = "";
  envConfirm.value = null;
  projectVarsText.value = varsToText(projectVariables.value);
  projectVarsDirty.value = false;
}

function cloneEnv(e: Env): Env {
  return JSON.parse(JSON.stringify(e)) as Env;
}
function headersToText(list: KV[]): string {
  return list.map((h) => `${h.name}: ${h.value}`).join("\n");
}
function varsToText(list: KV[]): string {
  return list.map((v) => `${v.name}=${v.value}`).join("\n");
}
function textToHeaders(text: string): KV[] {
  return text.split(/\r?\n/).map((l) => l.trim()).filter(Boolean).map((l) => {
    const i = l.indexOf(":");
    return i < 0 ? { name: l, value: "" } : { name: l.slice(0, i).trim(), value: l.slice(i + 1).trim() };
  });
}
function textToVars(text: string): KV[] {
  return text.split(/\r?\n/).map((l) => l.trim()).filter(Boolean).map((l) => {
    const i = l.indexOf("=");
    return i < 0 ? { name: l, value: "" } : { name: l.slice(0, i).trim(), value: l.slice(i + 1).trim() };
  });
}

function switchEnvTab(scope: EnvScope) {
  envTab.value = scope;
  editEnv.value = null;
  envErr.value = "";
  envConfirm.value = null;
}

function beginEnvEditor(env: Env, scope: EnvScope, mode: EnvEditMode, isNew: boolean, globalName = "") {
  envTab.value = scope;
  editEnv.value = env;
  editHeaders.value = headersToText(env.headers);
  editVars.value = varsToText(env.variables);
  editorScope.value = scope;
  editorMode.value = mode;
  editorNew.value = isNew;
  editorGlobalName.value = globalName;
  envErr.value = "";
  envConfirm.value = null;
  nextTick(() => document.querySelector(".env-editor")?.scrollIntoView({ block: "nearest" }));
}

function startNewEnv(scope: EnvScope) {
  const id = "env-" + Math.random().toString(36).slice(2, 8);
  beginEnvEditor({
    id,
    name: scope === "global" ? "新全局环境" : "新项目环境",
    baseUrl: "http://localhost:8080",
    headers: [],
    variables: [],
    origin: scope === "global" ? "" : "project",
    overridden: false,
  }, scope, "new", true);
}
function startEditProjectEnv(e: Env) {
  beginEnvEditor(cloneEnv(e), "project", "edit", false);
}
function startEditGlobalEnv(g: Env) {
  beginEnvEditor({ ...cloneEnv(g), origin: "" }, "global", "edit", false);
}
function startOverrideGlobal(g: Env) {
  beginEnvEditor({ ...cloneEnv(g), origin: "override", overridden: true }, "project", "override", true, g.name);
}
function startEditOverride(e: Env) {
  const g = globalEnvs.value.find((x) => x.id === e.id);
  beginEnvEditor(cloneEnv(e), "project", "override", false, g?.name ?? e.name);
}
function startCustomizeAuto(e: Env) {
  beginEnvEditor({ ...cloneEnv(e), origin: "project", overridden: false }, "project", "edit", true);
}
function cancelEnvEditor() {
  editEnv.value = null;
  envErr.value = "";
}

const editorTitle = computed(() => {
  if (!editEnv.value) return "";
  if (editorScope.value === "global") return editorNew.value ? "新建全局环境" : "编辑全局环境";
  if (editorMode.value === "override") return editorNew.value ? "创建项目覆盖" : "编辑项目覆盖";
  return editorNew.value ? "新建项目环境" : "编辑项目环境";
});

const editorScopeLabel = computed(() => {
  if (editorScope.value === "global") return "保存到：全局库";
  if (editorMode.value === "override") return `保存到：本项目 · 覆盖全局「${editorGlobalName.value || "环境"}」`;
  return "保存到：本项目";
});

const editorHint = computed(() => {
  if (editorScope.value === "global") {
    return "全局库供所有项目共享。修改后，没有做项目覆盖的项目会使用新值；已覆盖的项目继续使用项目里的覆盖版本。";
  }
  if (editorMode.value === "override") {
    return "覆盖是整份替换：保存后当前项目使用这份 Base URL、Header 和变量，不会修改全局环境，也不影响其他项目。可随时「恢复全局」删除这份覆盖。";
  }
  return "只保存在当前项目，对其他项目不可见。需要跨项目共用时，请在「全局库」中新建或编辑环境。";
});

function saveEnvFromEditor() {
  const e = editEnv.value;
  if (!e) return;
  const name = e.name.trim();
  const baseUrl = e.baseUrl.trim();
  if (!name) { envErr.value = "请填写环境名称"; return; }
  if (!baseUrl) { envErr.value = "请填写 Base URL"; return; }
  const env: Env = {
    ...e,
    name,
    baseUrl,
    headers: textToHeaders(editHeaders.value),
    variables: textToVars(editVars.value),
    origin: editorScope.value === "global" ? "" : editorMode.value === "override" ? "override" : "project",
    overridden: editorMode.value === "override",
  };
  post({ type: "saveEnv", scope: editorScope.value, env });
  status.value = editorScope.value === "global"
    ? `已保存全局环境：${name}`
    : editorMode.value === "override" ? `已保存项目覆盖：${name}` : `已保存项目环境：${name}`;
  editEnv.value = null;
  envErr.value = "";
}

function askEnvConfirm(action: "delete" | "restore", scope: EnvScope, env: Env) {
  envConfirm.value = { action, scope, id: env.id, name: env.name };
  if (editEnv.value?.id === env.id) editEnv.value = null;
}

const envConfirmText = computed(() => {
  const c = envConfirm.value;
  if (!c) return "";
  if (c.action === "restore") {
    return `移除本项目对「${c.name}」的覆盖，恢复使用全局版本？覆盖中修改的内容会被丢弃。`;
  }
  if (c.scope === "global") {
    return `删除全局环境「${c.name}」？所有项目都将看不到它；当前项目中已有的覆盖会保留为项目环境。`;
  }
  return `删除项目环境「${c.name}」？只影响当前项目。`;
});

function confirmEnvAction() {
  const c = envConfirm.value;
  if (!c) return;
  post({ type: "deleteEnv", scope: c.scope, id: c.id });
  status.value = c.action === "restore" ? `已恢复全局环境：${c.name}` : `已删除环境：${c.name}`;
  envConfirm.value = null;
}

const envTabHint = computed(() => (
  envTab.value === "project"
    ? "当前项目可用的全部环境：全局继承、项目覆盖、项目独有和自动本地。只有「项目覆盖 / 项目独有」保存在当前项目。"
    : "全局库中的环境供所有项目共享；项目对某个全局环境做覆盖后，优先使用项目里的覆盖版本。"
));

function saveProjectVars() {
  const vars = textToVars(projectVarsText.value);
  projectVariables.value = vars;
  projectVarsDirty.value = false;
  refreshUrl();
  post({ type: "saveProjectVars", variables: vars });
  status.value = vars.length ? `已保存项目变量（${vars.length} 项）` : "已清空项目变量";
}

/* ---------- Sending ---------- */
function enabledRows(list: Row[]): Row[] {
  return list.filter((r) => r.enabled && r.name.trim() !== "");
}

function clearSendingTimer() {
  if (sendingTimer !== undefined) {
    window.clearInterval(sendingTimer);
    sendingTimer = undefined;
  }
}

function startSendingTimer() {
  clearSendingTimer();
  sendingStartedAt = Date.now();
  sendingElapsed.value = 0;
  sendingTimer = window.setInterval(() => {
    sendingElapsed.value = Math.floor((Date.now() - sendingStartedAt) / 1000);
  }, 500);
}

function send() {
  if (!draft.url.trim()) {
    sendError.value = "请先选择接口或填写 URL";
    return;
  }
  const env = currentEnv.value;
  let url = draft.customUrl ? substitute(draft.url) : buildUrl();
  url = substitute(url);
  if (!draft.customUrl) url = pathSubstituted(url);

  const query = enabledRows(draft.query)
    .flatMap((r) => {
      const value = substitute(r.value);
      const values = r.kind === "array" ? value.split(",").map((v) => v.trim()).filter(Boolean) : [value];
      return values.map((v) => `${encodeURIComponent(r.name)}=${encodeURIComponent(v)}`);
    })
    .join("&");
  if (query) url += (url.includes("?") ? "&" : "?") + query;
  const missing = url.match(/\{\{[^{}]+\}\}/g);
  if (missing) {
    sendError.value = "URL 中有未配置的变量：" + Array.from(new Set(missing)).join("、");
    activeReqTab.value = "Response";
    return;
  }

  const headers: string[][] = [];
  for (const r of enabledRows(draft.header)) headers.push([r.name, substitute(r.value)]);
  if (env) {
    for (const h of env.headers) {
      if (!h.name.trim()) continue;
      if (!headers.some((x) => x[0].toLowerCase() === h.name.toLowerCase())) headers.push([h.name, substitute(h.value)]);
    }
  }
  const cookies = enabledRows(draft.cookie).map((r) => `${r.name}=${substitute(r.value)}`);
  if (cookies.length && !headers.some((x) => x[0].toLowerCase() === "cookie")) {
    headers.push(["Cookie", cookies.join("; ")]);
  }

  let body: string | null = null;
  let multipart: { fields: [string, string][]; files: { field: string; name: string; contentType: string; dataBase64: string }[] } | null = null;
  if (draft.bodyKind === "form") {
    const fields = enabledRows(draft.form).flatMap((r) => {
      const value = substitute(r.value);
      const values = r.kind === "array" ? value.split(",").map((v) => v.trim()).filter(Boolean) : [value];
      return values.map((v) => [r.name.trim(), v] as [string, string]);
    });
    body = fields.map(([k, v]) => `${encodeURIComponent(k)}=${encodeURIComponent(v)}`).join("&");
    if (!headers.some((x) => x[0].toLowerCase() === "content-type")) {
      headers.push(["Content-Type", "application/x-www-form-urlencoded"]);
    }
  } else if (draft.bodyKind === "multipart") {
    const fields = enabledRows(draft.form).flatMap((r) => {
      const value = substitute(r.value);
      const values = r.kind === "array" ? value.split(",").map((v) => v.trim()).filter(Boolean) : [value];
      return values.map((v) => [r.name.trim(), v] as [string, string]);
    });
    const picked = draft.files.filter((r) => r.enabled && r.name.trim() && r.dataBase64);
    const total = picked.reduce((n, r) => n + (r.fileSize ?? 0), 0);
    if (total > MAX_UPLOAD_BYTES) {
      sendError.value = `上传文件总大小 ${formatBytes(total)} 超过 5 MB，请减少文件或分次上传`;
      activeReqTab.value = "Response";
      return;
    }
    if (!fields.length && !picked.length) {
      sendError.value = "multipart 请求没有字段或文件";
      activeReqTab.value = "Response";
      return;
    }
    multipart = {
      fields,
      files: picked.map((r) => ({
        field: r.name.trim(),
        name: r.file?.name ?? r.value,
        contentType: r.file?.type || "application/octet-stream",
        dataBase64: r.dataBase64!,
      })),
    };
  } else if (draft.bodyKind !== "none" && draft.bodyText.trim() !== "") {
    body = substitute(draft.bodyText);
    if (!headers.some((x) => x[0].toLowerCase() === "content-type")) {
      headers.push(["Content-Type", draft.bodyContentType]);
    }
  }

  const requestId = clientId + "-r" + ++seq;
  pending.set(requestId, "send");
  sending.value = true;
  startSendingTimer();
  sendError.value = "";
  resp.value = null;
  respTab.value = "Body";
  activeReqTab.value = "Response";
  post({
    type: "send",
    requestId,
    request: { method: draft.method, url, headers, body, multipart, transport: "auto" },
  });
}

function copyResp() {
  if (!resp.value) return;
  post({ type: "copy", text: prettyBody() });
  status.value = "已复制响应体";
}

/** Above this size skip pretty-printing and per-token highlighting: the
 * string work + DOM spans would freeze the web view for seconds. */
const MAX_PRETTY_CHARS = 120_000;
/** Large responses are shown incrementally so opening one stays responsive. */
const RESPONSE_PREVIEW_CHARS = 100_000;
const RESPONSE_MORE_CHARS = 200_000;
const responseLimit = ref(RESPONSE_PREVIEW_CHARS);

function formatBytes(n: number): string {
  if (n >= 1024 * 1024) return (n / (1024 * 1024)).toFixed(2) + " MB";
  if (n >= 1024) return (n / 1024).toFixed(1) + " KB";
  return n + " B";
}

function sliceChars(s: string, limit: number): string {
  if (s.length <= limit) return s;
  let end = limit;
  const code = s.charCodeAt(end - 1);
  if (code >= 0xd800 && code <= 0xdbff) end--;
  return s.slice(0, end);
}

function fullBody(): string {
  return resp.value?.body ?? "";
}

function visibleBody(): string {
  return sliceChars(fullBody(), responseLimit.value);
}

function hasMoreResponse(): boolean {
  return fullBody().length > responseLimit.value;
}

function showMoreResponse() {
  responseLimit.value = Math.min(fullBody().length, responseLimit.value + RESPONSE_MORE_CHARS);
}

function usePlainResponse(): boolean {
  const r = resp.value;
  if (!r) return true;
  return r.truncated || visibleBody().length < fullBody().length || fullBody().length > MAX_PRETTY_CHARS;
}

function responseText(): string {
  return visibleBody() || "(空响应体)";
}

function prettyBody(): string {
  const r = resp.value;
  const body = fullBody();
  const visible = visibleBody();
  if (!r || r.truncated || visible.length < body.length || body.length > MAX_PRETTY_CHARS) return visible;
  try {
    return JSON.stringify(JSON.parse(body), null, 2);
  } catch {
    return body;
  }
}

function escapeHtml(s: string): string {
  return s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
}

/** Lightweight JSON tokenizer → themed spans for read-only and editable (overlay) views. */
function highlightJson(src: string): string {
  let out = "";
  let i = 0;
  const isBoundary = (pos: number) => !/[A-Za-z0-9_]/.test(src[pos] ?? "");
  while (i < src.length) {
    const ch = src[i];
    if (ch === '"') {
      let j = i + 1;
      while (j < src.length) {
        if (src[j] === "\\") j += 2;
        else if (src[j] === '"') { j++; break; }
        else j++;
      }
      let k = j;
      while (k < src.length && /\s/.test(src[k])) k++;
      const cls = src[k] === ":" ? "j-key" : "j-str";
      out += `<span class="${cls}">${escapeHtml(src.slice(i, j))}</span>`;
      i = j;
      continue;
    }
    if (ch === "-" || (ch >= "0" && ch <= "9")) {
      const m = /^-?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?/.exec(src.slice(i));
      if (m && isBoundary(i + m[0].length)) {
        out += `<span class="j-num">${escapeHtml(m[0])}</span>`;
        i += m[0].length;
        continue;
      }
    }
    if (src.startsWith("true", i) || src.startsWith("false", i) || src.startsWith("null", i)) {
      const word = src.startsWith("true", i) ? "true" : src.startsWith("false", i) ? "false" : "null";
      if (isBoundary(i + word.length)) {
        out += `<span class="j-lit">${word}</span>`;
        i += word.length;
        continue;
      }
    }
    if ("{}[],:".includes(ch)) {
      out += `<span class="j-punc">${escapeHtml(ch)}</span>`;
      i++;
      continue;
    }
    out += escapeHtml(ch);
    i++;
  }
  return out;
}

function prettyBodyHtml(): string {
  const r = resp.value;
  const body = fullBody();
  const visible = visibleBody();
  const text = prettyBody();
  if (!text) return "";
  if (!r || r.truncated || visible.length < body.length || body.length > MAX_PRETTY_CHARS) {
    return escapeHtml(text);
  }
  try {
    JSON.parse(body);
    return highlightJson(text);
  } catch {
    return escapeHtml(text);
  }
}

function bodyHighlightHtml(): string {
  const text = draft.bodyText ?? "";
  const html = text.length > MAX_PRETTY_CHARS ? escapeHtml(text) : highlightJson(text);
  return html + (text.endsWith("\n") ? " " : "");
}

const responseNotice = computed(() => {
  const r = resp.value;
  if (!r) return "";
  const total = fullBody().length;
  const shown = Math.min(total, responseLimit.value);
  if (r.truncated) {
    return `响应数据较大（${formatBytes(r.size)}），后端只保留前约 2 MB；当前显示 ${shown.toLocaleString()} 字符，已跳过格式化与语法高亮；复制只包含当前显示内容。`;
  }
  if (total > shown) {
    return `响应较大（${formatBytes(r.size)}），当前显示前 ${shown.toLocaleString()} 字符，已跳过格式化与语法高亮。`;
  }
  if (total > MAX_PRETTY_CHARS) {
    return "响应数据较大，已跳过格式化与语法高亮以保持界面流畅，当前显示原始内容。";
  }
  return "";
});

const bodyHighlight = ref<HTMLElement | null>(null);
const bodyInput = ref<HTMLTextAreaElement | null>(null);
function syncBodyScroll() {
  const ta = bodyInput.value;
  const pre = bodyHighlight.value;
  if (ta && pre) {
    pre.scrollTop = ta.scrollTop;
    pre.scrollLeft = ta.scrollLeft;
  }
}

function shortUrl(ep: Endpoint): string {
  return ep.paths[0] ?? "/";
}

function openSource(ep: Endpoint) {
  post({ type: "openSource", endpointId: ep.id });
}

function resetForProject(root: string) {
  projectRoot.value = root;
  endpoints.value = [];
  count.value = 0;
  selectedId.value = null;
  draftOpen.value = true;
  filter.value = "";
  resp.value = null;
  sendError.value = "";
  status.value = "";
  envs.value = [];
  globalEnvs.value = [];
  projectVariables.value = [];
  projectVarsText.value = "";
  projectVarsDirty.value = false;
  activeEnvId.value = "";
  showEnv.value = false;
  envTab.value = "project";
  editEnv.value = null;
  envErr.value = "";
  envConfirm.value = null;
  sending.value = false;
  clearSendingTimer();
  sendingElapsed.value = 0;
  responseLimit.value = RESPONSE_PREVIEW_CHARS;
  pending.clear();
  draft.endpointId = "";
  draft.url = "";
  draft.customUrl = true;
  draft.pathTemplate = "";
  draft.path = [];
  draft.query = [];
  draft.header = [];
  draft.cookie = [];
  draft.form = [];
  draft.files = [];
  draft.bodyKind = "none";
  draft.bodyText = "";
  draft.bodyContentType = "application/json";
  for (const k of Object.keys(panelState)) delete panelState[k];
}

const syncIds = new Set<string>();
let syncSeq = 0;

function syncProject() {
  const id = clientId + "-s" + ++syncSeq;
  syncIds.add(id);
  if (syncIds.size > 64) {
    const oldest = syncIds.values().next().value;
    if (oldest) syncIds.delete(oldest);
  }
  post({ type: "sync", root: projectRoot.value, reqId: id });
}

function onMessage(text: string) {
  let msg: any;
  try { msg = JSON.parse(text); } catch { return; }
  // View messages are broadcast to every window; a tagged message belongs
  // only to the sync request that asked for it.
  if (msg.reqId && !syncIds.has(msg.reqId)) return;
  switch (msg.type) {
    case "syncState":
      if (!msg.reqId) break;
      if (typeof msg.root === "string" && msg.root !== projectRoot.value) resetForProject(msg.root);
      break;
    case "project":
      if (msg.reqId && typeof msg.root === "string" && msg.root !== projectRoot.value) resetForProject(msg.root);
      break;
    case "envs":
      if (!msg.reqId && msg.root && projectRoot.value && msg.root !== projectRoot.value) break;
      if (msg.root && !projectRoot.value) projectRoot.value = msg.root;
      envs.value = msg.envs ?? [];
      globalEnvs.value = msg.global ?? [];
      projectVariables.value = (msg.projectVariables ?? []) as KV[];
      if (!projectVarsDirty.value) projectVarsText.value = varsToText(projectVariables.value);
      activeEnvId.value = msg.active ?? "";
      refreshUrl();
      break;
    case "tree":
      if (!msg.reqId && msg.root && projectRoot.value && msg.root !== projectRoot.value) break;
      if (msg.root && !projectRoot.value) projectRoot.value = msg.root;
      endpoints.value = msg.endpoints ?? [];
      count.value = msg.count ?? endpoints.value.length;
      if (selectedId.value && !endpoints.value.some((e) => e.id === selectedId.value)) selectedId.value = null;
      break;
    case "status":
      if (!msg.reqId && msg.root && projectRoot.value && msg.root !== projectRoot.value) break;
      status.value = msg.text ?? "";
      break;
    case "endpoint": {
      if (msg.root && projectRoot.value && msg.root !== projectRoot.value) break;
      const ep = msg.endpoint as Endpoint | undefined;
      if (ep) {
        if (!endpoints.value.some((e) => e.id === ep.id)) {
          endpoints.value.push(ep);
          count.value = endpoints.value.length;
        }
        buildDraft(ep);
        revealEndpoint(ep);
        post({ type: "endpointShown", endpointId: ep.id });
      }
      break;
    }
    case "response": {
      const id = msg.requestId as string | undefined;
      if (id && !pending.has(id)) break;
      if (id) pending.delete(id);
      sending.value = false;
      clearSendingTimer();
      responseLimit.value = RESPONSE_PREVIEW_CHARS;
      resp.value = {
        status: msg.status, timeMs: msg.timeMs, size: msg.size, headers: msg.headers ?? [],
        body: msg.body ?? "", transport: msg.transport ?? "", requestId: id,
        truncated: !!msg.truncated,
        dnsMs: msg.dnsMs, connectMs: msg.connectMs, tlsMs: msg.tlsMs, ttfbMs: msg.ttfbMs, curlTotalMs: msg.curlTotalMs,
      };
      sendError.value = "";
      respTab.value = "Body";
      activeReqTab.value = "Response";
      break;
    }
    case "error": {
      const id = msg.requestId as string | undefined;
      if (id) {
        if (!pending.has(id)) break;
        pending.delete(id);
        sending.value = false;
        clearSendingTimer();
        sendError.value = msg.message ?? "请求失败";
        activeReqTab.value = "Response";
      } else {
        pageError.value = msg.message ?? "";
        setTimeout(() => { if (pageError.value === msg.message) pageError.value = ""; }, 8000);
      }
      break;
    }
  }
}

function respClass(status: number): string {
  const c = Math.floor(status / 100);
  return c >= 2 && c <= 5 ? "s" + c : "";
}

function headerText(h: string[]): string {
  return `${h[0]}: ${h[1]}`;
}

let syncTimer: number | undefined;
function onWindowFocus() {
  syncProject();
}

function onDocumentClick() {
  showPlusMenu.value = false;
}

function onWindowKeydown(e: KeyboardEvent) {
  if (e.key !== "Escape") return;
  if (showPlusMenu.value) showPlusMenu.value = false;
  else if (showCurlImport.value) closeCurlImport();
}

onMounted(() => {
  bridge?.onMessage(onMessage);
  // The hosting web view survives project/window switches, so periodically
  // ask the backend which project it now belongs to. Each request carries
  // an id because replies are broadcast to every window's panel.
  syncProject();
  syncTimer = window.setInterval(syncProject, 1200);
  window.addEventListener("focus", onWindowFocus);
  document.addEventListener("click", onDocumentClick);
  window.addEventListener("keydown", onWindowKeydown);
});

onBeforeUnmount(() => {
  if (syncTimer !== undefined) window.clearInterval(syncTimer);
  clearSendingTimer();
  window.removeEventListener("focus", onWindowFocus);
  document.removeEventListener("click", onDocumentClick);
  window.removeEventListener("keydown", onWindowKeydown);
});
</script>

<template>
  <div class="app">
    <div class="topbar">
      <span class="title">ApiFire</span>
      <span v-if="projectLabel" class="proj" :title="projectRoot">{{ projectLabel }}</span>
      <select class="env-select" :value="activeEnvId" title="环境" @change="switchEnv(($event.target as HTMLSelectElement).value)">
        <option v-for="e in envs" :key="e.id" :value="e.id">
          {{ envOptionLabel(e) }}
        </option>
      </select>
      <button class="icon" title="管理环境" @click="openEnvManager">⚙ 环境</button>
      <button class="icon" title="重新扫描项目" @click="post({ type: 'scan' })">⟳ 刷新</button>
    </div>

    <div v-if="pageError || status" class="statusline">
      <span v-if="pageError" class="status-err">{{ pageError }}</span>
      <span v-else>{{ status }}</span>
    </div>

    <div class="main" ref="mainRef">
      <!-- Tree pane -->
      <section class="tree" :style="{ flex: '0 0 ' + splitPct + '%' }">
        <div class="tree-head">
          <input v-model="filter" class="search" type="search" placeholder="搜索接口 / 类名 / 摘要…" />
          <span class="find">Find {{ visibleCount }} APIs</span>
        </div>
        <div class="tree-scroll">
          <div v-if="!endpoints.length" class="empty">
            未发现 Spring 接口。打开 Java Maven（Spring / Spring Boot）项目后点「刷新」。
          </div>
          <div v-else-if="!filtered.length" class="empty">没有匹配的接口</div>
          <template v-for="row in treeRows" :key="row.key">
            <template v-if="row.kind === 'folder'">
              <div class="folder-row" :class="'k-' + row.node.kind"
                   :style="{ paddingLeft: 6 + row.depth * 14 + 'px' }"
                   :title="row.node.summary || row.node.label"
                   @click="toggleFolder(row.node)">
                <span class="chev" :class="{ open: row.open }">▸</span>
                <svg v-if="row.node.kind !== 'class'" class="fi" viewBox="0 0 16 16" aria-hidden="true">
                  <path d="M1.5 3.5h4.1l1.4 1.5h7.5v7.4h-13z" />
                </svg>
                <span v-else class="ci">C</span>
                <span class="fname">{{ row.node.label }}</span>
                <span v-if="row.node.kind === 'class' && row.node.summary" class="fsummary">{{ row.node.summary }}</span>
                <span v-if="row.node.kind === 'class'" class="fcount">{{ row.node.endpoints.length }}</span>
              </div>
            </template>
            <template v-else>
              <div class="ep-row" :class="{ active: selectedId === row.ep.id }"
                   :style="{ paddingLeft: 20 + row.depth * 14 + 'px' }"
                   @click="selectEndpoint(row.ep)" @dblclick="openSource(row.ep)">
                <span class="mi" :class="methodClass(row.ep.httpMethods[0] ?? 'GET')"
                      :title="row.ep.httpMethods[0] ?? 'GET'">{{ methodLetter(row.ep.httpMethods[0] ?? "GET") }}</span>
                <span class="ep-path">{{ shortUrl(row.ep) }}</span>
                <span class="ep-summary" :title="row.ep.summary">{{ row.ep.summary }}</span>
                <button class="src-btn" title="跳到源码" @click.stop="openSource(row.ep)">&lt;/&gt;</button>
              </div>
            </template>
          </template>
        </div>
      </section>

      <div class="splitter" title="拖动调整高度" @pointerdown="startSplit"></div>

      <!-- Editor pane -->
      <section class="editor">
        <div class="reqbar">
          <select v-model="draft.method" class="method-select" :class="methodClass(draft.method)">
            <option v-for="m in methodOptions" :key="m" :value="m">{{ m }}</option>
          </select>
          <input v-model="draft.url" class="url" type="text" spellcheck="false"
                 placeholder="https://example.com/api/…（可直接粘贴 URL）"
                 @input="draft.customUrl = true" @keyup.enter="send" />
          <button class="primary send-btn" :disabled="sending" @click="send">{{ sending ? "发送中…" : "发送" }}</button>
          <div class="plus-wrap" @click.stop>
            <button class="icon" title="新建请求 / 导入 cURL" aria-haspopup="menu" :aria-expanded="showPlusMenu"
                    @click="togglePlusMenu">＋</button>
            <div v-if="showPlusMenu" class="plus-menu" role="menu">
              <button role="menuitem" @click="plusNewBlank">新建空白请求</button>
              <button role="menuitem" @click="openCurlImport">导入 cURL（bash）</button>
            </div>
          </div>
        </div>

        <div class="editor-title">
          <template v-if="selected">
            <span class="et-name">{{ selected.className }}.{{ selected.methodName }}</span>
            <span v-if="selected.summary" class="et-sum">· {{ selected.summary }}</span>
            <span v-if="selected.paths.length > 1" class="et-more">· 另有 {{ selected.paths.length - 1 }} 个路径</span>
          </template>
          <template v-else>
            <span class="et-name">外部请求</span>
            <span class="et-sum">· 手动输入或粘贴 URL 直接发送，支持环境变量替换</span>
          </template>
        </div>

        <div class="tabs">
          <button v-for="t in reqTabs" :key="t" :class="{ on: activeReqTab === t }" @click="activeReqTab = t">
            {{ t }}<span v-if="t === 'Response' && resp" class="resp-dot" :class="respClass(resp.status)"></span>
          </button>
        </div>

        <div class="tab-body">
          <!-- Body -->
          <div v-if="activeReqTab === 'Body'" class="bodybox">
            <div class="row">
              <span class="hint">Body 类型</span>
              <select v-model="draft.bodyKind">
                <option value="json">json</option>
                <option value="text">text</option>
                <option value="form">form-urlencoded</option>
                <option value="multipart">multipart/form-data</option>
                <option value="none">none</option>
              </select>
              <button :disabled="draft.bodyKind !== 'json'" @click="formatBody">格式化</button>
              <span class="hint" v-if="selected?.body">来自 {{ selected.body.rawType }} 的示例</span>
              <span class="hint" v-else-if="draft.bodyKind === 'multipart'">文件以 base64 传给插件；单个文件 ≤5 MB，总计 ≤5 MB</span>
            </div>
            <div v-if="draft.bodyKind === 'form' || draft.bodyKind === 'multipart'" class="formbox">
              <table class="ptable form-table">
                <thead>
                  <tr>
                    <th class="col-en"></th>
                    <th class="col-name">字段名</th>
                    <th class="col-val">值 / 文件</th>
                    <th class="col-type">类型</th>
                    <th class="col-desc">描述</th>
                    <th class="col-del"></th>
                  </tr>
                </thead>
                <tbody>
                  <tr v-for="(r, i) in draft.form" :key="'f' + i">
                    <td class="col-en"><input v-model="r.enabled" type="checkbox" /></td>
                    <td class="col-name"><input v-model="r.name" type="text" spellcheck="false" placeholder="field" /></td>
                    <td class="col-val"><input v-model="r.value" type="text" spellcheck="false" /></td>
                    <td class="col-type">{{ r.kind || "string" }}</td>
                    <td class="col-desc"><span class="desc" :title="r.description">{{ r.description }}</span></td>
                    <td class="col-del"><button class="row-remove" title="删除" @click="draft.form.splice(i, 1)">✕</button></td>
                  </tr>
                  <template v-if="draft.bodyKind === 'multipart'">
                    <tr v-for="(r, i) in draft.files" :key="'u' + i">
                      <td class="col-en"><input v-model="r.enabled" type="checkbox" /></td>
                      <td class="col-name"><input v-model="r.name" type="text" spellcheck="false" placeholder="file" /></td>
                      <td class="col-val file-cell">
                        <input type="file" @change="pickUpload(r, $event)" />
                        <span v-if="r.file" class="file-name" :title="r.file.name">
                          {{ r.file.name }} · {{ formatBytes(r.fileSize ?? 0) }}
                        </span>
                      </td>
                      <td class="col-type">file</td>
                      <td class="col-desc"><span class="desc">{{ r.description }}</span></td>
                      <td class="col-del"><button class="row-remove" title="删除" @click="draft.files.splice(i, 1)">✕</button></td>
                    </tr>
                  </template>
                </tbody>
              </table>
              <div class="table-foot">
                <button class="link" @click="addFormRow">＋ 添加字段</button>
                <button v-if="draft.bodyKind === 'multipart'" class="link" @click="addFileRow">＋ 添加文件</button>
              </div>
            </div>
            <div v-else-if="draft.bodyKind === 'json'" class="code-wrap">
              <pre ref="bodyHighlight" class="code-view" aria-hidden="true"><code v-html="bodyHighlightHtml()"></code></pre>
              <textarea ref="bodyInput" v-model="draft.bodyText" class="code-input" spellcheck="false" wrap="off"
                        placeholder="{ }" @scroll="syncBodyScroll"></textarea>
            </div>
            <textarea v-else v-model="draft.bodyText" spellcheck="false"
                      :disabled="draft.bodyKind === 'none'"></textarea>
          </div>

          <!-- Response -->
          <div v-else-if="activeReqTab === 'Response'" class="resp-pane">
            <div v-if="sendError" class="errorbar">{{ sendError }}</div>
            <div v-else-if="sending" class="empty">发送中… 已等待 {{ sendingElapsed }} 秒</div>
            <template v-else-if="resp">
              <div class="resp-head">
                <span class="status-badge" :class="respClass(resp.status)">{{ resp.status }}</span>
                <span class="resp-meta">{{ resp.timeMs }} ms</span>
                <span class="resp-meta">{{ formatBytes(resp.size) }}</span>
                <span class="resp-meta">{{ resp.transport }}</span>
                <span class="grow"></span>
                <button class="link" @click="copyResp">复制</button>
              </div>
              <div class="subtabs">
                <button :class="{ on: respTab === 'Body' }" @click="respTab = 'Body'">Body</button>
                <button :class="{ on: respTab === 'Headers' }" @click="respTab = 'Headers'">Headers</button>
              </div>
              <template v-if="respTab === 'Body'">
                <div v-if="responseNotice" class="resp-notice">
                  <span>{{ responseNotice }}</span>
                  <button v-if="hasMoreResponse()" class="link" @click="showMoreResponse">显示更多（+20 万字符）</button>
                </div>
                <pre v-if="usePlainResponse()" class="resp-body">{{ responseText() }}</pre>
                <pre v-else class="resp-body"><code v-html="prettyBodyHtml()"></code></pre>
              </template>
              <div v-else class="resp-body mono">
                <div v-for="(h, i) in resp.headers" :key="i">{{ headerText(h) }}</div>
              </div>
            </template>
            <div v-else class="empty">点「发送」后，响应会显示在这里。</div>
          </div>

          <!-- Param table -->
          <template v-else>
            <table class="ptable">
              <thead>
                <tr>
                  <th class="col-en"></th>
                  <th class="col-name">参数名</th>
                  <th class="col-val">参数值</th>
                  <th class="col-type">类型</th>
                  <th class="col-req">是否必须</th>
                  <th class="col-desc">描述</th>
                  <th class="col-del"></th>
                </tr>
              </thead>
              <tbody>
                <tr v-for="(r, i) in currentRows" :key="i">
                  <td class="col-en"><input v-model="r.enabled" type="checkbox" /></td>
                  <td class="col-name"><input v-model="r.name" type="text" spellcheck="false" /></td>
                  <td class="col-val"><input v-model="r.value" type="text" spellcheck="false" :placeholder="r.kind === 'array' ? '多个值用逗号分隔（按参数重复发送）' : ''" /></td>
                  <td class="col-type">
                    <select v-model="r.kind" class="cell-select" title="参数类型">
                      <option v-for="t in typeOptions" :key="t" :value="t">{{ t }}</option>
                      <option v-if="!typeOptions.includes(r.kind)" :value="r.kind">{{ r.kind }}</option>
                    </select>
                  </td>
                  <td class="col-req"><input v-model="r.required" type="checkbox" disabled title="来自接口注解（必填）" /></td>
                  <td class="col-desc"><span class="desc" :title="r.description">{{ r.description }}</span></td>
                  <td class="col-del"><button class="row-remove" title="删除" @click="removeRow(i)">✕</button></td>
                </tr>
              </tbody>
            </table>
            <div class="table-foot">
              <button class="link" @click="addRow">＋ 添加参数</button>
              <span class="hint" v-if="activeReqTab === 'Header'">环境公共 Header 会附加到每个请求（同名以表格为准）</span>
              <span class="hint" v-if="activeReqTab === 'Cookie'">同名 Cookie 会合并为 Cookie 请求头</span>
            </div>
          </template>
        </div>
      </section>

    </div>

    <!-- Env manager -->
    <div v-if="showEnv" class="overlay" @click.self="showEnv = false">
      <div class="dialog env-dialog">
        <div class="env-dialog-head">
          <h3>环境管理</h3>
          <span class="grow"></span>
          <span class="env-project-name" :title="projectRoot">{{ projectLabel || "当前项目" }}</span>
          <button @click="showEnv = false">关闭</button>
        </div>

        <div class="env-tabs">
          <button :class="{ on: envTab === 'project' }" @click="switchEnvTab('project')">
            本项目 <span class="env-count">{{ envs.length }}</span>
          </button>
          <button :class="{ on: envTab === 'global' }" @click="switchEnvTab('global')">
            全局库 <span class="env-count">{{ globalEnvs.length }}</span>
          </button>
        </div>
        <div class="env-note">{{ envTabHint }}</div>

        <!-- Project variables: shared by every environment in this project -->
        <div v-if="envTab === 'project'" class="env-project-vars">
          <div class="env-vars-head">
            <strong>项目变量</strong>
            <span class="hint">仅当前项目有效，同名时优先于环境变量；Base URL、公共 Header、变量值、请求 URL/参数/Body 均支持 <code v-pre>{{name}}</code>。</span>
          </div>
          <textarea v-model="projectVarsText" spellcheck="false" placeholder="projectPath=equipapp"
                    @input="projectVarsDirty = true"></textarea>
          <div class="row">
            <button :disabled="!projectVarsDirty" @click="saveProjectVars">保存项目变量</button>
            <span v-if="projectVarsDirty" class="hint">有未保存的修改</span>
            <span v-else class="hint">每行一个 name=value；未定义的占位符会保留原样。</span>
          </div>
        </div>

        <!-- Project-scoped view: inherited, overridden, own and auto environments -->
        <div v-if="envTab === 'project'" class="env-list">
          <div v-for="e in envs" :key="e.id" class="env-item" :class="{ current: e.id === activeEnvId }">
            <div class="env-item-main">
              <div class="env-item-title">
                <span class="env-name">{{ e.name }}</span>
                <span v-if="e.id === activeEnvId" class="env-current">当前</span>
                <span class="origin" :class="e.origin">{{ envOriginText(e) }}</span>
              </div>
              <div class="env-url" :title="e.baseUrl">{{ envBasePreview(e) || "未填写 Base URL" }}</div>
            </div>
            <div class="env-actions">
              <button v-if="e.id !== activeEnvId" class="link" @click="switchEnv(e.id)">设为当前</button>
              <template v-if="e.origin === 'global'">
                <button class="link" @click="startOverrideGlobal(e)">创建本项目覆盖</button>
              </template>
              <template v-else-if="e.origin === 'override'">
                <button class="link" @click="startEditOverride(e)">编辑覆盖</button>
                <button class="link danger" @click="askEnvConfirm('restore', 'project', e)">恢复全局</button>
              </template>
              <template v-else-if="e.origin === 'project'">
                <button class="link" @click="startEditProjectEnv(e)">编辑</button>
                <button class="link danger" @click="askEnvConfirm('delete', 'project', e)">删除</button>
              </template>
              <template v-else>
                <span class="hint">自动读取 Spring 配置</span>
                <button class="link" @click="startCustomizeAuto(e)">自定义为项目环境</button>
              </template>
            </div>
          </div>
          <div v-if="!envs.length" class="empty">当前项目还没有可用环境。</div>
        </div>

        <!-- Global library view -->
        <div v-else class="env-list">
          <div v-for="g in globalEnvs" :key="g.id" class="env-item">
            <div class="env-item-main">
              <div class="env-item-title">
                <span class="env-name">{{ g.name }}</span>
                <span class="origin global">全局库</span>
                <span v-if="envs.some((e) => e.id === g.id && e.origin === 'override')" class="origin override">本项目已覆盖</span>
              </div>
              <div class="env-url" :title="envBasePreview(g)">{{ g.baseUrl || "未填写 Base URL" }}</div>
            </div>
            <div class="env-actions">
              <button class="link" @click="startEditGlobalEnv(g)">编辑</button>
              <button class="link danger" @click="askEnvConfirm('delete', 'global', g)">删除</button>
            </div>
          </div>
          <div v-if="!globalEnvs.length" class="empty">全局库还是空的。新建一个全局环境后，所有项目都可以使用。</div>
        </div>

        <div class="env-list-foot">
          <button v-if="envTab === 'project'" @click="startNewEnv('project')">＋ 新建项目环境</button>
          <button v-else @click="startNewEnv('global')">＋ 新建全局环境</button>
          <span class="hint">{{ envTab === 'project' ? "项目环境只在当前项目保存。" : "全局环境修改会影响所有使用它的项目。" }}</span>
        </div>

        <div v-if="envConfirm" class="env-confirm">
          <span>{{ envConfirmText }}</span>
          <span class="grow"></span>
          <button class="danger" @click="confirmEnvAction">确认</button>
          <button @click="envConfirm = null">取消</button>
        </div>

        <!-- Single editor: the save destination is fixed by where it was opened -->
        <div v-if="editEnv" class="env-editor">
          <div class="env-editor-head">
            <strong>{{ editorTitle }}</strong>
            <span class="env-save-scope" :class="editorScope === 'global' ? 'global' : editorMode === 'override' ? 'override' : 'project'">
              {{ editorScopeLabel }}
            </span>
          </div>
          <div class="env-note">{{ editorHint }}</div>
          <div class="env-note">支持 <code v-pre>{{name}}</code> 变量占位符：Base URL、Header、变量值和请求内容都会解析，项目变量优先于环境变量。</div>
          <label>环境名称<input v-model="editEnv.name" type="text" maxlength="60" /></label>
          <label>Base URL<input v-model="editEnv.baseUrl" type="text" spellcheck="false" placeholder="http://localhost:8080" /></label>
          <label>公共 Header（每行 Name: Value）<textarea v-model="editHeaders" spellcheck="false" placeholder="Authorization: Bearer {{token}}"></textarea></label>
          <label>变量（每行 name=value）<textarea v-model="editVars" spellcheck="false" placeholder="token=abc123"></textarea></label>
          <div v-if="envErr" class="errorbar">{{ envErr }}</div>
          <div class="row">
            <button class="primary" @click="saveEnvFromEditor">保存</button>
            <button @click="cancelEnvEditor">取消</button>
          </div>
        </div>
      </div>
    </div>

    <!-- Import the browser's "Copy as cURL (bash)" text -->
    <div v-if="showCurlImport" class="overlay" @click.self="closeCurlImport">
      <div class="dialog curl-import-dialog">
        <div class="curl-import-head">
          <h3>导入 cURL（bash）</h3>
          <span class="grow"></span>
          <button @click="closeCurlImport">关闭</button>
        </div>
        <p class="curl-import-tip">
          在浏览器开发者工具的网络列表中右键请求 →「复制」→「复制为 cURL (bash)」，粘贴到下面。
          会自动填写 Method、URL、Query 参数、Headers、Cookie 以及 JSON / 表单 / multipart Body。
        </p>
        <textarea ref="curlImportRef" v-model="curlImportText" class="curl-import-text" spellcheck="false" wrap="off"
                  placeholder="curl --url 'https://example.com/api?token=…' \&#10;  -H 'Accept: */*' \&#10;  -b 'name=value' \&#10;  -H 'Content-Type: application/json' \&#10;  --data-raw '{&quot;key&quot;:&quot;value&quot;}'"
                  @keydown.ctrl.enter.prevent="importCurlText" @keydown.meta.enter.prevent="importCurlText"></textarea>
        <div v-if="curlImportError" class="errorbar">{{ curlImportError }}</div>
        <div class="row">
          <button class="primary" @click="importCurlText">解析并填入</button>
          <button @click="closeCurlImport">取消</button>
          <span class="hint">Ctrl+Enter 快速导入；文件字段需重新选择文件</span>
        </div>
      </div>
    </div>
  </div>
</template>
