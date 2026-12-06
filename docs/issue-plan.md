# Issue #55 起的处理计划

> 状态：A、B 两组和 C 组第 1–4 批及 #63 全部已完成（2026-10-31）。#59 的从 URL 导入已作为 B3 完成，第 4 批的环境矩阵（D8）也已完成。G5、A11、F9b 已完成；其余未做的候选明确不做（2026-11-01）。Query、路径参数和请求头的类型、必填、format 和枚举已补上（数据模型编号 23），需求在 [parameter-types.md](./parameter-types.md)。每个 issue 单独提交，提交信息带 issue 编号。

> 2026-12-06：产品定位定为自托管的小团队协作，后续按文末“定位 D 之后的规划（2026-12-06）”一节的批次做；术语见根目录 [CONTEXT.md](../CONTEXT.md)，架构决策见 [adr/](./adr/)。

2026-10-25 把 [vicanso/cyberapi](https://github.com/vicanso/cyberapi/issues) #55 起的 issue 分了组：A 是 bug，B 是改动小、马上能做的优化，C 是要单独规划的功能。

## 已完成

| Issue | 改动 | 提交 |
|---|---|---|
| #55 | URL 框里打的 cURL 命令回车发送时，发往命令自己的地址 | f56f6a2 |
| #56 | “服务器反射”“获取 Schema”用正在输入的地址，地址为空时提示先填 | 162379f |
| #57 | 树形视图用完整的响应体（原来用的是文本视图截下的前 1 MB）；超过 `TREE_LIMIT`（16 MB）时说太大，不是 JSON 时换成响应的说法 | 66fc301 |
| #62 | DELETE 有 Body 标签并发送 body，body 为空时不发 body 和 Content-Type；cURL 命令的 body 方法不发送时保留并提示 | 8013268 |
| #72 | 事件流有 id 时多一列 ID；选中的事件显示 id 和 retry | 2c1da8c |
| #73 | gRPC 地址栏提示 `host:port`；gRPC 响应没有 Cookies 标签，Headers 叫元数据 | b486805 |
| #68 | 历史记录每条显示方法和路径；菜单说明选中会恢复请求（恢复本来就有，F7.10） | 46b885b |
| #64 | ⌘/Ctrl+F 搜索接口、⌘/Ctrl+L 跳到地址栏；树里 Delete（Mac ⌘⌫）删除、⌘/Ctrl+D 复制 | 65dd6dd |
| #67 | 模板函数 `uuid`、`random`、`randomString`、`now`、`hmacSha256`、`urlEncode` | d1b3849 |
| #65 | 首页（含空状态）“导入…”：导入的内容新建为项目，名称取集合自己的名字，项目打开、树加载完后导入 | aeed208 |
| #59 | YAML 写的 Swagger / OpenAPI 照 JSON 导入；剪贴板里的这种 YAML 也会预填（从 URL 导入推后） | 9192d62 |
| #63 | JSON 响应在 Pretty / Tree 视图用 JSONPath 过滤，开关在响应状态行，条件按接口记住；响应状态行另有搜索按钮，支持在响应体和原始报文中查找并修复 Ctrl/⌘+F 首字母被覆盖的问题 | 45415d1 |
| #58 | Details 显示实际发出的请求：每个请求头及其来源（含引擎加的），请求体，密钥打码可切换 | 13fc381 |
| #69 | 复制为 cURL、HTTPie、JavaScript fetch、Python requests、Go net/http（响应的 `>_` 菜单和接口树子菜单） | 98a24a1 |
| #70 | GraphQL：“格式化”也缩进查询（保留注释）；响应的错误位置标在查询里；浏览 Schema，点字段写进查询 | 7ba0e05、4c148ad、38e7c25 |
| #60 | 桌面版的代理：环境变量（默认）/ 在设置里填写（HTTP、SOCKS5，可带账号和绕过列表）/ 不使用；本机地址始终直连；bridge 始终直连 | 03da11a |
| #71 | 接口的“设置”标签：超时、HTTP 版本、跟随重定向、校验证书，各项默认跟随全局设置；没跟随的 302 提示里可直接打开它；数据模型编号加到 2 | 5916e78 |
| #66a | 接口的认证：继承 / 无 / Basic / Bearer / API key（请求头或查询参数），值可用模板函数，密钥打码；旧的 Basic 列表读成 Basic、不再写回；数据模型编号加到 3（目录 / 项目的认证与继承是 #66b） | 7235d85 |
| #66b | 目录设置（认证、请求头）和项目认证，接口选“继承”时按树从近到远取，认证标签说明来自哪里；各存储、同步、备份、导出、MCP 都带上；数据模型编号加到 4 | 420b28d、cce2ba0 |
| #61a | 命名环境的存储与规则：环境属于项目，变量可以放进某个环境，发送时当前环境的同名变量优先、其余用共用的；当前环境属于读者；各存储、同步、备份、MCP（`send_api` 可指定环境）都带上；数据模型编号加到 5（界面是 #61b） | c82de97 |
| #61b | 标题栏切换环境；变量弹窗分层显示（共用 / 各环境），就地新建、重命名、删除环境，列出被覆盖的共用变量；地址栏手写的 `{{NAME}}` 前缀移到选择器 | c330561 |

## 第 1 批：小而独立

### #67 更多模板函数（已完成）

加 `uuid()`、`random(min, max)`、`randomString(n)`、`now(format)`（ISO 8601 或自定义格式，UTC / 本地）、`hmacSha256(key, data)`、`urlEncode(text)`。

- 落点：`cyberapi_core::template`（求值）、`template_hints`（提示和选中后写入的内容）、两个 locale 的说明。
- core 没有时钟和随机源：随机数和本地时区偏移像 `Inputs.now` 一样由调用方准备好传进来（`Inputs` 加字段），测试里给固定值。
- `urlEncode` 复用 `send` 里的 `encode_uri_component`；HMAC 用纯 Rust 的 `hmac` crate（能编译到 wasm）。
- #48 之后未知函数会报错，新函数名不能和旧版写法冲突。

### #65 首页直接导入成新项目（已完成）

首页（含空状态）在“新建项目”旁加“导入…”，用导入内容新建一个项目，名称取集合自己的名字（Postman `info.name`、OpenAPI `info.title`、Insomnia 工作区名），取不到时让读者填。

- `ImportBundle` 加一个可选的名称，各格式的解析器填它。
- 新建项目走现有的新建流程：登录且选了团队时先在服务器创建再拉副本，然后按 `assign_ids` 写入。
- 导入弹窗预填剪贴板的规则不变：只在读者点开的那次读。

### #59 导入 YAML 的 OpenAPI（YAML 已完成，从 URL 导入推后）

`import::detect` 先试 JSON（错误信息更准），不是 JSON 再用 `serde-saphyr` 按 YAML 读成 `serde_json::Value`，后面的格式识别不变。

- 从 URL 导入推后：经 `HttpEngine` 取（桌面直连，网页经 bridge，受 `TargetPolicy` 限制），导入弹窗里文本是一个地址时提供“获取”。

## 第 2 批：看清发出去和收回来的

### #63 JSONPath 过滤响应（已完成）

响应体 Pretty / Tree 视图下方加过滤框（RFC 9535 JSONPath，用纯 Rust 的实现），只显示匹配的部分，结果是匹配值的数组；过滤条件按接口记住，属于读者自己（和 prefs 一样不进同步、不进备份）。

- 在完整响应体上过滤（同 #57，受 `TREE_LIMIT` 限制），解析放到后台，不卡界面。
- 过滤后的复制、保存是否用过滤结果，做之前定。

### #58 显示实际发出的请求（已完成）

Details 里加“请求”一节：最终的方法和 URL、实际发出的每个请求头（标出来源：全局请求头 / Cookie / 认证 / 默认）、模板求值后的 body。

- `HttpResponse` 加一个记录发出请求的字段，由 `cyberapi_service::send` 按 `PreparedRequest` 填（跟随重定向时记最后一跳）；旧的历史条目没有这个字段，按 `serde(default)` 读。
- 引擎自己加的头（`Accept-Encoding`，见 `cyberapi-http` 的 `native.rs`）也要算进去，否则和实际不符。
- `Authorization`、`Cookie`、API key 默认打码，点一下显示；body 的保存上限同 `HISTORY_BODY_LIMIT`。
- 网页版经 bridge 发送，`PreparedRequest` 在页面里就有，两端一样。

### #69 复制为代码（已完成）

`>_` 按钮和树的菜单从“复制 cURL”改为“复制为”菜单：cURL（默认）、HTTPie、JavaScript `fetch`、Python `requests`、Go `net/http`。

- 生成器放在 core，和 `curl::curl` 一样从 `PreparedRequest` 生成；multipart 和文件在各语言里的写法分别处理。
- gRPC 仍只有 grpcurl。

## 第 3 批：GraphQL 和网络

### #70 GraphQL：格式化、浏览 Schema、错误位置（已完成）

- 格式化查询：能完整解析时才格式化（写到一半的查询不动），缩进同 `format::JSON_INDENT`。
- 浏览 Schema：点“Schema：N 个类型”打开面板，列类型、字段、参数和说明（`graphql_schema` 已经取了 `description`），点击插入到光标处。数据来自 `WorkspaceState` 按 URI 缓存的 Schema。
- 错误位置：`graphql::response_errors` 已读出错误，再读 `locations` 的行列，在查询编辑器里标出来，参考请求体 JSON 错误标位置的做法。

### #60 代理（已完成）

设置里加代理：跟随系统 / 环境变量（`HTTP_PROXY`、`HTTPS_PROXY`、`ALL_PROXY`、`NO_PROXY`，默认）、手动（HTTP CONNECT、SOCKS5，可带认证和绕过列表）、不用代理。

- `NativeEngine` 每个请求自己建连接：HTTPS 走 CONNECT 隧道，HTTP 用绝对形式的请求行，SOCKS5 握手；DNS / TCP / TLS 分段计时经代理时的含义要重新定义并在 Details 说明。
- 只对桌面版有意义。bridge 要不要走出站代理是部署选项（命令行 / 环境变量），不是读者的设置，网页版设置里不显示。
- 客户端证书（mTLS）以后再说。

## 第 4 批：数据模型（#71、#66、#61）

三个都改请求或变量的数据模型，先一起设计，单独写一份设计说明再动手：见 [batch4-design.md](./batch4-design.md)，第 7 节的问题都按建议定了。

- 第一步（兼容准备，设计说明 §2.1）已完成：c134894；第二步 #71 已完成：5916e78；第三步 #66a 已完成：7235d85；第四步 #66b 已完成：420b28d、cce2ba0；第五步 #61a 已完成：c82de97；第六步 #61b 已完成：c330561。网页版还没有实际在用，此后不再为已发布的客户端做额外的兼容（设计说明 §2.1 末尾），Tauri 版的数据仍要能读。共同要顾及的：

- 旧版 Tauri 的库按原样打开：`api_settings.setting` 的 JSON 加字段要有默认值；新表只能追加到 `MIGRATIONS`（Turso）和 `migrations/{postgres,mysql}/`（bridge）。
- 服务器同步（`TreeStore::replace` 整份推送、`LocalItems::syncable`）、导出 / 导入（`import/own.rs`）、备份格式（`cyberapi_core::backup`）都要带上新字段，旧格式照常能读。
- 任何其他读者应该看到的修改都要加 `revision`。

### #71 单个接口覆盖超时、重定向、证书校验（已完成）

接口加一个“设置”标签（或弹出框），三项可分别覆盖，默认跟随全局设置。`ApiState` 发送时把接口的覆盖叠在 `SendPrefs` / 超时上；302 的提示改为指向这个接口的设置。

### #66 更多认证类型和目录级继承（已完成）

认证类型：无 / Basic / Bearer / API key（放请求头或 Query），密钥打码；接口可以选“继承目录 / 项目”，目录能设置认证（和请求头）。

- 现在 `HttpRequest.auth` 是 KV 列表、只用第一条作 Basic，要兼容读旧数据。
- 目录现在只有名称和子项，要有地方存目录的设置；继承按树从近到远取，由 core 算出。

### #61 命名环境（已完成；环境矩阵是 D8，已完成）

命名环境（dev / staging / prod…），工作区顶部切换并显示当前环境；自定义变量和全局请求头可以按环境取值。

- 现有数据的对应：同名的环境变量行各自成为该变量在一个环境里的值；当前“同名启用两条取第一条”的规则要换掉。
- 当前选的环境属于读者自己（prefs），环境的定义属于项目（同步、加 revision）。

## 第 5 批：0.3.0 之后，小而确定

来自 [feature-research-0.3.md](./feature-research-0.3.md) 第 6 节。不在 GitHub 上建 issue，进度只记在这里，提交信息写功能编号（F4、A1…）。每开始一项之前先和维护者确认范围。

| 编号 | 内容 | 状态 |
|---|---|---|
| F4 | 现有 issue 的遗留：#43 第 2 项（批量编辑的占位文字，Query 是 `page: 1`）79b1a76；#43 第 5 项（发送时上一份响应变暗）e2e8f4c；#51（响应区的“原始报文”标签页，像 `curl -v` 那样排版，规则是 `HttpResponse::exchange`）d77b7e4；#44：macOS 上放大后重开、还原、位置都正常，修了“窗口”菜单的缩放和最小化不起作用 6c20e88。Linux X11 上的还原尺寸没法在这里验证：GPUI 先按普通尺寸建窗口再立刻请求放大，有的窗口管理器会把放大后的尺寸当成普通尺寸；可以试的改法是 Linux 上先按普通尺寸打开、第一帧画完再放大 | 已完成（Linux 还原尺寸明确不做） |
| A1 | 声明式断言：接口的“断言”标签页，每行对显示的响应实时检查，失败时写出实际值；状态行显示通过几条，点它打开标签页（原想在响应区另加一个标签页，响应区的标签已经放不下，结果就写在编辑器里）；只在接口上，不从目录继承；数据模型编号 6；MCP 的 `get_api` 带上断言 a93243f、e62e454 | 已完成 |
| B3 | 从 URL 导入（#59 推后的一半）：导入框里是地址时“获取”，经服务层的 `fetch_text` 取回；重新导入时合并：弹窗里选“只添加新的”（默认）或“更新已有的”，按方法加路径对上 | 已完成：5edd405（从 URL 导入）、829eec1（合并） |
| B4 | 导入时带上认证和环境：Postman 请求 / 目录 / 集合级与 Insomnia 的 Basic、Bearer、API key，OpenAPI 的 `securitySchemes`（值留空）；Postman 环境文件、Insomnia 子环境成为命名环境。已定：项目已有认证时保留项目的；同名环境只补上没有的变量 | 暂缓 |
| C1 | 签名类认证（AWS SigV4、OAuth 1.0、Hawk、JWT、Akamai EdgeGrid） | 暂缓：每家的签名都有些不同，维护者决定先不做（2026-10-26） |
| C2 | Digest 认证：认证里多一种 Digest（接口、目录、项目都能设，两端都能用）；每次先发一次拿到 401 的质询，再签名重发，MD5、SHA-256 及其 -sess，qop=auth；不答 auth-int 时说明原因；复制为 cURL 写 --digest；数据模型编号 7 | 已完成 |
| D1 | `prompt()` 模板函数：`prompt(说明, 预填)`，发送前一个弹框问齐，同一个说明只问一次，取消即不发送；填过的按项目记到应用退出（不存盘），下次预填，复制为代码、获取 Schema、gRPC 反射也用它；MCP 的发送遇到它报错 | 已完成 |
| D2 | `env()` 模板函数（仅桌面）：`env(名称)` 先读进程自己的环境变量，没有的再读登录 shell 导出的（从 Dock 打开的应用也认得 `.zshrc` 里的），结果缓存，找不到时重读；没设置就不发送并提示；网页版和 bridge 上的 MCP 不读 | 已完成 |
| C5 | 客户端证书与自定义 CA（桌面）：设置的“请求”分区按主机配置客户端证书（`api.example.com`、`*.example.com`，可加端口；PEM 证书 + 私钥，或 PKCS#12 文件 + 密码）和额外信任的 CA（PEM），只存路径、每次发送时读取，不同步；bridge 的引擎不读这些文件；复制为 cURL 时带上 | 已完成 |

应维护者要求插进来的：

| 编号 | 内容 | 状态 |
|---|---|---|
| 修复 | 首页显示期间按 `SERVER_POLL` 重新列服务器项目、窗口获得焦点和点刷新按钮时也列：团队新加的项目、别人改的接口数不用离开首页就能看到 126b92b | 已完成 |
| G1 | 本机项目上传成服务器项目：卡片菜单“上传到服务器…”，选团队或个人空间；同一个 id，原地变成副本，历史、固定、环境选择都保留；项目里的设置菜单没有加入口 470de4a 及之后 | 已完成 |
| 修复 | 带 Touch Bar 的 Mac 上关闭窗口（如设置窗口）就崩溃（`_NSTouchBarFinderObservation invalidate` 抛 `NSRangeException`），zedis 同样。原因在 accesskit_macos 0.26.3，上游 PR #835 已修、发布在 0.27.2，但 GPUI 后端还用不上；先用 `patches/accesskit_macos`（0.26.3 加 #835 的修复）。用 Xcode 的 Touch Bar 模拟器复现并验证，细节见 `patches/README.md`。诊断开关 `CYBERAPI_NO_ACCESSIBILITY` 在 272d8c1 | 已完成 2403289 |
| #74 | 接口记住的 JSONPath 过滤在新响应上没有匹配时，Pretty 显示整个响应体、Tree 显示空：编辑器记下的“显示的是过滤结果”不对，过滤在后台跑完后 Pretty 不刷新。现在没有匹配时两个视图都显示完整响应体，状态行用警告色说明 a3d64d1 | 已完成 |
| #75 | GraphQL 格式化后光标回到开头，从 Schema 浏览器插入的字段写到了 `query` 前面。格式化后光标留在原来的词旁；插入的字段在选择集里就写在光标处，否则写在光标所在的选择集或第一个操作的末尾 57900fa | 已完成 |
| #76 | 接口“设置”标签里的超时没有说明：加上每项的说明，写超时和读超时相加是一个总限时 a6fbf82 | 已完成 |
| #77 | 复制为 JavaScript fetch 时带的 `Cookie` 头会被浏览器丢掉：在这个头上面加一行注释 f3e50af | 已完成 |

## 第 6 批起：其余计划中的功能

来自 [feature-research-0.3.md](./feature-research-0.3.md) 第 6 节；维护者要求不再逐项确认，需要定的写进那份文档第 9 节，按那里的默认做法做。顺序按投入从小到大，一项一个提交。C1 维护者决定不做。

| 编号 | 内容 | 状态 |
|---|---|---|
| B4 | 导入时带上认证和环境：Postman 请求 / 目录 / 集合与 Insomnia 请求 / 目录的 Basic、Bearer、API key、Digest；OpenAPI / Swagger 的安全方案成为项目认证（值留空）；Postman 环境文件、Insomnia 子环境成为命名环境。项目已有认证时保留项目的，同名环境只补没有的变量 | 已完成 |
| B2 | 导出 Postman Collection v2.1：目录层级、Query / 请求头（含关掉的）、各种请求体、各层认证；共用变量成为集合变量；自己的 Postman 导入能原样读回 | 已完成 |
| B1 | 导出 OpenAPI 3.0（YAML）：地址前缀变量的值或主机成为 servers，`{{id}}` 路径段成为路径参数，Query / 请求头带示例，请求体带示例和推断的 schema，目录路径成为 tag，认证成为 securitySchemes（不写值） | 已完成 |
| B5 | 导入 HAR（每个调用一个接口，跳过页面资源、非 HTTP 地址和重复的，多个主机时各一个目录）、Hoppscotch 集合 / 全部导出 / 环境（`<<var>>` 换成 `{{var}}`）、Bruno 单个 `.bru` 请求或环境文件、OpenCollection YAML（整份导出或单个请求；环境成为命名环境）；各层认证照 B4；`{{process.env.X}}` 换成 `{{env(X)}}` | 已完成 |
| B6 | 复制为代码加 Node axios、PHP Guzzle、Rust reqwest（blocking）、Java HttpClient、C# HttpClient、Swift URLSession；菜单分三组（命令行、脚本、编译型），cURL 仍在第一个；跟随重定向、不校验证书照设置写，Digest 在 Guzzle、.NET、URLSession 里写成库自己的应答，其余写一行注释。axios、reqwest、URLSession 的代码对本地服务器实际跑过 | 已完成 |
| D4 | 历史：每个接口保留的条数在设置的“数据”里改（5–100，默认 10，`SendPrefs.history_size`；`HistoryStore::add` 带上条数，bridge 限在这个范围里，旧页面不带时按 10）；项目的“最近发送”（`HistoryStore::recent`，最近 50 条、不带响应体；树面板的项目菜单和响应区的历史菜单里打开，点一条打开接口并显示那条响应）；“对比两条响应”按行对比响应体（`cyberapi_core::diff`，JSON 先缩进，未变的折叠，过长时只比前 20000 行） | 已完成 |
| A3 + A2 | 运行器：目录或项目菜单的“运行…”，按树的顺序串行发送，可带 CSV / JSON 数据每行一遍（列用 `{{value(列名)}}` 读），请求要的 prompt 在运行弹窗里一次填好；每条结束即显示响应、断言结果，汇总通过 / 失败（有断言按断言，没有时 4xx / 5xx 或 gRPC 非 OK 算失败），运行结束后点一条打开对应接口；关掉弹窗即停止；发出的请求照常记进历史，运行结果不存。提取（`HttpRequest.extractions`，数据模型编号 8）写在断言标签页下面，只在一次运行里有效，后面的请求用 `{{value(名称)}}` 读（也作地址前缀的 `{{名称}}`）。规则在 `cyberapi_core::run` / `assertions::extract`，运行在 `cyberapi_service::run` | 已完成 |
| A4 | 命令行 `cyberapi-cli run`（新的 bin crate `crates/cyberapi-cli`，不依赖 GUI）：读项目文件（自己的导出保留 id，其他能导入的格式也行），项目放在内存里，不碰本机库也不连 bridge；`--env` / `--env-file` / `--var` / `--data` / `--prompt` / `--folder`，`env()` 读进程的环境变量；每条结束打印一行和没通过的原因，`--junit` 写 JUnit XML，退出码 0 / 1 / 2。还没有安装包，从源码构建（`make cli`），见 feature-research §9 | 已完成 |
| F2 | 命令面板：任何页面按 ⌘/Ctrl-K（网页版在 Windows / Linux 上 Ctrl-K 被浏览器占用，快捷键一览不列）；查找任意项目里的接口（当前项目的立即可用，其他项目按最近修改读最多 50 个）、项目、环境（切换）和命令（新建、导入、运行、最近发送、环境变量、返回项目、设置、Cookie、快捷键）；↑↓ 移动、回车选中。打开别的项目的接口时，项目打开并读完读者状态后再选中（`AppState::open_at` → `WorkspaceState::select_when_loaded`） | 已完成 |
| F3 | 说明与示例：接口的“说明”标签页（纯文本，Markdown 原样显示；示例列表，点开看响应体，可删除），历史菜单“存为示例…”（有状态码、文本、256 KB 以内）；目录的说明在目录设置里；项目已有说明。`HttpRequest.description` / `examples`、`FolderSettings.description`，数据模型编号 9。MCP 的 `get_api` 带上说明和示例（打码、截断）；Postman 导出说明和保存的响应、OpenAPI 导出 description 和响应示例；Postman（含保存的响应）、Insomnia、OpenAPI 导入读说明 | 已完成 |
| H1 | MCP 写入：签发令牌时单独勾选“允许修改”（`McpToken.can_write`，存在旁边的 `mcp_token_writes` 表，旧令牌读作不允许；签发在一个事务里），这样的令牌多出 `create_api`（目录可用路径或 id）和 `update_api`（给出的字段替换原来的，没给的不动，可改名），账号对项目至少是编辑者；不能删除。规则在 `cyberapi_core::mcp::written` / `find_folder` | 已完成 |
| G6 | Helm chart：`deploy/helm/cyberapi`（Deployment + Service + 可选 Ingress，数据库由用户提供：`store.url` 或自己的 Secret，不给时拒绝安装；初始化 token 同理；bridge 的选项都有对应 value；非 root、只读根文件系统，连上数据库才就绪）。版本随 `scripts/bump-version.sh` 一起改（顺带修好它备份不同目录同名文件的问题），`make helm-lint` 检查；用 helm 3.16 lint / template 验证过 | 已完成 |
| G4 | 项目历史版本：bridge 在每次整份替换（同步、上传、恢复）前把项目原样存一份（`project_versions` 表，每个项目 50 份，空项目不存），`VersionStore`（只有 `SqlStore` 实现，经 `Call::VersionsList` / `VersionsGet` 给页面和登录后的桌面）；项目菜单“历史版本…”列出，编辑者在没有未同步修改时可恢复（用旧配置再整份替换，现在的样子也被存下，可撤回），之后副本取服务器的 | 已完成 |
| C4 | OAuth 2.0（client credentials、password）：认证多一种 `Auth::OAuth2`（授权方式、令牌地址、客户端 ID / 密钥、密码方式的用户名和密码、范围、客户端用 Basic 头还是放在请求体里，都是模板；数据模型编号 10）。服务发送前申请令牌（`cyberapi_core::oauth` 拼请求、读应答；`cyberapi_service` 的 `Tokens` 按渲染后的全部字段缓存在内存里，应用一份，不存库、不同步；过期前 30 秒、或接口回 401 时重新申请，有刷新令牌时先用它；取不到时请求不发，原因作为响应记进历史）；内省、反射同样签名，复制为代码只用已有的令牌。Postman / Insomnia / Hoppscotch / Bruno 导入，Postman / OpenAPI 导出（OpenAPI 只写流程、令牌地址和范围）；MCP 打码。授权码 + PKCE 见「C4 后半」。之后（维护者 2026-10-27 定）：令牌像 Cookie 一样存在读者那里（`PrefStore::oauth_tokens`，按哈希存、不含密钥，命令行和 MCP 仍只在内存），令牌请求可带 `audience` / `resource`（数据模型编号 12） | 已完成 |
| F1 | 标签页：打开过的接口留成标签页（编辑列顶部，`views/workspace/tabs.rs`），每个标签的 `ApiState` 留在 `WorkspaceState.kept` 里，切回来时编辑内容、响应、正在发送的请求都还在；离开一个标签时保存它还在等的修改。列表按读者存在 `WorkspacePrefs.open`，下次打开项目时恢复（编辑器在第一次显示时才建）；新打开的放在当前标签之后，最多 `MAX_TABS`（16）个，超出时关最久没显示的（不关当前的和正在发送的）；接口被删除时标签跟着关，打开它旁边的。关闭按钮、中键、右键菜单（关闭 / 关闭其他 / 全部关闭），⌘/Ctrl-W（Mac 上菜单的 Close Window 先拿到 ⌘W，工作区接住它的动作：有标签时关标签，没有时照旧关窗口）、Ctrl-Tab / Ctrl-Shift-Tab。置顶不变。顺带修了同一接口两次整份保存可能乱序落地的问题（`ApiState` 的保存改成 `run_serial`） | 已完成 |
| E1 | WebSocket（先只做桌面版，见 feature-research §9）：新的方法 `HttpMethod::WebSocket`（存为 `"WS"`，数据模型编号 11），body 是下一条要发的消息。`cyberapi_core::ws`（地址换算、收发记录的 JSON 行格式和读回、websocat 命令）；引擎 `HttpEngine::open_socket`（默认“只有桌面版能开”），`NativeEngine` 在共用的 `dial`（建连接、计时、地址规则、代理隧道、客户端证书）上用 HTTP/1.1 升级并核对 `Sec-WebSocket-Accept`，之后 tokio-tungstenite 收发；服务 `cyberapi_service::socket`（`connect` 像发送一样准备，带 Cookie 和 OAuth；`message` 每次按当时的 body 求值；`keep` 在结束时把收发记录连同时间、结束原因存进历史）；`ApiState` 复用“发送中 + 实时流”：连上后响应区按事件流实时显示，再点一次是断开；请求编辑器的“连接 / 断开”和“消息”标签的“发送消息”，连上后 ⌘/Ctrl-Enter 发消息。运行器、命令行、MCP 的 `send_api` 遇到 WS 接口说明原因跳过（`SendFailure::WebSocket`），MCP 也不写它；Postman / OpenAPI 不导出 | 已完成 |
| D3 | 秘密变量：项目设置里记下哪些变量是秘密的（`ProjectSettings.secret_variables`，跟着项目同步、进备份，数据模型编号 13；不用改表），值是每个读者自己的（`PrefStore::secret_values`，按项目一份文档：桌面本机库、网页 bridge 上按账号；随项目删除，不进备份），变量自己那一行的值保持为空。`cyberapi_core::secrets`：`fill` 发送时填入、`mask_sent` 让历史里存的请求打码；`Sender.secrets` 由调用方从 `WorkspaceState::secrets` 填。变量弹窗每行一把锁（编辑者切换），秘密行的值打码、可切换显示，查看者也能填自己的；MCP `get_variables` 只给名字，`send_api` 用该账号自己的值；OpenAPI 导出不带秘密值 | 已完成 |
| G2 | Mock 服务（桌面版）：规则在 `cyberapi_core::mock`（`Routes::of(树)` 按方法和路径找接口，地址去掉变量、协议、主机，`{{id}}` / `:id` / `{id}` 匹配任意一段，固定段多的优先；回第一个示例或 `x-mock-example` 点名的；没有接口 404、方法不对 405、没有示例 404，都说明原因；CORS 预检和 `Access-Control-Allow-Origin: *`），服务器是 `cyberapi_http::MockServer`（hyper，只听 127.0.0.1，丢掉即停止），经 `this_build::start_mock` 在桌面的 tokio 运行时上启动（网页版没有）；`MockState` 由工作区持有，项目改动 300ms 后重建路由，记下最近 100 个请求；项目菜单“Mock 服务…”（`views/workspace/mock_dialog.rs`），运行时菜单里写出地址。bridge 上的 Mock 以后再做 | 已完成 |
| H1 后半 | MCP 能看到断言结果：`send_api` 的回答带上该接口每条启用的断言（`cyberapi_core::assertions::report`：是否通过，没通过时写出实际值，检查做不了时说明原因）；不新增工具，结果不写进历史 | 已完成 |
| E3 | GraphQL 经 WebSocket 订阅（桌面版）：地址写成 `ws://` / `wss://` 的 GraphQL 接口用 graphql-transport-ws，`next` / `error` 按事件流显示，结束时整段存进历史；HTTP 订阅仍走事件流。网页版不能连，运行器、命令行、MCP 跳过（`SendFailure::GraphQlSocket`） | 已完成 |
| E2 | gRPC 客户端流和双向流（桌面版）：`HttpEngine::open_call` 发流式请求体；连接后逐条发消息，客户端流有“结束发送”、之后收那一条回复，双向流边发边收，收发记录结束时存进历史。网页版不能连，运行器、命令行、MCP 跳过（`SendFailure::GrpcStream`）。一元调用和服务端流不变 | 已完成 |
| F1 后半 | 临时请求：项目菜单和命令面板的“新建临时请求”开一个不在树里的标签，用所在项目的变量和环境。内容在读者自己的 `WorkspacePrefs.scratches`（不进项目、不同步，重启后还在）；关掉标签就丢掉。编辑者“保存到项目…”选目录后才成为接口；查看者也可以新建 | 已完成 |
| C4 后半 | OAuth 授权码 + PKCE（桌面版）：授权方式多一种 `Grant::AuthorizationCode`（授权地址是模板，回调端口 `0` 为随机；数据模型编号 14）。点“授权”用 PKCE（S256）打开系统浏览器，在 `127.0.0.1` 上收一次回调（`cyberapi_http::CallbackListener`，复用 Mock 的 hyper），换来的令牌照现有方式存。网页版能保存设置，按钮说明只在桌面版可用。命令行、运行器、MCP 的 `send_api` 不打开浏览器：没有刷新令牌时回答先在桌面版授权。Postman（`authorization_code` / `authorization_code_with_pkce`）、OpenAPI（`authorizationCode`，Swagger `accessCode`）、Insomnia、Hoppscotch、Bruno 导入，Postman / OpenAPI 导出 | 已完成 |
| A5 | 前后置脚本 | 暂缓：维护者不想引入 JS 引擎（2026-10-27） |

## 0.4.0 之后

来自 [feature-research-0.4.md](./feature-research-0.4.md)（2026-10-29）。同上：不建 issue，提交信息写功能编号，需要定的写在那份文档里、按其中的默认做法做，一项一个提交。顺序按投入从小到大；可做可不做的 F7、A7、B8、D7 见那份文档第 4 节，没有排进来。

| 编号 | 内容 | 状态 |
|---|---|---|
| B7 | 来源绑定与一键同步：项目记住导入用的 `http(s)` 地址（`ProjectSettings.source`，跟着项目同步），“从来源同步…”取回后先显示新增 / 更新 / 来源里已没有的摘要，确认后按 B3 的“更新已有的”合并，来源里没有了的不删。来源在“从来源同步…”弹窗里查看、修改、不再记住（不另放进项目设置）；导入时记下导入到的目录，同步的新接口进那里；合并不再写入没有变化的接口；数据模型编号 15 | 已完成 |
| D6 | 生产环境标记：`ProjectSettings.protected_environments`；选中时环境切换器用醒目颜色，发送会改数据的请求（非 GET / HEAD / OPTIONS、mutation、gRPC、WebSocket 连接）和运行器开始前确认；MCP 在这个环境里拒绝这类请求，命令行不问。规则 `environments::asks_first`；数据模型编号 16 | 已完成 |
| G8 | 历史版本对比：和现在或和之后那一版比，按 id 列出接口、目录、设置、变量、环境的变化，接口的请求按行对比；规则在 core（`cyberapi_core::versions`），弹窗里就地切换，查看者也能对比 | 已完成 |
| D5 | 目录级、接口级变量：`FolderSettings.variables` / `HttpRequest.variables`，`{{value(名称)}}` 或地址前缀读，优先级 运行中的值 > 接口 > 目录（内层胜）> 当前环境 > 共用；经 `inherit::inherited` 进所有发送入口；Bruno、Postman 导入，Postman 导出；数据模型编号 17 | 已完成 |
| F6 | 本机数据保护：桌面版每天自动备份到 `backups/`（现有格式，留 7 份，可关）；树里删除接口 / 目录后 10 秒内可撤销，按原 id 和位置放回（`cyberapi_core::undo`，经 `TreeStore::replace` 写回，不加 store 方法），响应历史不恢复 | 已完成 |
| F5 | 复制 / 移动到其他项目：右键菜单选目标项目和目录，带上请求全部内容和目录设置，用新 id；移动是复制后删除，历史不跟过去；完成后列出目标项目里没有的变量（`cyberapi_core::transfer`） | 已完成 |
| A6 | 响应结构校验：断言多一种对象 Schema（JSON Schema，draft 2020-12，不取远程 `$ref`）；OpenAPI 导入时第一个 2xx 的 JSON schema 成为一条“来自导入”的断言（B7 同步时更新它），导出 OpenAPI 时用它作响应 schema；校验库要能编译到 wasm（`jsonschema` 关掉默认 feature）；数据模型编号 18 | 已完成 |
| D7 | 补全模板函数（第 4 节的可选项）：`base64Decode`（`b64d`）、`urlDecode`、`sha1`、`sha512`、`hmacSha1`、`hmacSha512`，`now` 可带偏移（`now(%Y-%m-%d, -1d)`，单位 s / m / h / d / w）；不改数据模型 | 已完成 |
| B8 | 导入 `.http` 文件（第 4 节的可选项）：REST Client / JetBrains HTTP Client 的 `###` 请求、`@变量`、多行 Query、表单和 multipart、GraphQL、WEBSOCKET、`HTTP/2`、`# @name` / `@no-redirect` / `@prompt`，系统变量换成模板函数；`http-client.env.json` 和 REST Client 的环境设置成为命名环境（`import/http_file.rs`）；命令行也能直接运行 `.http` 文件 | 已完成 |
| A7 | 压测（第 4 节的可选项，只有桌面版）：树里接口的右键菜单“压测…”，并发 1–50，按次数（≤ 10 万）或时长（≤ 600 秒），显示吞吐、错误率、平均 / 最快 / 最慢、P50 / P90 / P95 / P99 和各状态码、错误的数量，不写历史；规则在 `cyberapi_core::load`，服务 `cyberapi_service::load`；生产环境先确认 | 已完成 |
| F7 | 标签在新窗口打开（第 4 节的可选项，只有桌面版）：标签右键“在新窗口打开”，新窗口左右并排显示请求和响应，和主窗口共用同一个 `ApiState`；同一个接口同时只有一个编辑器（主窗口那一栏显示占位，可切换过去或移回）；关窗口即移回，关标签或离开项目时窗口一起关 | 已完成 |

## 0.4.1 之前的排查

2026-10-30 对 v0.4.0 之后的 11 项功能和整个应用的性能做了一次只读排查，结果在 [review-0.4.1.md](./review-0.4.1.md)：27 条 bug（`BUG-n`）、16 条性能问题（`PERF-n`）、5 个要先定做法的问题（`Q-n`），每条有位置、场景、原因和修复方向。建议先修 BUG-1（`now()` 的偏移溢出会让 bridge 进程退出）和 BUG-2…BUG-5（D6、F6、F7 的发送和数据问题），再修 BUG-6…BUG-12 和 PERF-1…PERF-4。修的时候一项一个提交，提交信息写编号，修完在那份文档的汇总表里标“已修复（提交）”。

## 0.4.1 之后的新功能

2026-10-30 评估并按从小到大的顺序逐项实现（一项一个提交，提交信息写功能编号；不确定或替维护者先定下的设计决策记在下方）：

| 编号 | 内容 | 状态 |
|---|---|---|
| F8 | 命令面板（⌘/Ctrl+K）按路径搜索接口：`FoundApi` 带上去掉 `{{ENV}}` 前缀的 `path`，支持按路径、多词（如 `POST /v1/orders`、项目名 + 路径）搜索，并在候选行接口名旁以次要颜色显示路径；不改数据模型 | 已完成 |
| F9 | 表单文件（Form File）补齐：修 `RequestEditor::reload` 漏同步 `form.options.files` 的 bug；`KvEditor` 在 `Multipart` 空白行也直接展示选文件按钮（空 key 默认填 `file`）并对 `file://` 值给出高亮标识与路径提示；OpenAPI / Swagger 导入 `type: "file"` / `format: "binary"` 的 multipart 字段为 `file://`，未选路径的 `file://` 发送时像 `{{openFile()}}` 一样弹框选文件，且 `file://` 路径支持模板；网页版选文件上传先记为待定（见下） | 已完成 |
| F10 | 键值入参说明（`KvParam.description`）：Query、请求头（含目录请求头）、Form / Multipart 请求体以及目录 / 接口变量每行可填说明（切换文本批量编辑时保留）；OpenAPI / Swagger、Postman、Insomnia 导入，Postman / OpenAPI 导出，MCP 读写带上说明；同步合并时不冲掉读者手写且上游为空的说明；数据模型编号 19 | 已完成 |
| B9 | 目录级 OpenAPI / 来源地址绑定（`FolderSettings.source`）：目录设置和目录右键菜单“从来源同步…”（含“仅保存地址”，无需先全量导入）以及“导入到此目录…”均可单独绑定、修改、清除目录的来源 URL，预览与合并（`merge_folder` / `preview_folder`）严格限定在该目录子树内以免不同微服务目录的同路径接口（如 `/health`）互相覆盖；数据模型编号 20 | 已完成 |
| F11 | 接口出入参字段说明（Schema 驱动 + 可直接在 CyberAPI 编辑）：保存请求体 JSON Schema（`HttpRequest.request_schema`，OpenAPI 导入/同步填入、导出优先使用、MCP 带出，数据模型编号 21）；从 `KvParam.description`、`request_schema` 和 A6 的响应 Schema 提取嵌套字段树，在接口“说明”标签页展示入参 / 出参字段说明，并允许编辑者直接在标签页里编辑请求与响应 Schema | 已完成 |
| B10 | 来源本机可选的定时自动同步与只读拉取匹配：读者可在“从来源同步…”弹窗或目录设置对当前信任的 URL 勾选“在本机定时自动同步”并选择间隔（`5`、`15`、`30` 或 `60` 分钟，记在读者自己的 `WorkspacePrefs.auto_sync_sources`，URL 被别人改动后自动失效以防 SSRF），后台定时拉取并在发现新增或变更接口时按保留读者值规则自动合并入库（无变更时不写库不加 `revision`）；或勾选“在本机定时拉取字段说明”（`WorkspacePrefs.auto_fetch_sources`）只读缓存到内存，动态按 `方法 + 路径` 为手建或未同步的接口补齐出入参字段说明并在发现上游有新增 / 更新时显示提示 | 已完成 |

### 实施时先替维护者定下的决策（均可改）

1. **网页版 `multipart` 选文件（F9 延伸，已完成，F9b）**：桌面端原有完整的 `file://` 与 `{{openFile()}}` 能力；浏览器版发送经 bridge 接收 `PreparedRequest`（`body: Vec<u8>` 已是字节）。当时为守住 `AGENTS.md`“浏览器代码不散落在 view、不为浏览器改变桌面行为”的边界，F9 先把桌面端交互和 OpenAPI 二进制字段导入补齐。F9b 加了 `this_build::pick_file_bytes`：网页版把所选文件留在页面内存，同步下去的值是 `webfile://` 标记而不是本机路径，桌面版的 `file://` 不变。
2. **嵌套 JSON 字段说明的编辑方式（F11）**：不做 Apifox 式“手工逐行填多层嵌套字段表”的重型表单（极易与实际 JSON 请求体脱节），改为“扁平键值参数在表格直接填 `description`（F10）+ 嵌套 JSON 请求体与响应体用 JSON Schema 驱动字段说明树，并提供弹窗直接在 CyberAPI 编辑请求/响应 Schema（F11）”。
3. **定时同步与拉取的安全与协同边界（B10）**：无论是“在本机定时自动同步”（可选 5 / 15 / 30 / 60 分钟间隔，检测到上游新增或变更时自动合并入库，无变更时不写库不推高 `revision`）还是“在本机定时拉取字段说明”（只读缓存），开关与间隔均记在读者自己的 `WorkspacePrefs` 并按精确 URL 匹配，共享项目里的 URL 被他人改动后自动失效以防 SSRF。

## 候选优化与后续规划（2026-10-31 整理）

按投入产出比（ROI）分为四组，守住“不引入重型 JS 引擎、本地优先、桌面与网页端共享核心层、保持原生极速”的原则：

### 一、日常调试体验打磨（小投入 S，高频有感）

| 编号 | 功能 | 规模 | 数据模型 | 内容与落点 |
|---|---|---|---|---|
| F12 | 路径参数（`:id` / `{id}`）可视化编辑与自动识别（已完成） | S–M | 不变 | 自动识别 URL 中的 `:param` / `{param}` 占位符，在 `Query` 标签页（紧邻的 Path 分区）以键值行展示（复用作接口级变量，含 `description` 说明，与 OpenAPI 的 `in: path` 参数及 Postman `url.variable` 双向导入导出），发送与生成代码时自动替换进 URL |
| A8 | 从响应体 JSON Tree 一键生成断言 / 提取 / `{{g(...)}}` 引用（已完成） | S | 不变 | 在 [`views/json_tree.rs`](../src/views/json_tree.rs) 节点操作中增加：① 复制为 `{{g(当前接口, 路径)}}`（跨接口引用 token 等）；② 添加为当前接口的 JSONPath 断言（`Assert`）；③ 添加为运行器提取变量（`Extract`） |
| F13 | 根据请求 Schema 一键生成 JSON 请求体骨架（已完成） | S | 不变 | 当接口存在 `request_schema`（来自 F11 手写/导入，或 B10 定时拉取匹配到的入参 Schema）时，在 JSON `Body` 工具栏 `Format` 旁提供“生成示例”按钮，通过 `schema_docs::sample_of_schema` 一键生成并填入 JSON 骨架 |
| F14 | 响应头与请求详情（Details）快速复制 / 过滤（已完成） | S | 不变 | 在响应 `Headers` / `Cookies` 及 `Details` 标签页支持单行或整表一键复制，并在条目较多时提供轻量关键字过滤 |

### 二、环境变量与文档协同（中小投入 S–M，团队提效）

| 编号 | 功能 | 规模 | 数据模型 | 内容与落点 |
|---|---|---|---|---|
| D8 | 环境变量多环境矩阵对比与整理（#61 延伸，已完成） | S–M | 不变 | 在 [`views/variables_dialog.rs`](../src/views/variables_dialog.rs) 增加“矩阵对比”视图（行为变量名，列为 `共用 \| dev \| staging \| prod`），高亮缺失项，支持在单表内横向编辑各环境值及一键归并重复同名变量 |
| G3 | `bridge` 托管只读在线接口文档（已完成） | M | 不变 | `cyberapi-bridge` 为项目提供可选的只读文档页面（`GET /v1/docs/<project-id>`，[`html_docs.rs`](../crates/cyberapi-core/src/html_docs.rs)），直接渲染项目树、接口说明、入参/出参字段说明表（F10 / F11）、响应示例（F3）与多语言代码片段（B6），方便前端或外部合作方免编辑器查阅 |
| G2b | `bridge` 团队共享 Mock 路由（已完成） | M | 不变 | 在 `cyberapi-bridge` 上挂载 `/v1/mock/<project-id>/...`，直接复用 [`cyberapi_core::mock::Routes`](../crates/cyberapi-core/src/mock.rs) 匹配项目的响应示例，让网页端和前端无需在本机起桌面端也能联调团队 Mock 接口 |

### 三、桌面端 AI 与工程化能力延伸（中投入 M，差异化亮点）

| 编号 | 功能 | 规模 | 数据模型 | 内容与落点 |
|---|---|---|---|---|
| H2 | 桌面版本机 MCP Server（已完成） | M | 不变 | 桌面版在运行期间可按开关在 `127.0.0.1` 启动带本机 Token 校验的轻量 MCP HTTP 端点（[`cyberapi_http::McpServer`](../crates/cyberapi-http/src/mcp.rs) 与 [`cyberapi_service::mcp`](../crates/cyberapi-service/src/mcp.rs)），让未部署 `bridge` 的个人桌面用户也能在 Claude Code / Cursor 中直接读写和调测本机项目 |
| A4b | `cyberapi-cli` 发布预编译包（已完成） | S | 不变 | 在 [`scripts/desktop-dist.sh`](../scripts/desktop-dist.sh) 与 [`scripts/checksums.sh`](../scripts/checksums.sh) 中打包 `cyberapi-cli` 跨平台二进制产物，方便用户在 GitHub Actions / GitLab CI 中直接下载运行接口断言与 JSON Schema 契约测试 |

### 四、性能与细节尾项（来自 [`review-0.4.1.md`](./review-0.4.1.md) 遗留）

| 编号 | 功能 | 规模 | 数据模型 | 内容与落点 |
|---|---|---|---|---|
| PERF-3b | 大响应体 `Tree` 视图与首次断言检查后台化（已完成） | S–M | 不变 | 将 [`views/json_tree.rs`](../src/views/json_tree.rs)（最多 16 MiB）的首次 JSON 解析与节点构建以及 `ApiState::checks()` 的首次响应 JSON 解析放到 `background_spawn`，避免 5–16 MiB 响应切换 `Tree` 视图时主线程卡顿 |
| A7b / F7b | 压测动态模板按次求值与未保存修改读取 / 独立窗口多环境对照（已完成） | S–M | 不变 | 压测（A7）对打开着的接口先读编辑器最新内容（Q-5），并在请求包含 `uuid()` / `random()` / `randomString()` / `now()` / `timestamp()` 等动态函数时按次重新求值；独立窗口（F7）标题栏提供独立环境切换器，支持同一项目不同窗口切换不同环境发送与对照 |

## 下一轮候选功能（2026-10-31 整理）

对照本文件、[feature-research-0.3.md](./feature-research-0.3.md)、[feature-research-0.4.md](./feature-research-0.4.md) 和 `FEATURES_zh.md` 并抽查代码后整理，只列还没做的。维护者已否决或暂缓的不再列：C1 签名类认证、A5 前后置脚本、网页版 WebSocket、插件系统（Q10）、Vim 模式、jq。

### 一、早已列出、仍未做

| 编号 | 功能 | 规模 | 数据模型 | 现状与落点 |
|---|---|---|---|---|
| G5 | bridge 的 OIDC 单点登录（已完成） | M | 不变（账号表加外部身份） | 邀请仍是新建账号的唯一途径。issuer、client id、client secret 三者齐了才开启；已绑定的 subject 直接登录，否则用 ID token 里已验证的 email 对上用户名恰好是该邮箱的一个账号并绑定。密码仍然可用。SAML、LDAP、审计日志不做 |
| F9b | 网页版 multipart 选文件（已完成） | S–M | 不变 | `this_build::pick_file_bytes`：字节只在页面内存，同步的值是 `webfile://` 标记，不写本机路径。桌面版 `file://` 不变 |
| Q2 | 文件存储：项目存成目录里的 YAML，可进 git | L | 存储层 | 明确不做；2026-12-06 改为要做（B12 目录格式、G9 git 镜像，不做以文件为准的存储），见“定位 D 之后的规划” |
| G7 | bridge 定时监控：按计划跑某目录的断言，失败时通知 | M | 新表（计划、结果） | 明确不做；2026-12-06 改为要做（G7），见“定位 D 之后的规划” |
| Q8 | 更多界面语言 | 持续 | 不变 | 明确不做 |
| E4 / C3 | Socket.IO、MQTT / NTLM | M | 不变 | 明确不做 |

### 二、新的候选

| 编号 | 功能 | 规模 | 数据模型 | 内容与落点 |
|---|---|---|---|---|
| A9 | 运行器增强（已完成） | S–M | 不变 | 运行弹窗加请求间隔、失败重试 N 次、遇失败即停（规则在 `cyberapi_core::run`，命令行同步加 `--delay-ms`、`--retries`、`--bail`、`--html` 选项）；图形界面的运行结果导出 JUnit / HTML（命令行已有 `--junit`） |
| A10 | 发送前按请求 Schema 校验请求体（已完成） | S | 不变 | 接口有 `request_schema`（F11）时，在 JSON 请求体工具栏和发送前对 JSON 请求体做一次校验，只提示不拦截；复用 A6 的 `jsonschema`（可编译到 wasm） |
| B11 | 来源同步时提示破坏性变更（已完成） | M | 不变 | B7 / B9 预览里比较新旧请求 Schema 与响应 Schema：删除的字段、类型变化、新增必填项单独列出 |
| A11 | 快照断言（已完成） | M | +1（新断言对象，编号 22） | 断言多一种“响应与某个示例（F3）一致”：比对状态码和响应体，JSON 按值比较，可列出忽略的 JSONPath；没有该示例时这条不通过 |
| F15 | 项目内查找替换（已完成） | S–M | 不变 | 在地址、请求头、Query、请求体里查找并批量替换（如把地址前缀 `{{OLD}}` 换成 `{{NEW}}`），先预览再写入；经 `TreeStore::replace` 写回并可撤销（同 F6） |
| F16 | 说明标签页渲染 Markdown（已完成） | S | 不变 | 在“说明”标签页支持直接渲染 Markdown（`TextView::markdown`），并可随时切换编辑与预览 |
| A4c | 命令行直连 bridge | M | 不变 | 明确不做 |

A9、A10、F15、F16、B11、G5、A11、F9b 已完成。A4c、G7、Q2、Q8、E4/C3 明确不做。

### 三、遗留问题

- **#84 导入匹配的主机检查不一致**（已修复）：从导入弹窗导入（即使勾选“记住为来源”）统一使用 `merge_with_vars` 核对解析后的主机，仅在明确执行“从来源同步”时忽略主机差异。
- “从来源同步”（`sync_from_source` / `sync_folder_source`）不检查主机（OpenAPI 的 servers 常与项目环境不同）。这一做法明确不做进一步改动。

### 明确不做（2026-11-01）

只做了 G5、A11、F9b。下面这些明确不做：

- A4c 命令行直连 bridge
- G7 bridge 定时监控
- Q2 项目存成 git 里的 YAML 目录
- Q8 更多界面语言
- E4 / C3 Socket.IO、MQTT、NTLM
- PERF-11 剩下的瘦读取（命令面板只读 id、名称、方法和目录）
- BUG-15、PERF-12 压测的连接复用和样本排序（[review-0.4.1.md](./review-0.4.1.md) 里维护者已经搁置）
- BUG-12 展开后的 Schema 体积（review-0.4.1 写的是“体积问题未处理”；review-0.4.2 的 BUG-12 是另一条已经修好的压测问题，不重开）
- F4 的 Linux 窗口还原尺寸
- “从来源同步”的主机检查

此前已经否决的仍然不做：C1 签名类认证（其中的 AWS SigV4 于 2026-11-21 改为要做，见“竞品对照后的候选”的 C4）、A5 前后置脚本、网页版 WebSocket、插件系统（Q10）、Vim 模式、jq、SAML / LDAP / 审计日志、预览标签，以及内置 AI（H3）。

2026-12-06 重新讨论：A5、Q2、Q10、G7、H3 改为要做（Q2 拆成 B12 目录格式和 G9 git 镜像，Q10 改为 A13 共享脚本，H3 只做 AI 动作），见“定位 D 之后的规划（2026-12-06）”；这里其余各项仍然不做。

## 待做（2026-11-01）

Query、路径参数和请求头的类型、必填、format 和枚举。已完成：在线接口文档和说明标签只读显示这四项，网页版首页卡片菜单有「在线接口文档」。数据模型编号 23。需求在 [parameter-types.md](./parameter-types.md)。

## 0.4.2 之前的排查

2026-10-31 对 0.4.1 之后新增与改动的功能（F8–F16、B9–B11、D8、G2b、G3、H2、A4b、A7b/F7b、A8–A10、PERF-3b、#84）做了一次代码审查与运行验证，结果记在 [review-0.4.2.md](./review-0.4.2.md)：13 条 bug（`BUG-1`…`BUG-13`）、4 条性能问题（`PERF-1`…`PERF-4`）、2 个功能精简与边界取舍建议（`Q-1` 删除请求“设置”标签页重复的接口变量编辑器、`Q-2` 桌面本机 MCP 对服务器项目副本的只读/隔离边界）。后续按该文档顺序逐项修复与优化。

## 0.5.0 之后的界面体验优化建议（2026-11-03 实机巡检）

通过运行桌面版实机截取首页（21 个项目）与大型项目工作区（392 个接口、多固定接口与多打开标签）并对照视图代码，整理出以下 6 项界面与交互优化建议（均不改数据模型）：

| 编号 | 优化项 | 规模 | 位置 | 实机表现与优化方案 | 状态 |
|---|---|---|---|---|---|
| UI-1 | 打开标签栏（`TabsBar`）深色分隔对比度与溢出下拉列表 | S | [`views/workspace/tabs.rs`](../src/views/workspace/tabs.rs) | 当打开多个标签且当前选中的是顶部固定接口（Pin）时，`TabsBar` 内所有标签均为非激活态，`theme.secondary` 背景与 `theme.border` 右边框在深色主题下几乎同色，多个标签视觉上连成一串文字；且超出宽度时右侧直接截断。增强标签间分隔对比度（`muted.opacity(0.3)`），并在溢出时于右侧显示 `▾` 下拉菜单（`api-tabs-all`，列出全部打开的标签及同名目录区分，并提供“关闭其他 / 全部关闭”入口） | 已完成 |
| UI-2 | 参数表格（`KvEditor`）空白新增行与表头的视觉区分 | S | [`views/kv_editor.rs`](../src/views/kv_editor.rs) | `Query` / `Headers` / `Form` 表头为 `Name \| Value \| Description`，而紧贴其下的空白输入行 placeholder 也是完全相同的 `Name \| Value \| Description`，字号与灰度接近，空表时视觉上像重复渲染了两行表头；且空白行左侧勾选框列（`w_8`）完全留空。在空白新增行左侧 `w_8` 单元格显示浅色 `+` 图标，并将可编辑参数名 placeholder 改为 `添加名称…` / `Add name…`（`editor.add_key`），与表头拉开层次 | 已完成 |
| UI-3 | 地址栏环境前缀胶囊增加下拉指示（`▾`） | S | [`views/workspace/request_editor.rs`](../src/views/workspace/request_editor.rs) | 地址栏左侧 `GET ▾` 有下拉箭头，而中间的环境变量前缀胶囊（`request-env`）无 `▾` 标识。在 `request-env` 胶囊与未设置状态右侧均内嵌小号 `ChevronDown`（`▾`）图标 | 已完成 |
| UI-4 | 工作区项目级变量、全局请求头与项目认证入口可发现性 | S | [`views/workspace/project_title.rs`](../src/views/workspace/project_title.rs)、[`views/workspace/tree_panel.rs`](../src/views/workspace/tree_panel.rs) | 环境变量、自定义变量、全局请求头与项目认证原先只集中在窗口最右上角的设置齿轮 `⚙️` 菜单中。已在工作区标题栏环境选择器菜单和左侧接口树顶部 `⋯`（`tree-more`）菜单中补充环境变量、自定义变量、全局请求头与项目认证直达入口 | 已完成 |
| UI-5 | 接口树底部留白与长目录名间距微调 | S | [`views/workspace/tree_panel.rs`](../src/views/workspace/tree_panel.rs) | 接口树列表保留底部内边距（`pb_2`），并为目录右侧接口计数增加左外边距与水平内边距（`ml_1` + `px_1`），避免长驼峰目录名与计数贴合过紧 | 已完成 |
| UI-6 | 首页项目卡片（`DashboardView`）来源绑定状态标识 | S | [`views/dashboard.rs`](../src/views/dashboard.rs)、[`states/dashboard.rs`](../src/states/dashboard.rs) | `DashboardState` 读取并缓存项目绑定的 OpenAPI / 来源地址与定时自动同步间隔（`source_info`），在首页项目卡片标题行显示同步图标（启用定时自动同步时为绿色，悬停提示绑定地址与自动同步周期） | 已完成 |
| UI-7 | 请求体编辑器 `Ctrl + /`（macOS `⌘/`）切换行注释与发送自动剥离 | S | [`crates/cyberapi-core/src/send.rs`](../crates/cyberapi-core/src/send.rs)、[`views/workspace/request_editor.rs`](../src/views/workspace/request_editor.rs) | 在请求体编辑器与批量文本编辑器中支持 `Ctrl + /` / `⌘/` 切换 `// ` 行注释；JSON 请求体在校验、同步树视图、模板扫描与发送时自动剥离 `//` 行注释及末尾字段被注释后遗留的尾随逗号 | 已完成（0a97cd8） |
| PERF-5 | `cyberapi-bridge` 启用 `zstd` 与 `gzip` 响应压缩（优先 `zstd`） | S | [`cyberapi-bridge/src/lib.rs`](../cyberapi-bridge/src/lib.rs)、[`cyberapi-bridge/src/static_files.rs`](../cyberapi-bridge/src/static_files.rs) | 全局启用 `CompressionLayer::new().gzip(true).zstd(true)`，当客户端支持 `zstd` 时优先使用 `zstd`（排除 `/v1/send/stream` 流式 `application/x-ndjson`），`web-bundle.sh --release` 同步预生成 `.wasm.zst` | 已完成（1306f3f） |

## 后续优化建议（2026-11-05 整理）

结合公开在线文档（`0fe7f94`）、Web 端首屏加载链路与高频调试场景，按优先级整理以下后续优化项（均不改数据模型）：

### 一、Web 服务与在线文档优化（高优先级）

| 编号 | 优化项 | 规模 | 位置 | 现状问题与优化方案 | 状态 |
|---|---|---|---|---|---|
| PERF-6 | `GET /v1/docs/{project}` 的 `304` 提前短路与渲染缓存 | S–M | [`cyberapi-bridge/src/docs.rs`](../cyberapi-bridge/src/docs.rs)、[`crates/cyberapi-store-sql/src/scoped.rs`](../crates/cyberapi-store-sql/src/scoped.rs) | `0fe7f94` 重构后，`published_docs` 与私有文档分支均先从数据库拉取整棵接口树（`tree_data` / `tree().load()`）、变量与环境，最后才在 `served()` 中比对 `If-None-Match` 返回 `304`；且公开文档多访客访问同一 `revision` 时每次重复查库并执行 `html_docs::render`。改为拿到 `collection.revision` 后立即比对 `If-None-Match` 短路返回 `304`，并参照 `mock::RouteCache` 按 `(CollectionId, revision, html_docs::RENDER)` 缓存渲染后的 HTML。304 仍在确认公开或登录之后 | 已完成 |
| PERF-7 | 网页版首屏 WASM 流式并行拉取（消除串行瀑布流） | S | [`cyberapi-web/www/index.html`](../cyberapi-web/www/index.html) | 当前首屏先 `await Promise.all([import("/wasm/cyberapi_web.js"), fetch("/fonts/IBMPlexSans.ttf"), appPrefs()])`，等 `cyberapi_web.js` 加载完才发起 `fetch("/wasm/cyberapi_web_bg.wasm")`。将 `fetch(url("/wasm/cyberapi_web_bg.wasm"))` 放进同一个 `Promise.all` 并直接传给 `mod.default({ module_or_path: wasmPromise })` 流式编译，省去一整个 RTT 等待 | 已完成 |
| PERF-8 | 静态字体与图标缓存策略优化及字体产物补齐 | S | [`cyberapi-bridge/src/static_files.rs`](../cyberapi-bridge/src/static_files.rs)、[`scripts/web-bundle.sh`](../scripts/web-bundle.sh) | `static_files::serve` 对全部静态资源统一设置 `Cache-Control: no-cache`，导致 60+ 个 `/assets/icons/*.svg` 与 `/fonts/*.ttf` 每次打开都触发条件重验证请求；且 `web-bundle.sh` 仅复制了 `JetBrainsMono-*.ttf`，未同步 `IBMPlexSans.ttf`。对 `/fonts/*` 和 `/assets/icons/*` 设置 `Cache-Control: public, max-age=86400`（配合 `ETag`），对 `/index.html` 与 `/wasm/*` 保持 `no-cache`，并在 `web-bundle.sh` 中补齐 `IBMPlexSans.ttf` | 已完成 |

### 二、编辑器与日常调试体验打磨

| 编号 | 优化项 | 规模 | 位置 | 现状问题与优化方案 | 状态 |
|---|---|---|---|---|---|
| UI-8 | 参数表（`KvEditor`）支持 `Ctrl + /`（`⌘/`）快捷切换行启用态 | S | [`src/views/kv_editor.rs`](../src/views/kv_editor.rs) | JSON Body 已支持 `Ctrl + /` 注释禁用某行参数；在 `Query`、`Headers`、`Form` 键值表中，当焦点位于某行输入框时按 `Ctrl + /`（`⌘/`）直接切换该行的 `enabled` 勾选状态，统一参数快速开关体验 | 已完成 |
| UI-9 | 请求编辑器内快速查看 `{{变量}}` 当前环境解析值 | S–M | [`src/views/workspace/request_editor.rs`](../src/views/workspace/request_editor.rs) | 发送前核对 `{{VAR}}` 在当前命名环境下的实际值需点开变量弹窗查找。支持在地址栏或请求体中悬停 / 快捷预览当前环境下变量的实际值与来源层级（或未定义提示） | 已完成 |
| F17 | 在线接口文档窄屏自适应与桌面/网页一键导出单文件 HTML 文档 | S | [`crates/cyberapi-core/src/html_docs.rs`](../crates/cyberapi-core/src/html_docs.rs)、[`src/views/workspace/export_dialog.rs`](../src/views/workspace/export_dialog.rs) | `html_docs.rs` 左侧 `.sidebar` 固定 `280px`，补充 `@media (max-width: 860px)` 窄屏/分屏折叠样式；同时在项目导出格式中增加“HTML 文档（`.html`）”，直接复用 `html_docs::render` 让桌面版和未部署 `bridge` 的用户也能一键导出单文件离线接口文档 | 已完成 |

### 三、存储同步与工程化维护

| 编号 | 优化项 | 规模 | 位置 | 现状问题与优化方案 | 状态 |
|---|---|---|---|---|---|
| PERF-9 | `cyberapi-bridge` 请求体解压支持（`RequestDecompressionLayer`） | S | [`cyberapi-bridge/src/lib.rs`](../cyberapi-bridge/src/lib.rs)、[`crates/cyberapi-store-bridge/src/lib.rs`](../crates/cyberapi-store-bridge/src/lib.rs) | 大型项目执行全量替换（`TreeReplace`）、合并（`TreeMerge`）或 OpenAPI 导入时上行 JSON 可达数 MB。在 `cyberapi-bridge` 启用 `RequestDecompressionLayer`（支持 `zstd` / `gzip`），并在客户端上行大请求体时自动压缩 | 已完成 |
| MAINT-1 | 清理 GitHub Dependabot 依赖安全告警 | S | [`Cargo.lock`](../Cargo.lock) | 排查并升级 GitHub Dependabot 报告的 2 个 moderate 级别依赖包版本 | 已完成 |



## 竞品对照后的候选（2026-11-21 整理）

对照 Postman、Insomnia、Bruno、Hoppscotch、Yaak、Apidog、Kreya、HTTPie、Requestly，并抽查代码后整理，只列还没做的；上面“明确不做”的不再列。编号沿用功能分组字母，一项一个提交，提交信息写编号。

### 一、已定要做

| 编号 | 功能 | 规模 | 数据模型 | 决定的做法 | 状态 |
|---|---|---|---|---|---|
| C4 | AWS SigV4 认证 | S–M | +1（`Auth` 多一种） | 在 `cyberapi-core` 自己实现（约 300 行），**不加依赖**：现有的 `hmac`、`sha2`、`percent-encoding`、`url` 足够；不用官方 `aws-sigv4`（带进整串 `aws-smithy-*`，还要顾 wasm）。用 AWS 公开的 SigV4 测试用例验证。字段：Access Key、Secret Key、可选 Session Token、Region、Service，值可用模板函数和秘密变量。签名是发送前的最后一步：模板求值、请求体定下之后再签（要请求体的哈希，S3 另加 `x-amz-content-sha256`）；每次发送重签，运行器、压测每个请求各签一次；桌面、网页（bridge）、命令行、MCP 走同一条路径。可继承目录 / 项目。Postman、Insomnia、Bruno 的 AWS 认证导入时对应进来，Postman 导出写回；复制为 cURL 写成 `--aws-sigv4`，其他语言写当前算出的签名头并注明会过期 | 已完成 |
| F18 | 本机敏感值加密，主密钥放系统密钥管理器（照 zedis 的 `zedis-connection/src/master_key.rs`） | M | 不变（存储内容变成密文） | 现状：秘密变量的值（`secrets/<项目>` 文档）、OAuth 令牌、客户端证书密码在本机库里是明文，`server.json` 的会话令牌是 0600 明文。改为：每台机器一个随机 256 位主密钥，发布版放 macOS 钥匙串 / Windows 凭据管理器（`keyring` 4.x，只在这两个平台引入）；dev 版（`debug_assertions`，同 `paths.rs`）和 Linux 一律用数据目录里的 `master.key`（0600），Linux 不引入 Secret Service / zbus；钥匙串读不到时退回该文件。用 AES-GCM（`aes-gcm` 0.11、`getrandom` 已在 `Cargo.lock`）加密上面四类值后照旧存放。迁移：读到明文照常用，下次写入时加密，不做一次性改写。主密钥丢失（重装系统、手动删掉钥匙串条目）时解不开的值当作“未填写”，提示读者重新填，不报错。正式包用 Developer ID 签名，钥匙串按 Team ID + bundle 标识符认程序，升级不会再弹授权（zedis 一直如此）；只有本地未设 `CYBERAPI_SIGN_IDENTITY` 的 ad-hoc 包会被问。网页版的秘密在服务器上，不在这一项里；bridge 和测试不碰钥匙串 | 已完成 |

### 一点五、迁移批（2026-11-22 定）

排序标准是**从 Postman / Insomnia / Bruno 等迁过来不丢东西**：导入后原样能用，丢了的要说出来。按下表顺序做，一项一个提交。A5 前后置脚本仍然不做，脚本按模式转换（M3），转不了的进导入报告。

| 顺序 | 编号 | 功能 | 规模 | 数据模型 | 决定的做法 | 状态 |
|---|---|---|---|---|---|---|
| 1 | M1 | 导入报告 | S–M | 不变 | 导入（首页导入为新项目、接口树 **+**、从来源同步）结束后列出没能原样带进来的东西，按接口分组：没导入的脚本（原文可展开）、不认识的模板变量（如未实现的 `$randomXxx`）、不支持的认证类型和请求体。规则在 `cyberapi_core::import`：各导入器除了结果还返回一份 `Lost` 列表，后面各项“转不了”的都往这里报。没有丢失时不显示 | 已完成 |
| 2 | R3 | Faker 类动态变量 | S | 不变 | 自己实现 Postman 的完整 `$random*` 名单（约 100 个），小词表内置（英文名、姓、城市、街道、公司、职位、颜色等各几十个），**不加依赖**、不追求真实度，目标是导入后不再原样发出。另加几个本应用自己的函数：中文姓名、中国大陆手机号、身份证号（校验位正确）。输入提示列出全部；每次发送重新求值（同 `uuid()`） | 已完成 |
| 3 | R1 | 二进制 / 文件请求体 | S–M | +1（`ContentType` 多一种） | 整个请求体是一个文件。照 F9b：桌面存 `file://` 路径，网页的字节只在页面内存、同步的值是 `webfile://` 标记；Content-Type 默认按扩展名猜，可改。Postman `mode: file`、Insomnia、HAR、Bruno 的 binary 导入时对应进来；复制为代码写 `--data-binary @路径` 等 | 已完成 |
| 4 | M2（含 R7） | 手动发送也生效的提取 | M | 不变（提取已在断言上） | 现在“提取”只在运行器的同一次运行里有效。改为手动发送后也算出提取值，写进一层**会话级运行时变量**（类似 Bruno 的 `vars:post-response`）：每个项目一份，不进环境、不保存进项目、不同步；重启后由各接口最近一次响应重新算出。优先级沿用运行器的规则（运行数据与提取值最高，在路径参数、目录变量、环境之上）。R7 降级为 S：发送前发现某个 `{{名称}}` 只能来自某接口的提取而它还没值时，在地址栏下提示“来自「登录」的提取，尚未发送”，给「先发送登录」按钮；**不自动发送、不判断过期**（令牌有效期各不相同，做不对） | 已完成 |
| 5 | M3 | 脚本按模式转成断言和提取 | M | 不变 | Postman（`event` 的 `test` / `prerequest`）、Bruno（`tests`、`script:post-response`）、Insomnia（after-response）里常见的写法按模式识别：`pm.response.to.have.status(200)`、`pm.expect(pm.response.code).to.eql(…)`、`pm.expect(json.a.b).to.eql(…)`、`pm.expect(pm.response.responseTime).to.be.below(…)`、`pm.response.to.have.header(…)`、`res.status`、`expect(res.body.a).to.equal(…)` 等转成已有断言；`pm.environment.set` / `pm.collectionVariables.set` / `bru.setVar` 的值是响应 JSON 路径或响应头时转成提取（M2 使它在手动发送时也生效，其他接口里的 `{{名称}}` 不用改）。转不了的语句原文追加到接口说明（代码块），并进 M1 的报告。不执行任何 JS | 已完成 |
| 6 | R6（部分） | JWT Bearer 认证；OAuth 2.0 Implicit | M | +1（`Auth` 多一种、`Grant` 多一种） | JWT Bearer：发送前现签，算法 HS256/384/512、RS256/384/512、PS256（含 384/512）、ES256/384、EdDSA，header 和 payload 是 JSON、可用模板函数和秘密变量（`iat` / `exp` 常用 `{{timestamp()}}`），密钥可放秘密变量，可放进请求头或 Query、前缀可改。在 `cyberapi-core` 复用 bridge 已用的 `jsonwebtoken` 10（rust_crypto 后端，`rsa` / `p256` / `p384` 已在 `Cargo.lock`）；`make check-web` 通过，`web` profile wasm 体积变化：49,962,492 → 50,926,799 bytes（+964,307 bytes / +942 KiB）。Implicit 与授权码共用浏览器回调，从片段里取 `access_token`。两者可继承目录 / 项目，Postman、Insomnia、Bruno、OpenAPI（Implicit）导入时对应进来、Postman（及 OpenAPI）导出写回。Device Code、`private_key_jwt`、Token Exchange 不在这一批 | 已完成 |
| 7 | R12（部分） | 导入 Thunder Client、Yaak、Apidog | S（每种） | 不变 | 各一个导入器，一种一个提交：Thunder Client 的集合与环境导出；Yaak 的导出 JSON（工作区、目录、请求、环境）；Apidog 的项目导出（带环境和示例，比它导出的 OpenAPI 多）。都接 M1 报告。Paw / RapidAPI、GraphQL SDL 不在这一批 | 已完成 |
| 8 | R2 | 读取系统代理和 PAC | S–M | 不变 | 交给系统算，**不引入 JS 引擎**：macOS 用 SystemConfiguration 读静态代理、PAC 用 `CFNetworkCopyProxiesForAutoConfigurationScript`；Windows 用 `WinHttpGetIEProxyConfigForCurrentUser` + `WinHttpGetProxyForUrl`（含 WPAD）；Linux 只读环境变量和手填。优先级：接口 / 项目手填 > 环境变量 > 系统；设置里可关。只在桌面，网页版由 bridge 代发不涉及 | 已完成 |
| 9 | R11（部分） | 导出 HAR、`.http` | S | 不变 | 项目导出多两种格式（与已有的导入对称）；Insomnia、Bruno 导出不做 | 已完成 |

### 二、其余候选（未排期）

| 编号 | 功能 | 规模 | 现状与说明 |
|---|---|---|---|
| R4 | 环境颜色（各环境可选色，不只“生产环境”） | S，+1 | D6 只有生产标记 |
| R5 | XML 响应的 XPath 过滤与断言 | S–M | JSON 有 JSONPath，XML 只能按文本 |
| R6（其余） | OAuth 2.0 的 Device Code、`private_key_jwt`、Token Exchange | M | JWT Bearer 和 Implicit 在迁移批；`private_key_jwt` 可复用那里的 JWT 签名 |
| R8 | 按响应 Schema 生成数据的 Mock；按 Query / 请求体条件选示例；延迟和状态码 | M | 已完成：示例名的 `[key=value]` / `[header:k=v]` / `[body:a.b=v]` 条件，`x-mock-dynamic` 按响应 Schema 加 Faker 生成，`x-mock-status`，`x-mock-delay`（见 FEATURES 的“Mock 服务”） |
| R10 | 外部密钥库取值（1Password `op read`、HashiCorp Vault、云厂商 Secrets Manager） | M | 无 |
| R11（其余） | 导出 Insomnia、Bruno | S–M | 不做（2026-11-22）；HAR、`.http` 在迁移批 |
| R12（其余） | 导入 Paw / RapidAPI、GraphQL SDL | S（每种） | Thunder Client、Yaak、Apidog 在迁移批 |
| R13 | SOAP / WSDL：导入 WSDL 生成操作和信封骨架 | M–L | 无 |
| R14 | gRPC-Web | M | 无 |
| R15 | 本机代理录制流量，挑选成接口 | L | HAR 导入覆盖一部分 |
| R16 | 接口上的评论 / @提及，项目变更通知（Webhook、飞书、Slack） | M–L | 有版本对比（G8），没有“为什么改”和通知；与已否决的审计日志不同 |
| R18 | HTTP/3、Unix Socket、主机映射（DNS 覆盖） | M | 小众，按需求再做 |

优化点（不改数据模型）：全局历史（跨项目、按状态码过滤、耗时趋势）；Cookie 可选按项目隔离（现在所有项目共用）；运行结果保留成报告历史并与上次对比；复制为代码加 Kotlin OkHttp、Dart、Ruby、PowerShell、wget；超过 64 MB 的响应直接流式写文件；屏幕阅读器和全键盘可达性检查。另见上面待做的 UI-8、UI-9、F17、MAINT-1。

2026-12-06 起，这些候选的分档见下文“定位 D 之后的规划（2026-12-06）”里的“其余候选的分档”。

## 定位 D 之后的规划（2026-12-06）

> 维护者于 2026-12-06 逐项确认。产品定位定为**自托管的小团队协作**（5–50 人，对照 Hoppscotch 自托管版、Postman 团队版），从 Postman / Insomnia 迁来的个人开发者为辅。本节重新讨论了此前不做的 A5、Q2、Q10、G7、H3，结论取代上文“下一轮候选功能”“明确不做（2026-11-01）”里对这五项的否决。其余否决不变：C1 里 SigV4 以外的签名类认证、网页版 WebSocket、Vim 模式、jq、SAML / LDAP / 审计日志、预览标签、A4c、Q8、E4 / C3。
>
> 术语以根目录 [CONTEXT.md](../CONTEXT.md) 为准。三条架构决策见 [adr/0001](./adr/0001-git-directory-format-and-one-way-mirror.md)、[adr/0002](./adr/0002-scripts-are-pure-computation.md)、[adr/0003](./adr/0003-script-variable-writes-go-to-runtime-layer.md)。
>
> 每条要求前的标记：**已定**＝维护者已确认，不得改；**默认**＝规划时替维护者定下，照做，实施中发现不可行时停下来问；**待定**＝动手写这一项的代码之前先问维护者。

### 批次

按批次顺序做；同一批里的各项互不依赖，可以并行。一项一个提交（可以拆成多个），提交信息写编号。规模的记法同上（S / M / L；L 先写设计文档，经维护者确认后再写代码）。“数据模型 +1”指 `cyberapi_core::version::MODEL` 在实施时的当前值上加一（2026-12-06 为 26），并照 AGENTS.md 顾及 `Call` / `dispatch` / `BridgeStore`、同步、备份、导出、MCP。

| 批次 | 编号 | 功能 | 规模 | 数据模型 | 依赖 | 状态 |
|---|---|---|---|---|---|---|
| 0 | PERF-17 | 网页版体积预算与 CI 检查 | S | 不变 | — | 已完成 |
| 0 | A5-spike | Boa 原型验证（不合并依赖） | S | 不变 | — | 已完成 |
| 0 | DIST-1 | 安装渠道：Homebrew tap、winget、Scoop | S | 不变 | — | 已完成 |
| 0 | R4 | 环境颜色 | S | +1 | — | 已完成 |
| 0 | R19 | Cookie 可按项目隔离 | S–M | 不变（Cookie 表加列） | — | 已完成 |
| 0 | — | 更正上文 R8 的状态（已完成） | — | — | — | 已改 |
| 1 | B12 | 目录格式：导出、按 id 导回、命令行直接运行 | M | 不变 | — | 已完成 |
| 1 | G9 | bridge 端 git 镜像（单向） | M | 不变（服务器加表或列） | B12 | 已完成 |
| 2 | G7 | 定时监控（含监控凭据、通知渠道） | M–L | 不变（服务器加表） | — | 待做 |
| 2 | A12 | 运行记录（手动运行与监控共用） | M | 不变（加表） | 与 G7 一起做 | 已完成 |
| 2 | R16a | 项目变更通知 | S | 不变 | G7 的通知渠道 | 待做 |
| 3 | A5 | 前置 / 后置脚本（先写设计文档） | L | +1 | A5-spike | 待做 |
| 3 | A5b | 监控与 MCP 执行脚本 | S–M | 不变 | A5、G7 | 待做 |
| 4 | A13 | 共享脚本 | M | +1 | A5 | 待做 |
| 5 | H3 | AI 动作 | M | 不变 | A5（“写脚本”这一个动作） | 待做 |
| 6 | G10 | 部署后自检页 | S–M | 不变 | G7、G9、H3 | 待做 |
| 6 | G9b | 从镜像仓库导入 | S | 不变 | G9 | 待做 |

A5 的设计文档（`docs/scripts-design.md`）可以和第 1、2 批同时写。

### 第 0 批

#### PERF-17 网页版体积预算

- 已定（2026-12-06 基线实测，`make web-release`）：`cyberapi-web/www/wasm/cyberapi_web_bg.wasm` 原始大小为 `26,423,819` bytes（25.20 MiB），`.wasm.zst` 大小为 `7,841,059` bytes（7.48 MiB）。
- 默认：预算＝实测的 `.wasm.zst` 大小加 10%，即 `8,625,164` bytes（8.23 MiB，余量 `784,105` bytes），写入 [`scripts/wasm-size.sh`](../scripts/wasm-size.sh) 的 `BUDGET_ZST_BYTES` 常量；超出就失败，并打印实际值和预算。
- 默认：在 `.github/workflows/package.yml` 构建 release 页面的步骤之后调用它（并确保 Ubuntu 打包与 `Dockerfile` 安装 `zstd`）；已通过 `actionlint`。
- 默认：此后每个给网页版加依赖的提交（A5、A13、H3 等），都在提交说明和本节记下体积变化（写法同上文 R6）；需要提高预算时先问维护者。

#### A5-spike Boa 原型验证

- 已完成（2026-12-06，未合并进 `main` 依赖，详见证据 [scripts-design.md](./scripts-design.md) §1）：
  1. **网页版 `.wasm.zst` 增量**：`boa_engine 0.22.0`（`default-features = false, features = ["js"]`）+ `CryptoJS` 垫片使 `cyberapi_web_bg.wasm` 从 `26,423,819` 增至 `29,779,685` bytes（`+3,355,866` bytes），`.wasm.zst` 从 `7,841,059` 增至 `8,566,237` bytes（`+725,178` bytes / `+708.18 KiB`，`+9.25%`），占用了 `PERF-17` 10% 余量（`784,105` bytes）的 92.5%，仅余 `58,927` bytes；第 3 批正式实现 `A5` 时大概率需维护者确认上调预算；
  2. **105 行脚本耗时**（200 次运行）：原生 `--release` Context 创建 `0.443 ms`（P95 `0.825 ms`）+ 脚本 eval `0.353 ms`（P95 `0.372 ms`）；wasm32（Node v24）Context 创建 `1.036 ms`（P95 `2.625 ms`）+ 脚本 eval `0.880 ms`（P95 `1.064 ms`）；
  3. **沙箱限制**：`RuntimeLimits` 可拦死循环、`String.repeat` 与无限递归，但 `loop_iteration_limit` 按单帧计数（存在跨帧放大），且 `RuntimeLimits` 与 `HostHooks::max_buffer_size` 不限制普通 JS 字符串拼接倍增（22 次循环可分配 32 MiB+ 字符串）和单次灾难性正则回溯（24 个 `a` 耗时 `283.91 ms` / wasm `707.23 ms`）；已给出第 3 批应对方案（bridge 侧短生命周期沙箱子进程 + 网页侧 Web Worker 可终止执行）待维护者审阅；
  4. **`CryptoJS` 兼容**：基于 Rust `NativeFunction`（复用现有 `md-5` / `sha1` / `sha2` / `hmac` / `base64`）+ `WordArray` 包装，已验证 `MD5` / `SHA1` / `SHA256` / `SHA512` / `HmacSHA256` 与 `enc.Hex` / `enc.Base64` / `enc.Utf8.parse` 全部通过标准测试向量。

#### DIST-1 安装渠道

- 已定：Homebrew（自己的 tap，用 cask）、winget、Scoop，都由 release 工作流自动更新。AUR、Flathub 以后再说。nightly 不进这些渠道。
- 默认：Homebrew 的 cask `cyberapi` 指向 Release 里的 macOS `.dmg`（aarch64、x86_64 各一个），sha256 取自 `SHA256SUMS`。桌面版自带更新检查，所以 cask 写 `auto_updates true`。
- 默认：Windows 现在只出 zip。winget 清单用 `InstallerType: zip` 加 `NestedInstallerType: portable`；Scoop 清单带 `checkver` / `autoupdate`。
- 已定：Homebrew tap 仓库为 `vicanso/homebrew-tap`（`Casks/cyberapi.rb`），Scoop bucket 仓库为 `vicanso/scoop-bucket`（`bucket/cyberapi.json`），winget 包标识为 `vicanso.CyberAPI`；CI 推送密钥为 `PACKAGE_PUBLISH_TOKEN`（推 Homebrew tap 与 Scoop bucket）和 `WINGET_TOKEN`（提交 `microsoft/winget-pkgs` PR），未配置密钥时只生成并校验清单、打印告警并跳过推送。
- 文档：`docs/INSTALL.md` / `docs/INSTALL_zh.md`；改了工作流跑 `actionlint`。

#### R4 环境颜色

- 已完成（2026-12-06，`cyberapi_core::version::MODEL` 26 → 27）：
  - 核心与导入/导出：`EnvironmentColor`（红/橙/黄/绿/蓝/紫/灰）存进 `ProjectSettings.environment_colors`，标记生产且未设自定义色时自动回退为红色；支持从 Insomnia、Yaak 导入环境颜色（就近映射），并在 CyberAPI 完整项目 JSON 导出中保留环境颜色与生产标记（密钥仍脱敏）。
  - 界面与状态：新增 `src/views/env_color.rs`，在标题栏切换器、独立窗口（F7）切换器及下拉/变量层级菜单中显示色点与配色徽章，在“管理环境…”中添加颜色调色板选择器，删除环境时同步清理颜色与生产标记；已通过 `make lint`、`cargo test --all`、`make check-web`。

#### R19 Cookie 可按项目隔离

- 已定：可以按项目隔离；默认仍然所有项目共用。
- 已完成：
  - 模型与偏好：`crates/cyberapi-core` 新增 `CookieScope`（`Shared` / `Project(CollectionId)`）与 `WorkspacePrefs::isolated_cookies`（读者自己的设置，不进项目、不同步）；启用仅写入当前项目自己的 Cookie 罐，关闭后回到共用并保留项目内的 Cookie。
  - 存储与协议：`CookieStore`（`list` / `put` / `delete` / `clear`）增加 `CookieScope` 参数并在 `MemoryStore` 与 `conformance` 补齐隔离、缺项目 `NotFound`、删项目级联及 `Probe::rows_of` 检查；`TursoStore` 追加步骤 8（`cookies_v2` 复合主键 `(collection, key)`）；`cyberapi-store-sql` 新增 PostgreSQL / MySQL 迁移 `0013_cookie_scope.sql` 及按项目隔离权限检查；同步更新 `cyberapi-store-bridge` 的 `Call`、`dispatch`、`BridgeStore` 与 `changes_project`。
  - 发送与界面：`Sender.cookie_scope` 贯通单次发送、运行器、压测、WebSocket / GraphQL WS / gRPC 流式、`cyberapi-cli` 及 MCP `send_api`；`CookiesEditor` 新增“按当前项目隔离 Cookie”开关与作用域说明；同步更新 `locales/{en,zh-CN}.toml` 与 `docs/FEATURES*.md`，并已通过 `make lint`、`cargo test --all`、`make check-web`、`make test-sql`（PostgreSQL + MySQL）、`wasm-size.sh`（`.wasm.zst` `7,857,122` 字节，小于 `8,625,164` 预算）与浅深色桌面真窗口截图核对。（A5 之后脚本里的 `pm.cookies` 沿用此 `CookieScope`。）

### 第 1 批

#### B12 目录格式

- 已完成（2026-12-06）：
  - 核心与服务：`crates/cyberapi-core/src/dir_format/`（`cyberapi.yaml`、`_folder.yaml`、`<slug>.yaml`，确定性键序、`order` 排序、`\n` + `|` 块标量、`extra` 排序、`secret: true` 脱敏、高于 `MODEL` 拒绝、`remap_ids`）与 `ExportFormat::Directory`（仅项目导出可见，目录菜单除外）；`crates/cyberapi-service/src/dir_zip.rs`（`.cyberapi.zip` 双端打包/解包，4096 项 / 64 MiB 限制）；`crates/cyberapi-cli` 直接运行目录、`cyberapi.yaml` 与 `.zip`。
  - 状态与界面：`WorkspaceState`（本地 10 秒撤销与服务器工作副本 / `LocalItems` 保留）、`DashboardState::create_from_dir`、`ProjectDiffView`（与 G8 共用）及 `import_dir_preview` / `import_dialog`（同 ID 精确对齐预览、跨项目重新生成 ID 副本预览、桌面目录读写与网页 `.zip` 导入导出）；中英文文案内置 `locales/{en,zh-CN}.toml` 及 `docs/IMPORT*.md` / `docs/CHECKS*.md` / `docs/FEATURES*.md`。
  - 体积门禁实测（`make web-release && ./scripts/wasm-size.sh`）：`cyberapi-web/www/wasm/cyberapi_web_bg.wasm` `27,188,653` bytes（25.93 MiB），`.wasm.zst` `7,971,433` bytes（7.60 MiB），低于 `8,625,164` bytes 预算（余量 `653,731` bytes）。
- 已定：
  - 这是 CyberAPI 自己的格式：一个接口一个 YAML 文件，目录结构照搬接口树；每个项目、目录、接口、环境、变量都写上它的 ULID。
  - 导回时按 id 精确对齐、整份覆盖。先给出完整的预览（新增、删除、改名、移动、改了内容），复用历史版本对比（G8）的界面；确认后才写入。**不**用上文“重新导入”那套按方法和路径匹配、保留读者的值的规则。
  - 本地项目：整份替换，10 秒内可以撤销（同 F6）。服务器项目：写进工作副本、标未同步，经正常的同步推上去，冲突照旧由读者选择；推送和替换都要经过 `LocalItems::syncable` / `restore`。
  - 本地项目和服务器项目都能用。`cyberapi-cli run` 可以直接读这个目录。
  - 不写进去的：秘密变量的值（只写名字）、OAuth 令牌、响应历史。写进去的：响应示例、请求和响应的 Schema、断言、提取；A5 之后还有脚本，A13 之后还有共享脚本。
- 默认：
  - 布局：根目录的 `cyberapi.yaml` 写格式版本（等于 `MODEL`）、项目 id、名称、说明、项目设置、环境、共用和各环境的变量、子项顺序；每个目录是一个子目录，里面的 `_folder.yaml` 写目录 id、名称、目录设置、目录变量、子项顺序；每个接口是一个 `<名称的 slug>.yaml`。
  - 文件名只为好读，**对齐只认文件里的 id**；同一级里重名时，文件名后加 id 的前 8 位。同一级的顺序只看父级里的 `order: [id, …]`，不看文件名。
  - 确定性：键的顺序固定，空字段不写，多行文本（请求体、说明、脚本）用块标量 `|`，换行一律 `\n`。同一份内容导出两次必须逐字节相同（加测试）。
  - 文件里的项目 id 与导入目标相同时，按 id 对齐；不同时（包括“导入为新项目”），所有 id 重新生成，相当于复制，并在预览里写明。
  - 格式版本高于本应用的 `MODEL` 时拒绝，并提示升级；`HttpRequest.extra` 原样保留。
  - 规则放在 `cyberapi-core`，写成纯函数：项目内容 ⇄ `(相对路径, 文本)` 列表。只有桌面和命令行读写磁盘。
  - 网页版：导出为一个 zip 下载，导入时选 zip。所选的 zip 库要能编译到 wasm32（跑 `make check-web`），不行就先问维护者。
  - 入口：导出放进现有导出弹窗的格式列表，导入放进导入弹窗（选目录或 zip）。
- 文档：`docs/IMPORT*.md`（新格式和导回规则）、`docs/CHECKS*.md`（命令行）、`docs/FEATURES*.md`，两种语言都要改。

#### G9 bridge 端 git 镜像

- 已完成（2026-12-06）：
  - 核心与协议：`crates/cyberapi-core/src/dir_format` 新增 `mirror_dir`（`<团队名，或 personal-用户名>/<项目名 slug>-<项目 ID 前 8 位>`）；`ProjectVersion` 新增 `mirror_unpushed` 字段；`VersionStore` 与 `cyberapi-store-bridge` 新增 `mirror_unpushed` / `VersionsMirrorUnpushed`。
  - 存储与多副本顾问锁：`crates/cyberapi-store-sql` 追加 PostgreSQL / MySQL 迁移 `0014_git_mirror.sql`（`git_mirror_projects` 与 `git_mirror_queue`，无级联外键以保留删项目推送）；新增共享多副本顾问锁模块 `leader.rs`（`LeaderKey::GIT_MIRROR` 与供 G7 复用的 `LeaderKey::SCHEDULER`，使用池外独立连接）；在 `touch`、`update`、`replace`、`transfer`、`rename_team`、`delete` 事务内落库队列并在提交后唤醒后台队列（每项目队列上限 100）。
  - Bridge 与 git 引擎：`cyberapi-bridge` 引入仅用于服务端的 `git2 0.21`（`vendored-libgit2`、`vendored-openssl`、`https`、`ssh`）+ `libz-sys/static`；实现 bare 缓存仓库子目录写入 / 清理 / 重命名 / 删除、HTTPS 令牌与 SSH 私钥 + `known_hosts` 验证、不强制覆盖（non-fast-forward 时重拉远端提交再重放子目录）以及 CLI / 环境变量选项；同步更新 `Dockerfile`、`deploy/helm/cyberapi` 与双语部署/特性文档。
  - 界面反馈：`WorkspaceState` 与 `VersionsView`（历史版本弹窗）为推送失败的修订及当前最新未推修订显示“镜像未推送”标记，待下次推送成功后自动消除；已通过 `make lint`、`cargo test --all`、`make check-web`、`make test-sql`（PostgreSQL + MySQL）与深浅色桌面真实窗口截图核对（本机未装 `helm`，已校验 `values.yaml` 语法与模板结构）。
- 已定：
  - 只对服务器项目。部署级：由运维在 bridge 的启动选项里配置（命令行参数、环境变量、Helm values），不在界面里配。
  - 单向：只往仓库写，不读仓库，也不接收 webhook。git 里的改动要回到 CyberAPI，由人用 B12 导入（G9b 之后可以省掉 clone 这一步）。
  - 仓库地址是运维配的，允许内网地址，不受 `TargetPolicy::PublicOnly` 和 `--allow-target` 的限制。
  - 推送失败不影响同步：同步照常成功，失败写进 bridge 的日志，并在该项目的历史版本里标“镜像未推送”；下次推送成功时把落下的一并补上。
  - 已定（2026-12-06 维护者确认）：仅在 `cyberapi-bridge` 运行时引入静态链接的 `git2 0.21` + `libz-sys/static`，不进入桌面端或 Wasm 端依赖，保持 distroless 运行镜像不变。
- 默认：
  - 内容是 B12 的目录格式。仓库里每个项目一个子目录：`<团队名，或 personal-用户名>/<项目名 slug>-<项目 id 前 8 位>/`。项目改名时子目录跟着改名，项目删除时删掉子目录并提交。
  - 时机：项目的修订号每次递增并落库之后（同步、改项目名、改项目设置等），排进按项目串行的后台队列。一次修订对应一个提交，提交信息为 `<项目名>: r<修订号> by <用户名>`；作者是做那次写入的账号，提交者是选项里配置的身份。
  - 选项（名字实施时照现有选项的风格定）：仓库地址、分支（默认 `main`）、凭据（HTTPS 令牌或 SSH 私钥文件）、提交者的名字和邮箱、可选的团队 / 项目白名单（不填＝全部）。
  - 不用 force push。远端有别人的提交时，先拉取，在它上面只改本项目的子目录再提交；仍然失败，就按“镜像未推送”处理。
  - 已定：Helm 的 `replicaCount` 可以大于 1。多个 bridge 实例时只能有一个在推送，使用数据库顾问锁选出（PostgreSQL advisory lock / MySQL `GET_LOCK`），与 G7 的调度共用这套机制。
  - “镜像未推送”的标记存在服务器上（历史版本表加列，或新建一张表）。迁移只追加，跑 `make test-sql`。
- 文档：`docs/DEPLOY*.md` 两种语言、`deploy/helm/cyberapi` 的 values 和模板，跑 `make helm-lint`。

### 第 2 批

#### G7 定时监控（**已完成**）

- 已定：
  - 编辑者在服务器项目里给一个目录（或整个项目）建监控：选环境，填 cron 表达式。最短间隔由运维的启动选项限制，默认 5 分钟。失败重试沿用运行器（A9）的设置。
  - bridge 按计划运行。请求照 bridge 现有的发往地址规则：只发往公网，`--allow-target` 放行的网段除外。
  - 每个监控保留最近若干次结果（存为 A12 的运行记录），界面上能看到每次哪条断言失败、实际值是什么。
  - 只在状态变化时通知：通过变成失败，或失败变成恢复。渠道是通用 webhook，外加飞书、钉钉、企业微信、Slack 的消息格式预设。不做邮件。
  - **监控凭据**：每个监控有自己一套秘密变量的值。创建监控时列出这个目录用到的秘密变量，为监控单独填写；能编辑监控的人可以改，但看不到原值；加密存在服务器上。不使用任何读者自己的秘密变量值和 OAuth 令牌。
  - OAuth：客户端凭据和密码这两种，由 bridge 用监控凭据自己申请令牌；授权码 + PKCE 和隐式授权这两种需要浏览器，用到它们的接口在监控里标为“跳过”，并写明原因。
  - 每次运行有自己独立的会话级运行时变量层，用完即弃，不碰任何读者的那一层。
  - A5 完成前只跑断言和提取；脚本由 A5b 接上。
  - 不做：可用率和耗时趋势图表、多地域执行、SLA 报告、值班升级。
- 默认：
  - 权限：查看者能看监控和结果，不能建、改、删，也不能手动触发；编辑者和管理者都可以。
  - 监控、监控凭据、通知渠道都**不是项目内容**：不递增项目修订号，不进工作副本、目录格式、git 镜像、备份、导出、MCP，只存在服务器上（新表；迁移只追加；store 加方法时照规则改 `Call` / `dispatch` / `BridgeStore`；跑 `make test-sql`）。
  - 通知渠道属于项目，与 R16a 共用，由编辑者和管理者配置；每个监控勾选发往哪些渠道。webhook 地址是用户填的，所以发送照 bridge 的发往地址规则，与代发请求相同。
  - 通知内容：项目、监控名、环境、状态变化、失败的接口和断言（实际值截断到 1 KB、秘密值打码），以及网页版结果页的链接。
  - 调度器在 bridge 进程内；监控发出的请求计入 `--max-sends` 的全局并发额度。多实例时的互斥见 G9 的待定，两者共用一套。
  - 选项：最短间隔（默认 5 分钟）、每个监控保留的运行记录数（默认 50）。
  - 入口：项目菜单和命令面板里的“监控…”。网页版和登录后的桌面版（对服务器项目）都有，本地项目没有。
  - 已定（2026-12-06 维护者确认）：bridge 新增 `--monitor-key-file <路径>` / `CYBERAPI_BRIDGE_MONITOR_KEY_FILE`（及 Helm Secret 挂载），指向 32 字节主密钥文件，用于服务器端加密保存监控凭据；未配置时界面禁用监控凭据输入并说明原因，不含秘密变量的目录或项目仍可建监控。
- 文档：`docs/FEATURES*.md`、`docs/CHECKS*.md`（新增“监控”一节）、`docs/DEPLOY*.md`（选项），两种语言都要改；Helm chart 也要跟上。
- 实现摘要：`crates/cyberapi-core/src/monitor.rs`（`CronSchedule` 5 段式 UTC 与最短期隔校验、`Monitor`、`NotificationChannel`、`secret_variables_used`、`should_notify`、`format_monitor_alert` 5 种消息格式），`MonitorStore` / `BridgeStore` / `SqlStore`（`0016_monitors.sql`、AES-256-GCM 监控凭据加解密、`LeaderKey::SCHEDULER` 租约与多副本选主、PostgreSQL + MySQL 一致性集成测试），`cyberapi-bridge/src/monitor.rs` + `notify.rs`（全局并发计数调度与执行、浏览器 OAuth 跳过、Webhook 发送与深链接），`MonitorsState` + `src/views/workspace/monitors/`（监控列表 / 表单与监控凭据 / 通知渠道页）及 `RunRecords` 按监控筛选与 `#project=…&monitor=…&run=…` 深链接；Helm chart、双语文档与双端门禁验证通过。

#### A12 运行记录

- 已定：手动运行（运行器）和监控的结果存在同一处，用同一个界面；保留最近 N 次；能和上一次对比。
- 默认：
  - 记什么：谁触发的（某个读者，或某个监控）、环境、开始时间、总耗时，以及每个接口的状态码、耗时、断言结果（A5 之后还有 `pm.test` 的结果）。失败的实际值截断到 1 KB、秘密值打码。**不存响应体**。
  - 存在哪：服务器项目存在服务器，本地项目存在本机库；可见范围与响应历史相同。新表，迁移只追加。
  - 手动运行的记录每个项目保留最近 20 次；监控的按 G7 的选项。
  - 对比：两次运行按接口对齐，列出新失败的、新通过的、耗时变化明显的接口。
  - `cyberapi-cli run` 不写运行记录（它读的是文件，不连存储），照旧输出 JUnit / HTML。
  - 运行弹窗结束后可以打开运行记录；现有的导出 JUnit / HTML 也能从运行记录里导。
  - 实现摘要：`crates/cyberapi-core/src/run_record.rs`（`RunRecord`、`RunTrigger`、`RunStepRecord`、`CheckRecord`、`sanitize_text` 先打码再按 UTF-8 边界截断 1 KB、`report_cases`、`compare_runs`），`RunRecordStore` + 一致性检查（`MemoryStore` / `TursoStore` 迁移 v9 / `SqlStore` `0015_run_records.sql` + `add_monitor_run` / `BridgeStore` `Call::Runs*`），`RunState` 自动落库、`RunRecordsState`、`src/views/workspace/run_records_dialog.rs` 与 `run_records_compare.rs`；`cargo test --all`、`make check-web`、`make test-sql` 与隔离桌面 Retina 双主题中英文截图验证通过。

#### R16a 项目变更通知（**已完成**）

- 已定：服务器项目同步成功后，往项目的通知渠道发一条消息（如“张三同步了 3 处修改”），附上历史版本对比的链接；复用 G7 的通知渠道。接口上的评论和 @提及不做。
- 默认：每个渠道可以分别勾选“监控”和“项目变更”。消息里按 G8 的对比给出新增、删除、修改、移动的数量。一次同步发一条，不合并。不经过同步的写入（读者的设置、响应历史）不通知。
- 实现摘要：`crates/cyberapi-core/src/versions.rs`（`ChangeSummary`、`ProjectChanges::summary`、`ProjectChangeAlert` 与 5 种渠道格式的 `format_project_change_alert`），`cyberapi-store-sql`（`ProjectSyncEvent`、`MonitorRunner::on_project_synced`、`Scoped::keep_version`/`replace` 提交后触发，保留 `saved_by` 不变且非同步写入与无改动提交不通知），`cyberapi-bridge`（`notify::send_project_sync_notifications` 全局并发受控 Webhook 发送与 `--public-url` 版本对比深链接、`MonitorService::flush_notifications` 与 PostgreSQL + MySQL / E2E 集成测试），`src/this_build.rs`（`#project=…&version=<id|latest>` 深链接）与 `src/views/workspace/{versions_dialog,monitors/mod,palette}.rs`（直达历史版本对比、`历史版本…` 内**通知渠道…**快捷按钮与命令面板入口）；双语文档、SQL/E2E、隔离 UI 截图与双端门禁验证通过。

### 第 3 批

#### A5 前置 / 后置脚本（**已完成**）

先写设计文档 `docs/scripts-design.md`，交维护者确认后再写代码。设计文档至少要写清：逐个列出支持的 `pm.*` / `bru.*` 成员；沙箱限制怎样实现（A5-spike 的结论）；数据模型字段；各端在哪里执行；console 面板；脚本出错时怎样表现；网页版体积的变化。

- 已定（见 ADR 0002、0003）：
  - 前置和后置两种，可以挂在接口、目录、项目上。
  - 只做计算：不能读写文件，没有网络（不提供 `pm.sendRequest`），没有 `require`，不加载任何远程代码。每次执行限时间、限内存。
  - 兼容 `pm.*` 和 `bru.*` 的常用部分：读写变量、改请求、读响应、`pm.test` / `expect`，以及 crypto-js 常用的哈希和 HMAC。
  - 引擎用 Boa。
  - 脚本写的变量（`pm.environment.set`、`pm.collectionVariables.set`、`pm.globals.set`、`pm.variables.set`、`bru.setVar`、`bru.setEnvVar` 等）全部写进会话级运行时变量，不改项目内容。
  - 会话级运行时变量改为持久化：按读者、按项目一份，不同步给队友、不进备份。打开项目时直接读，不再用各接口最近的响应重算（即现在的 `WorkspaceState::hydrate_extractions`）。
  - 有 console 输出面板。
- 默认：
  - 执行顺序：前置脚本按项目 → 外层目录 → 内层目录 → 接口的顺序执行；收到响应后按同样的层级顺序，先提取，再执行后置脚本，最后跑断言。
  - 前置脚本抛错：不发送，显示错误和出错的脚本位置。后置脚本抛错：响应照常显示，这一段脚本记为一条失败的测试。
  - 脚本能读到秘密变量的真实值（签名要用）；console 输出和历史里照 `secrets::mask_sent` 打码。
  - `pm.test` 的结果和断言列在一起，进入运行器的结果、运行记录、命令行的 JUnit / HTML、MCP 的回答。
  - 执行位置：网页版在页面里执行（Boa 编成 wasm），跑完再交给 bridge 发送，查看者发送时也执行；桌面和命令行在本机执行。运行器每个请求都执行；压测只执行前置脚本。
  - 运行时层持久化的位置：桌面存本机库，用 F18 的主密钥加密（这一层常有令牌）；网页版随账号存在服务器，与读者的设置同处。仍是每个项目一份、不分环境，与现在一致；变量弹窗里可以清空。
  - M3 的改动：能按模式转成断言和提取的照旧转（声明式优先）；转不了的不再追加到接口说明，而是原样导入为脚本；导入报告只列仍然用不了的调用（如 `pm.sendRequest`、`require`）。以前导入时已追加到说明里的代码块不做迁移。
  - 数据模型 +1。导出到 Postman 时把脚本写回 `event`；OpenAPI、HAR、`.http` 不导出脚本；B12 目录格式带上脚本；MCP 读接口时给出脚本文本，允许修改时可以写脚本。
- 文档：`docs/FEATURES*.md`、`docs/CHECKS*.md`、`docs/IMPORT*.md`（M3 的变化），两种语言都要改。
- 实现摘要（commit `ba70a25`）：按已确认设计 [`docs/scripts-design.md`](./scripts-design.md) 将 `MODEL` 升至 `28`，新增 L1 纯计算沙箱 `crates/cyberapi-script`（`boa_engine 0.22.0`、`ThreadedScriptRunner` 1,000 ms OS 线程超时 + `WasmScriptRunner`、`pm.*` / `bru.*` / `CryptoJS` + `require('crypto-js')` / `URL` / `atob`/`btoa` / Chai `expect`），新增 `PrefStore::{runtime_values, set_runtime_values}`（Turso 主密钥加密 / SqlStore 按账号与项目作用域隔离并允许 Viewer 读写 / BridgeStore 转发）并移除 `WorkspaceState::hydrate_extractions`，接入 `send_detailed`、运行器、压测（仅前置只读快照）、`cyberapi-cli`、Postman / B12 / G8 与 M3 导入导出改造，以及 `Scripts` 标签页、项目/目录设置脚本编辑、`Console` 面板、前置错误卡片、合并测试统计与变量弹窗运行时变量显隐/单条删除/清空；桌面/Wasm/CLI/Service 检查通过，发布包 `.wasm.zst` 为 `8,885,765` B（预算 `9,646,899` B）。

#### A5b 监控与 MCP 执行脚本（**已完成**）

- 已定：bridge 用同一个沙箱执行监控和 MCP `send_api` 的前置、后置脚本，限时间、限内存。脚本在 bridge 上同样读不到本机的环境变量和文件，沙箱本来就没有这些接口。
- 默认：监控里脚本写的变量进那次运行自己的运行时层（见 G7）；MCP 发送时进调用者的会话级运行时变量，与手动发送一致。
- 实现摘要：新增 `cyberapi-bridge/src/script_worker.rs`（`CapAllocator<System>` 64 MiB 硬堆上限、`--script-worker` 早期自举入口、`SubprocessScriptRunner` 清空环境变量 `.env_clear()` + 1,000 ms `SIGKILL` 超时 + 2 MiB 响应体截断与并发信号量），接入 `cyberapi-bridge/src/monitor.rs` 与 `mcp.rs`（`execute_send_api_with_scripts`），补充 `access.rs` 查看者运行时变量权限/隔离/不升修订号与删库清理测试以及 `cyberapi-bridge/tests/scripts.rs`（超时强杀、64 MiB OOM、环境变量与主机 API 隔离、大响应体省略、监控多步流转 + `CheckKind::ScriptTest` 告警、MCP `/v1/mcp` 持久化），同步更新 `docs/DEPLOY*.md`。

### 第 4 批

#### A13 共享脚本（**已完成**）

- 已定：不做插件系统。项目或目录上可以有一份 JS 模块，跟项目内容一起同步给全队。模块里 `export` 的函数既是模板函数（如 `{{sign(…)}}`），也是前置 / 后置脚本里可以调用的公共函数。它在同一个只做计算的沙箱里执行，不用安装，也不从外部加载。对外叫“共享脚本”，不叫“插件”。
- 默认：
  - 同名时就近：目录的共享脚本覆盖外层目录和项目里的同名函数，与变量的优先级一致；与内置模板函数同名时，内置的优先，并在编辑器里提示。
  - 当作模板函数用时，参数和返回值都是字符串；返回的不是字符串时按 JSON 序列化。
  - 输入提示里列出共享脚本导出的函数。
  - 凡是求值模板的地方都能用：发送、复制为代码、运行器、压测、监控、MCP、命令行。
  - 数据模型 +1。同步、备份、CyberAPI 格式导出、B12 目录格式都带上；Postman 等外部格式不带。
- 文档：`docs/FEATURES*.md`、`docs/CHECKS*.md`、`docs/IMPORT*.md`，两种语言都要改。
- 实现摘要：数据模型 `MODEL` 升至 `29`（`ProjectSettings.shared_script` / `FolderSettings.shared_script`）；`crates/cyberapi-core` 新增 `shared_script.rs`（纯 Rust 词法 `export` 扫描、`Project → 外层目录 → 内层目录` 就近覆盖、内置模板重名检测 `shadowed_builtins`、作用域模板补全与非修改多轮探针 `pending_shared_calls`）并接入 CyberAPI JSON 与 B12 YAML（`cyberapi.yaml` / `_folder.yaml`）；`crates/cyberapi-script` 通过 Boa `Module` + `NoExternalModuleLoader`（拒绝外部 `import`）在保护内建 globals 基础上先注入共享导出供前置/后置脚本调用，并在一次沙箱调用内批量求值模板函数（字符串参数、非字符串结果 `JSON.stringify`）；接入 `cyberapi-service`（发送、复制为代码、运行器、压测、MCP）、`cyberapi-cli` 与 `cyberapi-bridge --script-worker`（监控与服务端 MCP）；新增 `SharedScriptEditor`（实时导出函数列表、外层覆盖标注、内置重名琥珀色告警条）并接入项目设置/目录设置弹窗、接口脚本页可用函数横幅及项目/目录级 `{{` 输入提示。

### 第 5 批

#### H3 AI 动作（**已完成**）

- 已定：
  - 只在具体位置嵌几个动作。不做聊天，也不做能操作项目的助手，那部分交给外部 AI 经 MCP 完成。
  - 动作有四个：响应面板的“根据这个响应生成断言”；脚本编辑器的“用自然语言写或改脚本”；出错时的“解释这个错误响应”；请求体的“按描述或 Schema 生成示例”。
  - 模型统一用 OpenAI 兼容协议（Chat Completions）。桌面版由读者自己配置地址、模型和密钥；网页版由运维在 bridge 的启动选项里配置，经 bridge 转发，密钥不下发到浏览器。
  - 默认关闭，没配置时不显示任何入口。每次调用前都能看到要发出去的内容，秘密变量打码。
  - 桌面端未配置本地 AI 且已登录开启 AI 的服务器时，仅该服务器所属项目可复用服务器 AI 代理；纯本地项目绝不向团队服务器发送上下文（配置了本地 AI 时所有项目统一走本地 AI）。
- 默认：
  - AI 的产出只填进编辑器或显示为建议，读者确认后才写入；不自动保存，不自动发送。
  - 桌面版的密钥用 F18 的主密钥加密存放，不进项目、不同步、不进备份。
  - 网页版：bridge 新增一个转发接口，按账号限流。AI 端点由运维配置，允许内网地址（与 G9 同理）。
  - 发出去的内容里，响应体最多 32 KB，超出部分截断，并在预览里写明。
  - 边收边显示，复用 `cyberapi_core::ai_stream` 对 OpenAI 流的解析。
- 文档：`docs/FEATURES*.md`、`docs/DEPLOY*.md`（选项），两种语言都要改；Helm chart 也要跟上。
- 实现摘要：L0 `crates/cyberapi-core/src/ai_actions.rs` 提供 4 类脱敏提示词构造（`SecretValues` 替换为 `••••`、敏感头与参数脱敏、32 KB UTF-8 安全截断与截断标记）、OpenAI 兼容请求与流式/非流式解析；`cyberapi-store-bridge` 新增 `ai_status`/`stream_ai` 与纯 `futures` `EngineTransport::post_stream` 流式传输；`cyberapi-bridge` 新增 `--ai-endpoint`/`--ai-model`/`--ai-api-key`/`--ai-rate-limit`、`POST /v1/ai` 与 `POST /v1/ai/stream` 代理（拒收 `cat_` MCP 令牌、`TargetPolicy::Anywhere` 无重定向、按账号每分钟滑窗限流、`deploy/helm/cyberapi` `bridge.ai.*`）；GUI 新增 `ai_local.rs`（F18 主密钥加密存 `<data_dir>/ai.json` `0600`）、`states::ai`（严格区分本地覆盖、网页端代理与桌面端仅服务器项目回退，带非流式回退）、`views::ai_section`（**设置 → AI** 开关与实时测试连接）、`views::workspace::ai_actions`（路由标签、32 KB 截断告警、默认展开可折叠提示词预览、实时流式指标、断言勾选+实时核验 / 脚本与 4 空格 JSON 确认写入 / Markdown 错误解释）及四处按路由门控的界面入口；桌面/Wasm/CLI/Bridge/SQL 门禁与实窗巡检通过，发布包 `.wasm.zst` 为 `8,969,030` B（预算 `9,646,899` B）。

### 第 6 批

#### G10 部署后自检页（**已完成**）

- 已定：系统管理员第一次登录时显示一页检查结果：数据库、`--allow-target` 是否放行了内网、OIDC、git 镜像能否推送、AI 端点是否连得上、监控的调度器是否在运行。
- 默认：之后随时可以从设置菜单再打开。检查在 bridge 端执行，只有系统管理员能调用。每一项给出“正常 / 未配置 / 出错”，出错时写明原因，并链接到 `docs/DEPLOY*.md` 的对应小节。结果不保存。
- 实现摘要：`crates/cyberapi-core/src/self_check.rs` 定义 6 项 `CheckSection`、`SelfCheckStatus`（`Ok` / `Unconfigured` / `Error`）、URL 凭据脱敏、`docs/DEPLOY*.md` 对应锚点跳转及 `AppPrefs.seen_self_check`；`crates/cyberapi-store-bridge` 新增 `run_self_check`（`POST /v1/self-check`）；`cyberapi-bridge/src/self_check.rs` 严格校验系统管理员会话（拒收未登录、`cat_` MCP 令牌与非管理员 `403`）并实时探测数据库连通、`--allow-target` 内网范围、OIDC discovery、Git 镜像推送认证连通性（`git_repo::check_push_access`）、OpenAI 兼容 AI 端点连通性（`AiService::check_connectivity`）与监控调度器运行/凭据密钥状态，结果仅内存展示不落库；GUI 在 `server_local.rs`、`states::{app,server,self_check}` 与 `views::self_check_dialog`（含 `fixed_rem` 与 GPUI 窗口渲染单测）中实现网页端与桌面端首次管理员登录自动弹出一次，以及右上角设置菜单与桌面端 **设置 → 服务器** 随时重开与重跑。

#### G9b 从镜像仓库导入（**已完成**）

- 已定：G9 之后的小增量，只在配置了 git 镜像的部署上出现。编辑者在服务器项目菜单里选“从镜像仓库导入”，bridge 取镜像仓库里这个项目子目录的最新提交，交给 B12 的预览和导回流程。
- 实现摘要：`cyberapi-store-sql` 新增 `SqlStore::resolve_git_mirror_project`（统一校验 `--git-mirror-allow` 白名单、编辑者权限并查询最近推送目录及回退路径）；`cyberapi-bridge/src/git_mirror.rs` 与 `git_repo::fetch_project_dir` 新增 `POST /v1/git-mirror` 与 `POST /v1/git-mirror/import`（直接读取远端目标分支最新提交并按 `dir_format::root_project_id` 校验项目目录后读取 YAML 快照）；`WorkspaceState`（`probe_git_mirror` / `can_import_from_git_mirror` / `fetch_git_mirror_dir`）在“可编辑的服务器项目且部署允许镜像”时暴露菜单入口，于项目 `⋯` 菜单、`+` 新建菜单与命令面板（`⌘/Ctrl-K`）打开 `views::workspace::mirror_import_dialog`，直接复用 B12 按 ID 对齐的差异预览、刷新重拉及可撤销导入流程；全套桌面/PostgreSQL+MySQL 集成/Wasm 门禁与隔离真窗口 Retina 巡检均已通过（并修复直开服务器项目启动探测竞态），发布包 `.wasm.zst` 为 `8,987,968` B（预算 `9,646,899` B）。

### 其余候选的分档（2026-12-06）

| 分档 | 编号 / 内容 |
|---|---|
| 已排期 | R4、R16 中的项目变更通知（R16a）、Cookie 按项目隔离（R19）、运行报告历史（并入 A12） |
| 以后再说 | R10 外部密钥库（有了监控凭据之后再看需求）、R6 其余的 OAuth（`private_key_jwt` 可以用脚本加共享脚本拼出来）、R12 其余的导入、全局历史、更多语言的复制为代码、超过 64 MB 的响应直接流式写文件、无障碍（读屏和全键盘操作，等 GPUI 上游）、AUR / Flathub、接口上的评论和 @提及（R16 的其余部分） |
| 不做 | R5 XPath、R13 SOAP / WSDL、R14 gRPC-Web、R15 抓包录制、R18 HTTP/3 / Unix Socket / 主机映射、以文件为准的存储（Q2 原本的意思）、双向 git 同步、插件系统和插件市场、AI 聊天助手、监控的趋势图表 / 多地域 / SLA / 值班升级、邮件通知 |
