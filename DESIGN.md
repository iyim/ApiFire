# OpenIDEA 接口调试插件 —— 功能开发设计文档

> 版本：v0.1（评审稿）　日期：2026-12-17
> 目标平台：OpenIDEA 0.1.56（插件 API **1.19**，SDK tag `v0.1.56`）
> 输入材料：`D:\Tools\Apipost-idea-plugin-v2.zip`（Apipost-Helper-2.0 1.0.25.7）、用户提供的 IDEA 截图、OpenIDEA `plugins/README.md`（v0.1.56 源码）

---

## 1. 目标与非目标

### 1.1 目标（MVP 核心）

对 **Java Maven（pom）的 Spring / Spring Boot 项目**：

1. **扫描所有 HTTP 接口**，按类文件（Controller 类）分组展示；可搜索、可跳源码。
2. **自动解析接口的注解与参数**：路径、HTTP 方法、路径变量、查询参数、请求头、Cookie、请求体（含 DTO 字段展开成 JSON 模板）、必填/默认值/描述。
3. **对任意接口真实发送 HTTP 请求**，展示状态码、耗时、响应头、响应体（JSON 美化）。
4. **环境管理**：新增/编辑/删除环境，每个环境有 base URL、公共 Header、变量；顶部下拉切换，切换后立即作用于请求。

### 1.2 明确不做（本期）

- 上传/同步接口到 Apipost / YApi / Swagger 文档（参考插件里的"上传"功能不做）。
- 接口 Mock、代理拦截、抓包、WebSocket / gRPC、GraphQL。
- Kotlin 源码、JAX-RS、Feign、函数式路由（RouterFunctions）解析（放 P2）。
- 文件上传 / multipart 表单（P1），OAuth/登录态自动获取（只支持手工 Header / Cookie）。
- 历史记录、收藏、环境导入导出（P1，但数据模型预留）。

---

## 2. 参考插件拆解（Apipost-Helper-2.0 1.0.25.7）

### 2.1 功能清单（来自 `META-INF/plugin.xml` 与本机 jar 分析）

| 能力 | 说明 | 是否借鉴 |
|---|---|---|
| 本地 API 调试 + 历史 | 类 Postman 的本地发请求、保存历史 | 调试要，历史 P1 |
| 接口树 + 源码导航 | 树形展示接口，接口与代码互相跳转 | ✅ |
| 按接口 / 注释搜索 | `Ctrl+F`、`Alt+F` 树内搜索 | ✅（MVP 只做过滤框） |
| Host / 全局 Header 配置 | 环境地址与公共请求头 | ✅ |
| 修改前缀 Host | 多环境前缀 | ✅ |
| Swagger 2 / 3 注解 | `@ApiModelProperty`、`@ApiOperation` 等 | P1（解析描述/示例） |
| JavaDoc 提取文档 | 从注释生成接口说明 | ✅（摘要取 JavaDoc 首行） |
| 自定义参数解析 | 自定义参数规则 | 留扩展点，不做 UI |
| 上传接口到 Apipost | 与云端同步 | ❌ |

### 2.2 关键数据模型（javap 反编译为佐证）

```java
// cn.apipost.entity.EnvDTO
class EnvDTO { String env; LinkedHashMap<String,String> urlMap; }

// cn.apipost.entity.storage.LocalEnvStorage$LocalEnv
class LocalEnv { String envName; String preUrl; List<ParameterDetail> header; }

// cn.apipost.entity.V8Request
class V8Request { Body body; List<ParameterDetail> query, restful, header, cookie;
                  String path, url; HttpMethod method; }
```

源码里还有 `utils/scanner/framework/Spring`（框架识别）、`utils/parser/{ApiParser, SwaggerParser, RequestParser, DocCommentParser, KernelParser}`（解析）、`entity/v8/V8Api`（请求/响应模型）。**它的解析依赖 IntelliJ 的 PSI（完整 Java AST + 符号解析）**，这一点 OpenIDEA 插件无法照搬（见 §3.1）。

### 2.3 从截图归纳的 UI 结构

- 顶部：`Apipost | 自动 APIs | 手动 APIs` 页签、工具按钮行（刷新、搜索、折叠、设置、帮助）。
- 左上：搜索框 + 树（`Find 151 APIs`）；树 = 模块 → 包 → 类（含中文名）→ 接口（`GET /calendar/list 查询公司工作日历列表`）。
- 接口行带方法徽章：GET 绿、POST 橙/蓝、DELETE 红、PUT 蓝。
- 右上：环境下拉（"默认环境 ⌄"）。
- 中部：`[方法下拉] [URL 输入框] [发送] [上传]`，URL 里自动拼好路径参数并展示 Query。
- 参数区页签：`Header | Query | Path | Body | Cookie | Response`。
- 参数表格列：`复选框 | 参数名 | 参数值 | 类型 | 是否必须 | 描述 | 删除`。
- 左下角还有绿色小图标按钮（重发/复制等）。

MVP 直接对标这一布局，只是没有"上传"和 Apipost 云端相关按钮。

---

## 3. OpenIDEA 平台约束与关键选型

### 3.1 运行时与解析

