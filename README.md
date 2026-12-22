# ApiFire — OpenIDEA 插件

扫描 Java Maven（Spring / Spring Boot）项目里的 HTTP 接口，按 Controller 类分组；自动解析路径/查询/参数/请求体（DTO → JSON 模板）；真实发送 HTTP 请求并查看响应；环境管理（全局环境库 + 项目覆盖）。

- 平台：OpenIDEA 0.1.56，插件 API 1.19（SDK `v0.1.56`）
- 插件 id：`apifire`（源码目录仍叫 `postapi`，不影响插件 id）
- 工具窗：右侧 **ApiFire**
- 设计文档：[DESIGN.md](./DESIGN.md)

## 目录

```
plugin.toml          # 清单：视图、命令、能力
src/
  lib.rs             # Plugin + Views（消息协议、扫描调度、发送）
  java.rs            # 轻量 Java 词法/声明解析（注解/字段/方法/参数）
  spring.rs          # Spring 注解 → Endpoint（路径/方法/参数/必填/默认值）
  dto.rs             # DTO → JSON 示例（嵌套/泛型/枚举/@JsonProperty）
  scan.rs            # 项目扫描（*.java、pom.xml 模块）
  envs.rs            # 环境：全局库 + 项目覆盖 / 项目专属
  http.rs            # 发送：host::fetch，失败自动 curl 兜底
  model.rs           # 数据结构与 JSON 形态
web-src/             # Vue3 + TypeScript + Vite 源码
web/                 # 构建产物（由 openidea-plugin build/check 一起打包）
```

## 构建

```powershell
# 前端（Vite + Vue3 + TS）
cd D:\tools\openidea\plugins\postapi\web-src
npm install            # 首次
npm run build          # → ../web

# 插件 wasm + 校验
cd D:\tools\openidea\plugins\postapi
openidea-plugin build
openidea-plugin link .          # 开发用：挂进 IDE；重启 IDE / 打开 设置›插件 生效
```

需要 Rust 工具链（`D:\tools\rust`，默认 gnu 工具链 + mingw 链接器）与 `wasm32-wasip2` target。

## 在 IDE 里使用

1. 重启 OpenIDEA（或 `设置 › 插件` 让它重新加载）；
2. `设置 › 插件` 里找到 **ApiFire（linked）**，确认能力：
   - 必需：`project.read`、`storage`、`events`
   - 可选：`clipboard`（复制）、`process:curl`（curl 发送）、`net:localhost`、`net:127.0.0.1`（让 fetch 访问本机服务）
   - 不再申请 `net:ask` 和 `net:*.sany.com.cn`：面板消息属于无人值守调用，`net:ask` 从来不会弹窗；curl 侧 Host 由 `process:curl` 覆盖，所以按域名声明 fetch 权限没有实际收益（这台机器上 fetch 还会被终端安全软件拦截）。其他主机仍按上面的规则走 curl 兜底。