- 插件是 **WASM component**（wasmtime / component model / WASI p2），Rust SDK，`engines.openidea = "^1.19"`。
- 沙箱里**没有 JVM、没有 PSI、没有反射**，且只能读经 `project.read` 授权的项目文件。
- ⇒ **只能自研轻量 Java 源码解析器**（词法 + 声明级解析：包/类/注解/字段/方法/参数/JavaDoc），不做完整语义分析、不求值任意表达式。
- ⇒ 不引入 Kotlin 解析；DTO 类型解析只做"简单名 + import/同包 + 继承一层 + 泛型参数简单替换"。

### 3.2 UI：Web View（工具窗）

| 项 | 约束/能力 |
|---|---|
| 形式 | `[[contributes.views]]` + `web = "web/index.html"` 工具窗页面（右侧或底部） |
| 沙箱 | `<iframe sandbox="allow-scripts">`，**不透明源：无网络、无 Cookie、无 localStorage、无 IDE API**；只能加载 `web/` 目录内相对路径文件 |
| 通信 | `window.openidea.postMessage(text)` / `onMessage(fn)` ↔ 插件代码 `ViewEvent::Message` / `host::post_view_message(view, text)` |
| 主题 | 根元素带 `data-theme` 与 `--openidea-bg / --openidea-fg / --openidea-border / --openidea-accent / --openidea-danger …` CSS 变量；`openidea.theme`、`onThemeChange` 可跟随明暗切换 |
| 结论 | 网络请求**必须在 Rust 侧**（`host::fetch`）完成；页面只做渲染与交互；状态持久化走插件 `storage`，不能依赖 localStorage |
| 选定 | **Vite + Vue3 + TypeScript**（方案 B），产物构建到 `web/`（`base: "./"`）；源码在 `web-src/`，`npm run build` 即重新生成 |

### 3.3 网络能力（发送请求的关键）

`host::fetch(request{method,url,headers,body,timeout_ms}) -> response{status, headers, body}` 需 `net` 能力：

| 能力 | 覆盖范围 | 说明 |
|---|---|---|
| `net:<host>` | 该主机 HTTPS（及 loopback 的 HTTP） | 需在 manifest 写死 |
| `net:ask` | 未声明的 HTTPS 主机 + loopback HTTP | 首次请求弹窗：允许一次 / 始终允许 / 拒绝；"始终允许"按规范化 host 记住；重启后仍有效，可在插件权限里撤销 |
| `net.http:<host>` | 明文 HTTP（非 loopback） | 必须在 manifest 声明具体 host |
| `net:setting:<key>` / `net.http:setting:<key>` | 由插件某个 `string` 设置项给出的 host/URL | API 1.18；用户在设置里改值时审批；**只一个 host 粒度**，不适合多环境 |
| 其它约束 | 响应体上限（README 称 16 MiB，WIT 注释写 8 MiB，以实测为准，UI 需显示截断）；默认超时 30 s，可传 `timeout_ms` | 重定向会自动跟踪并逐跳校验权限；无 Cookie Jar（需手动带 Cookie 头） |

**明文 HTTP 的落地方案对比**（这是唯一有平台限制的硬点，需评审确认）：

| 方案 | 优点 | 缺点 |
|---|---|---|
| A. 只声明 `net:ask` | 零额外声明，https/本机 http 开箱即用 | `http://内网IP:端口` 会被拒 |
| B. manifest 声明 `net.http:<host>` | 简单 | 环境地址写死进插件包，不好切换 |
| C. `net.http:setting:<key>` | 用户在设置里填一个 URL 后审批 | 只能一个 host |
| D. `process:curl` 兜底（用户授权一次） | 任意 http/https、可跟任意主机、可控 redirect/超时/编码 | 需要高风险 `process:curl` 授权；第三方程序路径要固定；依赖系统 `curl.exe`（Win10+ 自带） |

**建议：A + D**。默认走 `host::fetch`（`net:ask`）；在发送失败且错误是"权限被拒/明文 http 被拦"时，提示可开启"使用 curl 发送"（插件设置项），由 `process:curl` 走 `curl.exe -sS -w` 实现（P1 实现，接口先留出来）。B 可作为长期方案：给插件权限列表里加一个可选 `net.http:<host>` 让用户手填？——平台不支持手填（只能 manifest 固定），所以不选。

### 3.4 其它用到的宿主能力

| 能力 | 用途 |
|---|---|
| `project.read` | `Project::find_files / read_file / root` 扫 `.java`、`pom.xml`、`application*.yml` |
| `storage` | 存环境配置、当前环境、请求草稿、扫描缓存元数据（64 MiB/插件） |
| `events` | 订阅 `files-changed`（宿主已防抖）/ `file-saved`，增量刷新接口树 |
| `tasks` | `host::begin_task(title, cancellable)` 给"扫描/发送"一个后台任务 |
| `clipboard` | 复制 URL、响应体 |
| `settings`（贡献点，无能力项） | 插件设置页：默认超时、发送方式、DTO 展开深度等；值用 `host::settings::get(key)` 读取 |
| `host::open_location` | 双击接口跳源码行 |
| `process:curl`（可选） | 方案 D |
| `net:ask` | 方案 A |

不建议声明 `editor.write / project.write / ide.commands / fs.*`：本插件不需要写项目文件。

---

## 4. 总体架构

```
┌──────────────────────────── OpenIDEA ─────────────────────────────┐
│  Rust 插件（WASM, api 1.19）              Web View（工具窗, iframe） │
│  ┌──────────────────────────┐   render      ┌────────────────────┐ │
│  │ Plugin impl / view-provider │───────────▶│  web/index.html    │ │
│  │  ·handle(view, Message)   │◀──── postMessage ──▶ app.js       │ │
│  │  ·post_view_message       │               │  tree / editor /   │ │
│  └──────────────────────────┘               │  response / env UI │ │
│        │ modules（Rust）                      └────────────────────┘ │
│        ├─ scan.rs    工程/文件发现、增量缓存                          │
│        ├─ java.rs    轻量 Java 词法 + 声明解析                        │
│        ├─ spring.rs  注解 → Endpoint 映射                             │
│        ├─ dto.rs     类型 → JSON 模板                                 │
│        ├─ envs.rs    环境模型 + 持久化                                │
│        ├─ http.rs    请求构造 + 变量替换 + host::fetch / curl          │
│        └─ protocol.rs 前后端 JSON 协议                                │
│        │                                                              │
│        ▼                                                              │
│  host: project.read / storage / events / tasks / net::fetch           │
└───────────────────────────────────────────────────────────────────────┘
```

数据流：

1. 用户打开工具窗 → 页面发 `{"type":"ready"}` → 插件返回环境列表 + 上次缓存（若失效则后台扫描）→ 推送 `environments` / `tree`。
2. 用户点某接口 → 插件用该接口生成 **RequestDraft**（方法、URL 模板、Query/Path/Header/Body 参数表）→ 页面渲染成截图那种表格。
3. 用户编辑后点"发送" → 页面发 `{"type":"send", "draft":…}` → 插件解析变量、拼 URL、`host::fetch` → 页面收到 `{"type":"response",…}`。
4. 环境切换：页面发 `{"type":"switchEnv", "id":…}` → 插件存 storage 并回推；之后打开接口时 baseUrl 用新环境。

### 4.1 目录结构（拟）

```
plugins/apiclient/
├─ plugin.toml
├─ Cargo.toml                 # openidea-plugin 依赖、wasm32-wasip2、release 优化同模板
├─ src/
│  ├─ lib.rs                  # Plugin: activate/run_command/view-provider
│  ├─ model.rs                # Endpoint / Param / DtoSchema / Environment / Draft / Response
│  ├─ scan.rs                 # pom.xml 模块 + *.java 发现 + 缓存
│  ├─ java.rs                 # 词法 + 声明解析
│  ├─ spring.rs               # Spring 注解映射
│  ├─ dto.rs                  # DTO → JSON 模板 / 递归展开
│  ├─ envs.rs                 # 环境 CRUD + storage
│  ├─ http.rs                 # 变量替换、URL 编码、fetch / curl
│  └─ protocol.rs             # 消息 JSON 编解码
├─ web/                       # 页面（Vite 构建产物，相对路径）
│  ├─ index.html / assets/*.js *.css
├─ fixtures/                  # 测试用 Java 源码
├─ tests/                     # Rust 单元测试（解析器为主）
└─ README.md / DESIGN.md
```

---

## 5. 数据模型

以 Rust struct + serde 为准（JSON 同形）。

```rust
struct Endpoint {
  id: String,                 // hash(文件相对路径 + 方法名)
  module: String,             // Maven artifactId（找不到则目录名）
  package: String,
  class_name: String,         // Controller 类名
  class_file: String,         // 项目相对路径
  class_line: u32,            // 类声明行
  method_name: String,
  http_methods: Vec<String>,  // GET/POST/...（@RequestMapping 可多值）
  paths: Vec<String>,         // 类前缀 + 方法路径，全路径
  summary: String,            // JavaDoc 首行 / @Operation / @ApiOperation
  method_line: u32,
  deprecated: bool,
  params: Vec<Param>,
  body: Option<BodySchema>,   // @RequestBody / 表单
  produces: Vec<String>,
  consumes: Vec<String>,
}

struct Param {
  name: String,               // 注解 name/value 或 参数名
  location: "path" | "query" | "header" | "cookie" | "body",
  java_type: String,          // "String","Long","List<String>","LocalDate"…
  required: bool,
  default: Option<String>,
  description: String,
  line: u32,
  example: Option<String>,
  json_field: Option<String>, // 仅 body 内部用：@JsonProperty 名称
}

struct BodySchema {             // 递归
  json_type: String,            // object / array / string / integer / number / boolean / any
  fields: Vec<Param>,           // object 的字段（作为 Param 复用：name + json_field + type + example）
  example: serde_json::Value,   // 预生成的 JSON 模板，UI 直接填进 Body 框
  raw_type: String,
}

struct Environment {
  id: String, name: String,
  base_url: String,             // 可含 {{var}}
  headers: Vec<(String,String)>,// 公共 Header，如 Authorization
  variables: Vec<(String,String)>,
}

struct RequestDraft {
  endpoint_id: String, method: String, url: String, // url 已拼 baseUrl 或 {{baseUrl}}
  env_id: String,
  headers: Vec<Row>, query: Vec<Row>, path: Vec<Row>,
  cookies: Vec<Row>, body: Option<String>, body_kind: String,
}
// Row { enabled, name, value, kind, required, description }
```

---

## 6. 扫描与解析设计

### 6.1 触发与范围