3. 打开右侧工具窗 **ApiFire**，点 **⟳ 刷新** 扫描当前项目的接口；
4. 点接口 → 自动填充参数/URL/Body → 点 **发送**；第一次打开面板时下方编辑区默认就是一个空白的外部请求，可直接粘贴/输入任意 URL 发送（无需先选接口，方法可任选 GET/POST/PUT/DELETE/PATCH/HEAD/OPTIONS，仍受环境 Header/变量与权限规则约束）；**发送**按钮右侧的 **＋** 菜单有两个入口：**新建空白请求** 与 **导入 cURL（bash）**。后者把浏览器开发者工具「复制 → 复制为 cURL (bash)」的文本粘贴进来，自动解析并填入 Method、URL、Query 参数、Headers、Cookie 以及 JSON / `application/x-www-form-urlencoded` / `multipart/form-data` Body（multipart 的文件内容无法从文本还原，需在 Body 页重新选择文件）；
5. 右上 **环境** 下拉切换；下拉项带来源标记（全局 / 覆盖 / 项目 / 自动）。**⚙ 环境** 打开环境管理，已拆成两个页签：
   - **本项目**：列出当前项目可用的全部环境，并标明来源；可「设为当前」。全局继承的环境可「创建本项目覆盖」；已有覆盖可「编辑覆盖 / 恢复全局」；项目独有环境可「编辑 / 删除」；自动本地环境不能直接写回全局库，可「自定义为项目环境」后保存到本项目。
   - **全局库**：只管理所有项目共享的环境，可新建、编辑、删除；删除全局环境时，当前项目已有的覆盖会保留为项目环境，其他项目中遗留的覆盖也会作为项目环境继续可用。
   - 编辑器只有一种明确的保存目标：在哪里打开就保存到哪里（「保存到：本项目」或「保存到：全局库」），不再同时提供两个保存按钮；覆盖是整份替换，只影响当前项目，不修改全局环境；删除和恢复全局都有二次确认。
   - **项目变量**：「本项目」页签顶部可配置每行一个 `name=value` 的项目变量（保存在当前项目，随项目切换）。可用于环境 Base URL、公共 Header、环境变量值，以及请求 URL / Query / Header / Cookie / Body 中的 `{{name}}` 占位符；同名时项目变量优先于环境变量，未定义的占位符保持原样（发送时如 URL 仍有未解析变量会直接提示）。
     - 典型网关场景：全局 UAT 环境 Base URL 写 `https://nslink-uat.sany.com.cn/gateway/{{projectPath}}/`，每个项目在「项目变量」里只写 `projectPath=equipapp`（以及其他项目各自的路径前缀）；全局 Header / 变量只需维护一份。全局本地环境仍保持 `http://localhost:8080/`，不引用 `projectPath`，并按项目 Spring 配置自动调整端口/context-path。
6. 界面布局对齐 Apipost 参考：上方接口树（模块 › 包 › Controller › 接口，**默认全部折叠**，搜索时自动展开匹配项），下方请求编辑区（Header / Query / Path / Body / Cookie / Response 标签），中间分隔条可拖动；**单击接口填充面板，双击接口跳到源码**；路径和请求体使用打包进插件的 JetBrains Mono 字体；
7. 多项目：面板会定期向后端同步当前窗口所属的项目根目录，切换项目/窗口后自动重新扫描并刷新接口树；扫描索引按项目根目录分开保存。文件变更只做**增量更新**：`files-changed` 事件只按路径过滤并记录脏文件（不扫描），随后由面板的周期同步合并触发一次限频 flush——只重新解析改动过的 `.java` 文件，`pom.xml` 变化只重算模块归属，Spring 配置变化只刷新本地环境地址。DTO / 枚举 / 父类等类型声明有跨事件复用的内存缓存，并维护「类型 → 引用它的 Controller」反向依赖：改 DTO 或父类时只重算受影响的接口的 Body 示例，绝不全量重读项目；
8. 源码编辑器的 Spring 映射方法左侧有红色箭头（gutter-actions，Java；插件自带 `icons/api-arrow.svg` 红色 SVG，通过 `[[contributes.markerIcons]]` 声明）：点击会打开 ApiFire 面板，自动展开并定位到该接口，同时在下方填充发送面板（命令 `ApiFire: Debug Endpoint`，由 `gutter_actions` 按当前文档内容即时解析注解）。接口列表为紧凑行高且不可框选文字，双击仍跳源码。

### 发送权限说明

- **从 web 工具窗的 `postMessage` 发起的请求属于无人值守调用，IDE 不会弹 `net:ask` 授权框**（OpenIDEA 的 `runtime.rs` 把 `ViewEvent::Message` 标记为 `user_invoked = false`，`ask_net` 拿不到交互窗口就直接返回 denied）。所以等待或重启都不会出现弹窗，`netHosts` 也一直是空的。
- 因此 fetch 只对**清单里声明并已批准**的主机可用。本插件为常见的本机调试声明了可选的 `net:localhost`、`net:127.0.0.1`：在 `设置 › 插件 › ApiFire` 的权限列表里勾上对应项后，fetch 访问本机即可使用（明文 `http://localhost` 也由 `net:localhost` 覆盖，不需要 `net.http:localhost`）。
- 任意主机 fetch 被拒时走 **curl 兜底**：需要 `设置 › 插件` 里已勾选 `process:curl`。`自动` 模式下 fetch 被拒会立刻改用 curl；curl 成功时不会显示 fetch 的权限错误。
- 如果 fetch 报 `os error 10013`（WSAEACCES，“以一种访问权限不允许的方式做了一个访问套接字的尝试”），说明 Windows 防火墙/安全软件拦截了 `openidea.exe` 自己的出站套接字（不是插件没权限，也不是端口没起）；此时自动模式会改用独立进程 curl 发送，curl 通常能正常联网。想让 fetch 可用，在 Windows 防火墙里允许 `openidea.exe` 出站。
- 如果两者都失败，优先看 curl 的结果：`curl exit 7 / Could not connect` 是**连接被拒绝**，说明目标端口没有服务在监听（服务未启动或端口/Base URL 不对），与权限无关。若 curl 报 `process:curl is not granted`，去插件设置勾选它。
- `自动` 模式：所有地址（包括 `localhost` / `127.x` / `::1`）都**先走 fetch**；只有 fetch 被拒（主机未声明/未批准）或本机安全策略拦截 `openidea.exe` 的套接字（WSAEACCES 10013）时才改用 curl 兜底。连接被拒绝、超时、DNS 失败等真实网络错误直接用 fetch 的结果返回，不再重复尝试。curl 兜底访问本机地址时带 `--connect-timeout 0.2`，端口没起时约 0.2–0.3 秒返回。
- 发送时会启动 `host::begin_task`：Web 视图消息调用的默认 5 秒墙钟上限在任务存续期间放宽到 60 秒，因此慢接口不会被 IDE 在 5 秒处掐断；错误信息末尾会显示实际用时。
- 响应区只显示总耗时（`resp.timeMs`，插件侧墙钟时间）、大小和传输方式；curl 的分阶段耗时仍随响应返回，仅用于排查，不在界面展示。实测这台机器装了 ZtsmEnt（无边界安全系统防护），它会拦截 `openidea.exe` 自己的 socket（WSAEACCES 10013，fetch 失败）并对子进程启动/回收做安全介入，导致每次 `run_process` 多出约 3 秒。
- 想新增 fetch 主机（例如内网明文 `http://192.168.x.x:8080`）：在该插件的 `plugin.toml` 的 `[capabilities].optional` 里加 `net.http:192.168.x.x`，重新 `openidea-plugin build` 并在设置里勾选；否则直接用 curl。

## 当前范围与限制（v0.1）