- 打开工具窗时：若缓存（按文件 `mtime+size`）有效直接用，否则后台扫描；工具栏"刷新"强制重扫。
- `on-event:files-changed` 触发增量：只重解析变更的 `.java`；500 ms~1 s 防抖（宿主已防抖，插件侧再合并）。
- 扫描文件：`**/src/main/java/**/*.java`（排除 `target/`、`**/test/**` 可选——MVP 只扫 main）；`pom.xml` 用于模块名。
- 模块：解析根 `pom.xml` 的 `<modules>` 与各子 pom 的 `<artifactId>`，得到 `module → 目录` 映射；找不到就按"根目录/一级目录"回退。
- 预过滤：文件文本必须含 `@RestController` 或 `@Controller`（或 `Mapping(`），否则跳过全文解析。几百个文件仍可在百毫秒级完成（Rust/WASM）。

### 6.2 轻量 Java 解析器（自研，`java.rs`）

- 词法：跳过 `//`、`/* */`、字符串/字符/文本块；识别标识符、标点、数字。
- 结构：按 `{}` 维护层级；只保留：
  - `package`、`import`（含 static）、类/接口/记录/枚举声明（含 extends/implements、类级注解）；
  - 字段：注解 + 类型 + 名称 + 初始化（仅字面量用于常量解析）；
  - 方法：注解 + 修饰符 + 返回类型 + 名称 + 参数列表（注解、类型、名称、可变参数）+ 方法体（跳过，只记范围）；
  - JavaDoc：挂在相邻声明前的 `/** … */`，取首行与 `@param`（可选）。
- 不解析：方法体逻辑、泛型通配符、lambda、switch、内部类深度（内部类可以作为独立类型登记，用于 DTO）。
- 注解参数解析：字符串/字符串数组/枚举名/布尔/数字/`Class` 引用/`static final String` 常量（在同文件或 import 的类里查）。解析不了就留 `{{name}}` 占位。

### 6.3 端点识别（`spring.rs`）

- 类级：`@RestController` 或 `@Controller` + `@RequestMapping`；类级 `value/path` 作为前缀（可多值）。
- 方法级：`@GetMapping` `@PostMapping` `@PutMapping` `@DeleteMapping` `@PatchMapping` `@RequestMapping`。
  - `@RequestMapping` 无 `method` 时按 "GET"（MVP）。
  - 多路径生成多个 Endpoint（id 后缀序号）或多个 path（模型里 `paths[]` 多个，UI 显示第一个并允许切）。
- 拼接：`normalize(classPrefix + "/" + methodPath)`，处理 `//`、尾部 `/`；类级无路径则无前缀；方法无路径 → `/`。
- 一个类多个方法 → 一个类节点下多条；`@Deprecated` 标记。
- 摘要：方法 JavaDoc 第一行 > `@Operation(summary)` > `@ApiOperation(value)` > 空。
- 排除：类上 `@Controller` 且方法无 Mapping 的不算；`@FeignClient` 等不算（P2）。

### 6.4 参数解析规则

| Java 写法 | location | required | 说明 / value 来源 |
|---|---|---|---|
| `@PathVariable("id") Long id` / `@PathVariable` | path | true | 名称 = 注解值 或 参数名；路径中 `{id}` 对应 |
| `@RequestParam("q") String q` | query | `required=true`（默认） | `defaultValue` 非空 → required=false 并填默认值；`Optional<T>` → false |
| `@RequestParam`（无值） | query | 同上 | 名称 = 参数名 |
| `@RequestHeader("X-Token")` | header | 同规则 | |
| `@CookieValue("JSESSIONID")` | cookie | 同规则 | |
| `@RequestBody OrderDto dto` | body | true | DTO → JSON 模板（§6.5）；`Optional<T>` → false |
| `@RequestBody Map<String,Object>` / `Object` | body | true | 模板 `{}` |
| `@RequestPart("file") MultipartFile` | body(multipart) | P1 | MVP 仅记录、UI 标注暂不支持发送 |
| `@ModelAttribute User u` / 无注解的 POJO 参数 | query | false | 展开为字段（P1；MVP 显示为一条 "对象参数"） |
| 无注解简单类型（`String`,`Long`,…） | query | false | Spring 会当请求参数；MVP 视为可选 |
| `MultipartFile` | — | — | P1 |
| `HttpServletRequest`/`HttpServletResponse`/`Principal`/`BindingResult`/`Errors`/`Model`/`@AuthenticationPrincipal` | — | — | 忽略 |
| `Pageable`/`Sort` | query | — | P2（生成 `page,size,sort` 建议） |
| `@RequestParam Map<String,String>` | query | false | P2 动态键；MVP 忽略注释提示 |

Swagger 辅助（P1，代码里预留读取）：`@ApiParam(value, required, example)`、`@Parameter(description, required)`、`@ApiOperation(value)`、`@Schema(description, example)`、`@NotNull/@NotEmpty` → required、`@JsonProperty("x")` → 字段名、`@JsonIgnore` → 跳过。

类型 → 编辑器类型（`kind`）映射：`String/CharSequence/Character → string`；`int/long/short/byte/Integer/Long → integer`；`float/double/BigDecimal → number`；`boolean/Boolean → boolean`；`LocalDate/LocalDateTime/Date/Instant/ZonedDateTime → string (日期示例)`；`enum → string（枚举值列表）`；`List/Set/数组 → array`。

### 6.5 DTO → JSON 模板（`dto.rs`）