- 只解析 Java（不解析 Kotlin）；Spring MVC 注解（`@RestController/@Controller` + `@RequestMapping/@GetMapping/@PostMapping/@PutMapping/@DeleteMapping/@PatchMapping`）；`@RequestMapping` 未写 method 时按 Spring 语义接受全部常用方法，类级 method/consumes/produces 会参与合并。
- 参数：`@PathVariable @RequestParam @RequestHeader @CookieValue @RequestBody`；`MultipartFile` / `Part` / `@RequestPart` 生成 file/form 参数；`@ModelAttribute` 和无注解对象会按字段展开为 Query/Form 参数；类级 multipart/form-urlencoded consumes 会把对应参数放入 Body；`List/数组` 类型的 Query/Form 值会按参数名重复发送（输入逗号分隔）。
- DTO：支持泛型参数替换（如 `PageRequest<QueryDto>` 会展开 `query` 的字段）、`extends` 继承字段、record、枚举、集合/Map、`@JsonProperty`、`@JsonIgnore`、简单字段初始值、深度 4。路径模板中的 `/{id:\d+}`、`/{id?}` 会规范成 `{id}` 方便替换。
- Body：JSON、纯文本/XML、`application/x-www-form-urlencoded`、`multipart/form-data`；multipart 可在界面选择文件（单个/总计 ≤5 MB，前端 base64 传给插件，由后端生成 boundary 和 body）；Content-Type 优先使用接口的 consumes。
- 暂不处理：SSE/WebFlux 流式响应、自定义组合映射注解、Controller 接口/父类上的映射继承、`@RequestParam Map`/`MultiValueMap` 展开、类级 `params/headers` 条件、XML/表单对象到 XML 的自动序列化、超过 5 MB 的文件上传、Feign、WebFlux 函数式路由。
- 环境：全局库（所有项目共享）+ 本项目覆盖/项目独有；当前环境按项目记录；全局环境未做覆盖时继承全局版本，覆盖后整份替换且仅当前项目生效。内置的「本地」环境（origin=auto）**始终存在并排在第一位**，无需在环境标签里单独配置：它自动读取项目 Spring 配置的 `server.port`/`context-path`，没有配置时回退 `http://localhost:8080`；任何手工配置的 `local`/`本地` 环境都会被这个自动版本替代。没有显式选过环境时，点击源码箭头或面板里的接口都默认打开本地环境。
- 大响应处理：OpenIDEA 的 web-view 消息上限为 8 MiB。后端推给界面前会把响应体截断到约 2 MB（按 UTF-8 字符边界截断）并标记 `truncated`，`size` 仍保留原始字节数。界面默认只渲染前 10 万字符（纯文本，不做 `<pre>` 高亮解析），超过时可点「显示更多」每次追加 20 万字符；超过 12 万字符的响应跳过 JSON 格式化与语法高亮。发送中会显示已等待秒数。若消息推送失败，后端会回传错误信息而不是让界面一直停在“发送中”。curl 增加了 `--compressed`：实测该 11.6 MB JSON 接口从约 8.1 秒降到约 3.9 秒。
- JSON 高亮：请求 Body（json 类型）用「高亮 `<pre>` + 透明文字 `textarea`」叠加实现可编辑高亮；响应 Body 是合法 JSON 时自动格式化并高亮；key / string / number / true,false,null / 标点分别使用 `--openidea-accent / --success / --warning / --info / --fg-muted`，跟随主题。非 JSON 响应按纯文本显示。超过阈值的大响应不做格式化/高亮，避免卡死界面。
- 界面配色全部改用 OpenIDEA 主题变量（`--openidea-bg/-bg-elevated/-bg-hover/-bg-selected/-bg-input`、`--openidea-fg/-fg-strong/-fg-muted`、`--openidea-border`、`--openidea-accent/-fg-on-accent`、`--openidea-danger/-warning/-success/-info`、`--openidea-font-ui/-font-mono/-font-size`），宿主切主题时 iframe 的变量会即时更新，面板不需要重载；固定色只作为变量缺失时的回退。接口路径字体仍优先使用内置 JetBrains Mono。面板主体（body/app/顶栏/状态栏/接口树/编辑区/标签/内容区/响应体与 Body 文本域）保持透明，由宿主工具窗 surface 绘制主题背景和背景图片（OpenIDEA 0.1.61 的 Appearance › Background Image › Apply to 为 surfaces 或 window 时会透出，与本机编辑器一致）。
- 本地环境端口/前缀：自动读取项目里的 Spring 配置 `server.port` 和 `server.servlet.context-path`（兼容 `server.context-path`、`server.servlet.contextPath`；`application.properties/yml/yaml` 优先，其次 `bootstrap.*`，跳过 `src/test`；支持嵌套 YAML、扁平 `server.port:`、单行 map、引号、`${X:default}` 默认值）。生成的 Base URL 形如 `http://localhost:端口/context-path`；没有配置时回退 `http://localhost:8080`。文件保存或重新扫描后会刷新环境地址。
- 发送：`host::fetch`（只对已声明/已批准主机）失败自动尝试 `curl`（需 `process:curl`）；自动跟随重定向，响应体有平台上限

## 测试

```powershell
cargo test --lib      # 17 个单测：Java 解析、路径拼接、DTO 泛型/继承、multipart、环境合并、curl/URL 解析、MockHost 扫描
```