- 类型索引：全项目类名 → (文件、类定义)，同包优先、`import` 匹配，简单名唯一时解析，冲突则不展开。
- 字段：实例字段（跳过 `static/transient`），按声明顺序；父类字段（一层为限）合并；`@JsonProperty` 改名；忽略 `@JsonIgnore`。
- 递归：最大深度 3（可配），循环引用检测（出现过的类型不再展开，用 `{}`）。
- 值生成：`String → ""`，数值 `→ 0`，布尔 `→ false`，日期 `→ "2026-01-01"`，枚举 → 第一个常量，对象 → `{}`，集合 → `[]` 或 `[元素模板]`（是否放一个元素作为设置项，默认 `[]`，怕误导用户发送空集合；MVP 默认 `[]`，文档注明）。
- `Map<K,V>` → `{}`；`Optional<T>` → T 的模板；泛型 `Result<T>`/`Page<T>` 这类只展开实际类型参数能解析的部分。
- 输出：`BodySchema.example` 作为 Body 文本框初值（2 空格缩进），同时保留字段元数据供"加字段/必填标记"（P1 可做字段勾选回填）。

### 6.6 分组、排序与搜索

- 树：`模块（可选）→ 包（点分路径可折叠）→ 类文件（含类名 + 中文摘要）→ 接口（方法徽章 + 路径 + 摘要）`。
  - 用户要求"按类文件分组"：**类文件图标节点为固定层级**；如果项目只有一个模块，模块层可隐藏（设置项）。
  - 排序：包名字典序 → 类名字典序 → 路径字典序。
- 搜索：过滤框按 路径 / 类名 / 方法名 / 摘要 子串匹配（大小写不敏感）；命中时保留祖先路径。顶部显示 `Find N APIs`。
- 状态：`GET` 绿、`POST` 橙、`PUT` 蓝、`DELETE` 红、`PATCH` 青（与截图配色一致）。

---

## 7. 请求发送设计（`http.rs`）

### 7.1 构造 URL

1. 基础：`env.base_url.trim_end('/') + path`（path 已以 `/` 开头）。
2. 路径变量：`{name}` 用 Path 行的值替换（URL 编码，`/` 也编码）；未填则保留 `{name}` 并在 UI 标红。
3. Query：取 `enabled && name != ""` 的行，`name=encode(value)`，`?` 与 `&` 拼接；值支持 `{{var}}`。
4. 变量替换：`{{name}}` 在 base_url、URL、Query、Header、Body 中统一替换（先环境变量，后 Path 行值，再全局内置 `{{now}}` 等 P2）。未定义的变量保留原样并提示。
5. URL 整体已是 `http(s)://` 时不再拼 base_url（允许"绝对 URL"直接发送）。

### 7.2 请求头与 Body

- Header 顺序：默认头（`Accept: */*`、`Content-Type: application/json` 当有 body）→ 环境公共 Header → 接口解析出的必填 Header → 用户手工行。同名后者覆盖前者，UI 行上有 `enabled`。
- Body：`body_kind = json | text | none`；JSON 默认 format 2 空格。UI 直接是 textarea，发送前不做严格校验（JSON 语法错提示，允许原样发）。
- Cookie：`Cookie` 头由 Cookie 行拼成；请求里已显式有 Cookie 头则以显式头为准。

### 7.3 发送

- 默认：`host::fetch(fetch_request{ method, url, headers, body: Option<Vec<u8>>, timeout_ms })`。
- 计时：发送前后（WASI 时钟）取 `Instant`，算 elapse（不含 UI 渲染）。
- 响应：`status`、`headers`（保留顺序，同名合并显示）、`body bytes`。
  - Content-Type 含 `charset`：按 charset 解码；无 charset 时：JSON 按 UTF-8，其余尝试 UTF-8，失败则显示 hex 预览（MVP 只做 UTF-8 + 乱码替换）。
  - JSON 美化在页面做（`JSON.parse/stringify`），失败则原文。
  - 大小上限：若 body 被平台截断，UI 标注 `(truncated at N MiB)`。
- 错误分类与提示：
  - `denied`（无 net 权限）→ 提示"当前主机未授权 / 明文 HTTP 受限"，给"去插件权限批准"引导（`host::settings`/权限页由宿主引导，或提示到设置里开启 curl 发送）。
  - 超时 / 网络错误 / 非法 URL → 红色错误块，保留上一次响应。
  - 空 URL / 未选接口 → 就地提示。
- 安全：不在日志里打印 Authorization/Cookie 头；不上传任何数据到第三方。

### 7.4 明文 HTTP 支持（按评审结果实现）

**已确认采用方案 C**：默认 `fetch`（`net:ask`），失败时自动尝试 `curl` 兜底（`process:curl` 为可选能力，需用户授权）；请求里可显式指定 `transport = auto | fetch | curl`。`curl` 命令行（已实现）：

```
curl.exe -sS -o <tmpbody> -D <tmphead> -w "{\"time\":%{time_total}}" -X <METHOD> ^
  -H "Name: Value" --data-binary @<tmpbody-in> --max-time <N> <URL>
```

- 临时文件放 `host::fs::plugin_dir()`（私有目录，当前 API 1.3+，无需授权）。
- 走 `process:curl` 时进程由宿主启动并固定程序哈希，改路径会被拒；解析 stdout 的 `-w` 与头文件。

---

## 8. 环境管理（`envs.rs`）

### 8.1 模型

```json
{
  "id": "local", "name": "本地",
  "baseUrl": "http://localhost:8080",
  "headers": [{"name":"Authorization","value":"Bearer {{token}}","enabled":true}],
  "variables": [{"name":"token","value":""}]
}
```

- 初始默认环境：`本地`（若能从项目 `application.properties` / `application.yml` 读到 `server.port`、`server.servlet.context-path`，P1 自动推导 `http://localhost:{port}{ctx}`，否则 `http://localhost:8080`）。
- 可以建多个：`本地 / 测试 / 预发`，下拉切换。
- `{{var}}` 变量可被 `baseUrl`、Header、URL、Query、Body 引用；支持在环境编辑面板增删。
- 变量也可放 `{{baseUrl}}`、`{{token}}` 等。

### 8.2 持久化

- 全部存 `host::storage`，按项目根路径哈希分 key：
  - `apiclient.envs.<hash>` → 环境数组（含 id 顺序）
  - `apiclient.active.<hash>` → 当前环境 id
  - `apiclient.drafts.<hash>`（P1）→ 每个接口最近一次请求草稿
- 环境配置支持 **全局 + 项目覆盖**（已确认，见 §8.4）；当前激活环境按项目记录。
- 环境修改以 `set` 写入（64 MiB 限制远够）。
- 版本升级：`schemaVersion` 字段，读到旧版本做迁移。

### 8.3 交互

- 顶部下拉：显示当前环境名；菜单：列出环境 + "管理环境…"。
- 管理面板（弹窗/内嵌）：增删改名、base URL、公共 Header（表格）、变量（表格），保存/取消。
- 切换环境后：
  - 已打开的接口草稿：URL 的 `{{baseUrl}}` 立刻按新环境渲染（草稿只存模板不存最终 URL，避免切换后失效）；
  - 已填的 Query/Header/Path 保留；
  - 当前环境立即持久化。

### 8.4 全局环境 + 项目覆盖（已确认）

- **全局环境库**：所有项目共享的一套环境（如 `本地 http://localhost:8080`、`测试 http://测试网关`、`预发 https://…`），存 `storage` 的全局 key：
  - `apifire.envs.global` → 全局环境数组
- **项目覆盖**：每个项目可以：
  1. 覆盖某个全局环境的字段（改 baseUrl / 加项目专属 Header / 改变量值），不改动全局定义；
  2. 新建项目专属环境（不出现在其它项目）；
  3. 选择当前激活环境（按项目记录在 `apifire.envs.project.<projectHash>` 文档的 `active` 字段）。
- **合并规则**（按环境 `id` 对齐，项目优先）：
  - `baseUrl / headers / variables` 按字段覆盖：项目里非空字段覆盖全局同名字段，未设置的沿用全局；
  - 项目专属环境与合并后的全局环境一起出现在下拉里，项目专属带 `项目` 标记，覆盖过的带 `已覆盖` 标记；
  - 删除：删项目覆盖 = 恢复全局；删全局环境 = 所有未覆盖它的项目同步消失（项目里覆盖过的保留为项目专属）。
- **存储 key**：
  - `apifire.envs.global`、`apifire.envs.<projectHash>`（只存 override / 新增项）、`apifire.active.<projectHash>`
  - 合并逻辑放 `envs.rs` 纯函数：`merge_envs(global, project_overrides) -> Vec<EffectiveEnv>`，便于单测。

---

## 9. UI 设计（对应截图）

```
 ┌────────────────────────────────────────────────────────────────┐
 │ API Client   [⟳] [搜索框] [折叠] [⚙]                [默认环境 ⌄] │
 ├─────────────────────────────┬──────────────────────────────────┤
 │ Find 151 APIs               │ [GET▾] [http://localhost:19037/api/…] [发送]│
 │ ▾ rtm-module-train          │ ┌ Header Query Path Body Cookie ┐ │
 │   ▾ com.rtm.train.modules   │ │ ☑ 参数名 参数值 类型 必填 描述 🗑 │ │
 │     ▾ companycalendar       │ │ ☑ dayType  ""  string ☑ 日类型… │ │
 │       ▾ controller          │ │ …                                  │ │
 │         ▾ CalendarController│ └──────────────────────────────────┘ │
 │           G /calendar/list  │ ┌ Response ────────────────────────┐ │
 │           G /calendar/world…│ │ 200  32ms  1.2KB  [复制]          │ │
 │           P /calendar       │ │ { "code": 0, "data": … }          │ │
 │         ▸ devopspush        │ └──────────────────────────────────┘ │
 └─────────────────────────────┴──────────────────────────────────┘
```

- 左树（宽 300~380px，可拖）：滚动区 + 过滤框；每行 hover 显示"跳源码"图标；双击跳转。
- 右上条：方法下拉、URL 输入（可编辑，支持 `{{var}}`）、环境中显示、发送按钮（发送中禁用并显示 spinner）。
- 参数区页签：`Header | Query | Path | Body | Cookie`：
  - 表头与截图一致：复选框、参数名、参数值、类型、是否必填、描述、删除；值单元格可编辑；必填项默认勾选且不可取消勾选（可在设置里允许）。
  - 底部 `+ 添加参数`；行删除按钮。
  - `Body` 页签为 textarea + 格式化按钮 + 类型下拉（json / text / none）；DTO 模板预填；`必填` 标记。
  - `Cookie` 页签：名称/值两列（或同表结构）。
- 响应区页签 `Response`：状态码徽章（2xx 绿/3xx 蓝/4xx 橙/5xx 红）、耗时、大小、复制按钮；子页签 `Body | Headers`。
- 空状态：未打开项目 / 未发现 Spring 接口（给出提示与刷新按钮）。
- 主题：全部使用 `--openidea-*` 变量（暗色截图风格），随主题切换。
- 交互细节：
  - 首次选接口：URL 用 `{{baseUrl}}` + 路径（或按当前环境展示完整 URL，切环境时重新渲染；设计为"草稿模板 + 环境渲染"两态，见 §8.3）。
  - 切换接口时若当前草稿未发送且被修改过，不询问（MVP 直接替换，P1 可加"保留草稿"）。

---

## 10. 前后端消息协议（`web` ↔ 插件）

页面 → 插件（`openidea.postMessage(JSON.stringify(msg))`）：

```jsonc
{"type":"ready"}
{"type":"scan"}                              // 手动刷新
{"type":"getEnvs"}
{"type":"saveEnv","env":{…}}                 // 新增/修改（含 id 则更新）
{"type":"deleteEnv","id":"…"}
{"type":"switchEnv","id":"…"}
{"type":"openEndpoint","id":"…"}             // 生成 RequestDraft
{"type":"send","draft":{…}}
{"type":"openSource","endpointId":"…"}       // 可选：跳源码
{"type":"copy","text":"…"}                   // 可选：复制
```

插件 → 页面（`host::post_view_message("api", json)`）：

```jsonc
{"type":"tree","modules":[{…}],"count":151,"stale":false}
{"type":"envs","envs":[…],"active":"local"}
{"type":"draft","endpoint":{…},"draft":{…}}   // 含 URL 模板与参数行
{"type":"response","requestId":"…","status":200,"timeMs":32,"size":1234,
 "headers":[…],"body":"…","bodyKind":"json","truncated":false}
{"type":"error","requestId":"…","code":"denied|timeout|http|other","message":"…"}
{"type":"status","text":"扫描中…"}           // 顶部状态提示
```

- 每个请求带 `requestId`（页面生成），插件回包原样带回，防止乱序。
- 所有消息 `type` + 字段 JSON；`protocol.rs` 用 serde 枚举反序列化，未知 type 忽略并记日志。
- 页面与插件代码不共享内存，`handle` 里只做快速分发；扫描/发送放 `host::begin_task` 后台线程/任务（实现时确认 `begin_task` 回调内的安全边界）。

---

## 11. 插件清单草案（plugin.toml）

```toml
id = "apifire"
name = "ApiFire"
version = "0.1.0"
description = "Scan Spring endpoints from Java Maven projects, send HTTP requests, manage environments."
authors = []
categories = ["tools", "frameworks"]
engines.openidea = "^1.19"
wasm = "dist/plugin.wasm"
activation = ["on-view:api", "on-command:*"]

[capabilities]
required = ["project.read", "storage", "events"]
optional = ["clipboard", "net:ask", "process:curl"]   # net:ask 用于任意 https/loopback；curl 为可选发送方式

[[contributes.views]]
id = "api"
title = "ApiFire"
icon = "plugin"
location = "right"
web = "web/index.html"

[[contributes.commands]]
id = "open"
title = "ApiFire: Open"
category = "ApiFire"

[contributes.settings]
schema = "settings.schema.json"
```

> 说明：`net:ask` 放在 optional 也可，用户首次发请求时会被询问；若放 required 则安装页直接列出。MVP 建议 required，减少"发送时才发现没权限"的困惑；`process:curl` 保持 optional。

设置项（`settings.schema.json`）草案：

| key | 类型 | 默认 | 说明 |
|---|---|---|---|
| `timeoutMs` | number | 30000 | 请求超时 |
| `dtoDepth` | number | 3 | DTO 展开深度 |
| `transport` | enum(`fetch`,`curl`) | `fetch` | 发送方式（curl 需 `process:curl`） |
| `showModule` | boolean | true | 树是否显示模块层 |
| `autoContextPath` | boolean | true | P1：从 application.yml 推导 baseUrl |

---

## 12. 安全与边界

- 只读 `project.read` 覆盖的 .java/pom/yml；不写项目；不启外部进程（除可选 curl）。
- 请求只发往用户点击发送的那个 URL；变量替换在本地完成。
- 不把 Header/Cookie 写日志；`storage` 里不存用户填写的 Authorization 值以外的敏感数据（可选：环境变量值存 storage 明文——提示用户；P2 可接 `secrets`）。
- 页面沙箱本身无网络，所有网络在宿主按能力放行，权限点清晰可审。

---

## 13. 里程碑（建议）

| 阶段 | 内容 | 预估（人日） |
|---|---|---|
| M0 骨架 | 插件脚手架、Web View 渲染、消息通道、storage 读写、`plugin.toml` 能力 | 1~2 |
| M1 扫描 | 文件/模块发现、Java 词法与声明解析、Spring 映射、树渲染、搜索、跳源码 | 3~4 |
| M2 请求 | 参数解析（含 DTO→JSON 模板）、草稿模型、URL/编码/变量替换、`host::fetch`、响应渲染、错误处理 | 3~4 |
| M3 环境 | 环境 CRUD、切换、storage 持久化、环境 Header/变量、默认环境推导（application.yml） | 1~2 |
| M4 打磨 | 主题、空状态、性能缓存、设置页、测试夹具、可选 curl 兜底（P1） | 2~3 |

合计约 **2~3 周**（单人；不含评审与联调，实际以你的节奏为准）。建议 M0+M1 先出可演示版本（能扫描树 + 点接口看到参数），再做 M2+M3。

---

## 14. 验收标准与测试

**功能验收（用样例 Spring Boot 工程）**

1. 项目含多个 Controller（不同包、`@RequestMapping` 类前缀、`@GetMapping/@PostMapping/@RequestMapping(method=…)` 多方法、`@PathVariable`、`@RequestParam(required=false, defaultValue=…)`、`@RequestBody` DTO 含嵌套/List/枚举/日期）：
   - 树出现所有接口，按类分组，数量正确；搜索、折叠正常；双击跳源码到方法行。
   - 选中接口，参数表出现 Path/Query/Header/Body，必填/默认值正确，DTO 模板 JSON 字段正确（含 `@JsonProperty` 改名、嵌套两层、枚举示例）。
2. 本地起 Spring Boot 服务：
   - 点"发送"收到 200，显示耗时、响应头、JSON 美化；GET/POST/PUT/DELETE 均正确。
   - 修改 Query/Body 值后再发，服务端确实收到新值。
3. 环境：新建"本地"和"测试"两个环境（不同 baseUrl），切换后 URL 变化，发送打到对应端口；重启 IDE 后环境仍在。
4. 权限：新主机 https 首次发送触发 `net:ask` 允许/拒绝流程；拒绝后显示明确错误。

**单元测试（Rust，`cargo test`）**

- `fixtures/` 放 3~5 个 Java 文件（纯 WebMVC、带 DTO、含多路径/多方法、带 Swagger 注解、带 JavaDoc），断言解析出的 endpoint 结构 JSON。
- DTO 模板生成：嵌套/循环引用/泛型/枚举/Map/日期。
- URL 构造与编码：`{{var}}` 替换、path 编码、query 合并、绝对 URL 直发。
- 环境存储序列化、旧版本迁移。
- Web Host Mock：需要验证的宿主调用用 SDK `MockHost` 的可用部分；网络调用无法 mock 的部分用构造层纯函数测试。

---

## 15. 风险与备选

| 风险 | 影响 | 应对 |
|---|---|---|
| Java 源码解析不完整（继承/泛型/常量表达式） | 参数或路径漏识 | 明确 MVP 规则；解析失败降级为"未知类型"/占位；P1 补 |
| 明文 HTTP 非 loopback 被 `net:ask` 拒 | 内网 http 环境发不出去 | 评审选 D（curl）或 B（manifest 固定 host） |
| Web View 无按需网络/存储 | UI 状态丢失 | 所有状态经插件 storage；页面只用内存状态 |
| 大项目扫描慢 | 打开工具窗卡顿 | 预过滤 + mtime 缓存 + 后台任务 + 增量 |
| 多窗口不同项目 | 状态串项目 | storage key 带项目根；消息带 window/project 上下文 |
| 插件 API 细节（view-provider 能否在 handle 里长时间阻塞） | 无响应 | 使用 `begin_task` 或异步发送 + post_view_message，实现前做小验证 |

---

## 16. 已确认的决策 / 待定

### 16.1 已确认（2026-12-17 评审）

| # | 决策 |
|---|---|
| 1 | 插件名 **ApiFire**，工具窗标题 `ApiFire`，位置**右侧** |
| 4 | MVP 包含 DTO → JSON Body 模板 |
| 5 | 环境：**项目按项目隔离，但支持全局环境库；项目可覆盖全局配置**（详见 §8.4） |
| 6 | 历史记录、草稿保存**不进本期**（P1） |
| 7 | 接口双击**跳源码**进 MVP |

### 16.2 已确认（补充）

| # | 决策 |
|---|---|
| 2 | 明文 HTTP：**方案 C** —— fetch（`net:ask`）默认，失败自动尝试 curl 兜底（`process:curl` 可选授权），发送方式 auto/fetch/curl |
| 3 | UI 技术栈：**方案 B** —— Vite + Vue3 + TypeScript，构建产物在 `web/` |

> 实现状态：M0–M3 已完成首版（Rust 扫描/解析/DTO/环境/发送 + Vue 页面），已 link；待 IDE 内实机验证与迭代。

---

### 附：参考插件证据（本机分析记录）

- `Apipost-idea-plugin-v2/lib/instrumented-Apipost-idea-plugin-v2-1.0.25.7.jar`（487 个条目）内的 `META-INF/plugin.xml`：功能描述（本地调试、树形展示、搜索注释、Host/Header、Swagger 2/3、JavaDoc）与 action 注册（`ApipostGroup`、`Toolkit.GotoServiceV2`、`Class2JSONAction`、上传 `ApiPostUploadAction`）。
- `cn/apipost/utils/scanner/framework/Spring.class`、`utils/parser/{ApiParser,SwaggerParser,RequestParser,DocCommentParser,KernelParser}.class`、`entity/v8/V8Api*.class`、`entity/storage/LocalEnvStorage$LocalEnv.class`、`entity/EnvDTO.class`、`entity/V8Request.class`（javap 字段结构见 §2.2）。
