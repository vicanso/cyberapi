中文 | [English](./IMPORT.md)

# 导入与导出

应用能读入的格式、再次导入时保留什么，以及导出写成什么。记住地址、以后再同步的项目或目录见[从来源同步](./SOURCE_zh.md)。返回[功能说明](./FEATURES_zh.md)。

## 格式

可以粘贴、选文件，或填地址取回（网页版经服务器取，地址要在“请求能发往哪里”的范围内）。从接口树顶栏的 **+** 导入到当前项目，或在首页导入为新项目。

| 来源 | 读进来的内容 |
| --- | --- |
| CyberAPI | 本应用自己的 JSON 导出，或 **CyberAPI 目录**格式（桌面版为 YAML 目录树，网页版为 `.cyberapi.zip`）。 |
| Postman | 集合。保存的响应成为示例。环境文件成为命名环境。条目上的变量也会进来。集合、目录与接口上的 `prerequest` 脚本直接导入；常见的 `test` 脚本转为断言和提取，剩余语句保留在后置脚本里。 |
| Insomnia | 请求、目录认证、子环境（含映射为调色板颜色的环境颜色）。`preRequestScript` 直接导入；常见的 `afterResponseScript` 断言和变量提取也会转换，剩余语句保留在后置脚本里。 |
| Hoppscotch | 单个集合、“全部导出”，或环境，含 `preRequestScript` 与 `testScript`。 |
| Thunder Client | 集合（目录、`baseUrl`、认证、表单/GraphQL/二进制请求体、声明式测试与 `set-env-var` 提取）或环境导出。脚本与不支持的规则记入导入报告。 |
| Yaak | 导出 JSON（工作区、目录、HTTP / GraphQL / WebSocket / gRPC 请求、共享与含颜色的命名环境、认证）。常见的 `${[ var ]}`、`${[ uuid.v4() ]}`、`${[ timestamp.unix() ]}` 与 `${[ timestamp.iso8601() ]}` 自动转换；其余 `${[ … ]}` 标签及不支持的认证与请求体记入导入报告。 |
| Apidog | 项目导出 JSON（`apidogProject` / `apifoxProject`：目录、环境与 Base URL、参数说明及 Schema 元信息、请求与响应 Schema、响应示例、认证、声明式后置断言/提取，以及常见 `customScript` 脚本静态转换）。未转换的脚本或规则记入导入报告。 |
| Bruno | `.bru` 请求或环境，或 OpenCollection 的 YAML 导出。`{{process.env.NAME}}` 变成 `{{env(NAME)}}`。常见的 `tests`、`script:post-response`、`vars:post-response` 和 `assert` 块转为断言和提取。 |
| Paw / RapidAPI | Paw / RapidAPI 导出的 JSON：嵌套或父级引用的目录树、请求头、Query/路径参数、JSON/表单/multipart/GraphQL/二进制请求体、Basic/Bearer/API Key/Digest/OAuth 2.0/AWS SigV4 认证，以及 `environmentDomains`。环境变量、UUID 与时间戳动态值自动转为对应模板，其余未识别的 `com.luckymarmot.*` 动态扩展记入导入报告。 |
| GraphQL SDL | `.graphql` / `.gql` Schema 文件：按 `Queries`、`Mutations`、`Subscriptions` 目录生成指向 `{{baseUrl}}/graphql` 的 `GraphQL` 请求，自动生成有界深度的字段选择集、默认变量 JSON 与说明（桌面版也可在 GraphQL 编辑器的 Schema 浏览器直接加载本地 SDL 文件用于补全和浏览）。 |
| Swagger 2 / OpenAPI 3 | JSON 或 YAML。安全方案成为项目认证，值由你填。操作自己的方案写在那个接口上。`deprecated: true` 映射为“已废弃”状态，操作的 `tags` 导入为自定义标签（仍保留按首个标签分目录），第一个 2xx 的 JSON 响应 Schema 成为一条来自导入的 Schema 检查。 |
| HAR | 浏览器开发者工具里的接口调用。页面加载的图片、脚本和样式不算。每个主机一个目录。 |
| `.http` | VS Code REST Client 和 JetBrains HTTP Client（*0.4.1*）。`###` 分隔请求。`@名称 = 值` 成为各环境共用的变量。`http-client.env.json` 或 `rest-client.environmentVariables` 成为命名环境。`{{$uuid}}`、`{{$timestamp}}`、`{{$randomInt 1 10}}`、`{{$processEnv NAME}}` 等换成本应用的模板函数。`# @prompt` 在发送时询问。响应处理脚本不导入。私有文件 `http-client.private.env.json` 的值以明文导入，不要放进团队共用的项目。 |
| cURL | 粘贴一条命令即成为一个接口。 |

对得上的认证会一起进来：Basic、Bearer、JWT Bearer、API Key、Digest、OAuth 2.0 的客户端凭据、密码、授权码（*0.3.1*）、隐式授权、设备码与 `private_key_jwt`，以及 AWS SigV4（Postman、Insomnia、Bruno、Thunder Client、Yaak、Apidog、Paw / RapidAPI）。没有对应种类的按继承处理。

项目已经有认证时，保留项目的。同名环境（不分大小写）只补上还没有的变量。二进制 / 文件请求体（Postman `mode: file`、Insomnia、HAR、Bruno、Thunder Client、Yaak、Apidog、OpenAPI 以及 cURL 的 `-T` / `--data-binary @`）导入为二进制请求体。

只有一行地址的文本不当作 `.http` 文件，用“获取”。

Postman、Bruno（`.bru` 与 OpenCollection）、Insomnia 与 Hoppscotch 的前置脚本直接导入对应接口、目录或项目的**脚本**字段。Postman、Bruno、Insomnia、Hoppscotch 与 Apidog `customScript` 里常见的测试与后置脚本（状态码、响应头、JSONPath、响应体文本与耗时检查，以及从响应 JSON、请求头、状态或正文提取变量）会按模式静态转为原生断言与提取，**已转换的语句不会重复留在后置脚本里**，仅将未转换的语句及其依赖的局部变量保留在**后置脚本**字段中。

导入或从来源同步完成后，仅当脚本中出现纯计算沙箱不支持的调用（`pm.sendRequest`、`bru.sendRequest`、`setNextRequest`、除 `crypto-js` 外的 `require(…)`、`fetch`、`fs`、`process.env`）、不认识的模板表达式、不支持的认证类型或请求体时，**导入报告**才会按位置列出（脚本可展开并复制原文）；全部原样导入或顺利迁移进脚本字段时则不显示。

## 怎样算同一个接口

导入到已有项目时，会数出项目里已经有的接口。方法和路径相同的算同一个。

- 比较路径前会去掉开头的一个 `{{变量}}`、协议和主机、查询参数、片段，以及末尾的斜杠。
- `{id}`、`:id`、`{{id}}` 是同一种占位符。路径其余部分区分大小写。
- gRPC 不按这条匹配。
- 两边都写了字面主机、而且主机不同，就不是同一个接口。主机还是变量时仍可以匹配。
- 项目里已经有的接口不会再添加一份。文件里有多条路径相同的，第一条真正改动这个接口的会被用上。

## 更新已有的

再次导入时，默认更新对得上的接口。也可以改成只添加新的。

更新时，地址、参数、路径参数和请求体字段跟随导入的内容：新的进来，导入里没有的去掉。你已经设置的留下：

- 参数的值，以及这个参数开着还是关着。
- 路径参数、Query 和请求头的类型、是否必填、format 和枚举。跟导入的文档走，空了就清掉（*0.4.1*）。
- 导入没有写的说明，参数上和接口自己的都留下。导入写了的说明换上导入的。
- JSON 请求体里、字段种类没变的值。`{{模板}}` 可以占据任何值的位置。你写的整个数组保持原样。带注释、或用模板代替值、读不成纯 JSON 的请求体保持原样（*0.4.1*）。同类型的非 JSON 请求体也留下。空的请求体，或内容类型不同的请求体，用导入的。
- 路径参数的值。你的其他变量都留下，包括导入里没有的。
- 整份认证、你写的断言、示例、提取，以及接口自己的设置。
- 来自导入的 Schema 检查会被这次导入的换掉。你已经自己写了 Schema 检查时，以你的为准，导入的那条不加进来。
- 请求 Schema：导入有就用导入的，没有就留你的。
- 你给接口起的名字留下。
- 生命周期“已废弃”状态跟随导入文档的 `deprecated` 标志（文档未废弃时保留你本机的“开发中” / “已发布”状态）；导入的标签会与你本地添加的标签去重合并。

新接口放进同名目录。已有的同名环境变量不再添加。正开着的接口会重建编辑器。更新后没有变化的接口不写入。

## 目录格式（YAML）

在项目的导出菜单中选择**CyberAPI 目录…**，桌面版会写出确定性、适合放进 Git 的 YAML 目录树，网页版会下载 `.cyberapi.zip` 压缩包：

- **文件结构**：根目录 `cyberapi.yaml` 记录格式 `version`、项目 ID、设置、环境、共用与各环境变量及顶层 `order`；每个目录是一个子目录并包含 `_folder.yaml`（目录设置、目录变量与子项 `order`）；每个接口是一个 `<slug>.yaml`。文件名只便于阅读，对齐与排序一律以文件内记录的 ULID 和 `order` 为准。
- **保留与省略的内容**：写入共享脚本（`shared_script`）、项目共享 JSON Schema（存在 `cyberapi.yaml` 的 `settings.schemas` 中）、生命周期状态（`status`）、自定义标签（`tags`）、前置/后置脚本、断言、提取、请求/响应 Schema、响应示例、环境颜色与生产环境标记，换行统一为 `\n`、多行正文/说明/脚本用 `|` 块标量写出；不写入秘密变量明文（只保留名称与 `secret: true` 标记），也不写入 OAuth 令牌与响应历史。
- **按 ID 导回（先预览差异再替换）**：在导入弹窗点击**选择目录…**（桌面版直接选 `cyberapi.yaml` 或 `.zip` 同样进入目录预览）或**选择 zip…**（网页版）；对于服务端已配置 Git 镜像的项目，编辑者也可直接从项目菜单选**从镜像仓库导入…**拉取镜像仓库中该项目的最新提交。导回不用上文的“按方法和路径合并”规则，而是先列出完整项目差异预览（新增、删除、改名、移动、环境变量与逐行请求变更）：
  - **项目 ID 相同**：按条目 ID 精确对齐，确认后整份替换。本地项目提供 10 秒撤销；服务器项目替换本地工作副本并标记为未同步，同时原样保留本机上的“仅本地”条目。
  - **项目 ID 不同（或“导入为新项目”）**：自动重新生成全部 ID 作为副本再替换或创建项目。
  - 目录里的 `version` 高于当前版本所能读取的范围时会拒绝并提示升级。

## 只添加新的

文件不应当改动项目里已有的接口时选这个。对得上的接口保持原样，其余的加进去，放进同名目录。

## 导出

接口、目录或项目可以导出为本应用自己的 JSON 文件，整个项目还可以导出为**CyberAPI 目录…**（桌面版为目录树，网页版为 `.cyberapi.zip`；CyberAPI JSON 与 YAML 目录完整保留共享脚本、认证、环境变量、环境颜色和生产环境标记并在重新导入时恢复，同时对密钥值脱敏）。

目录和项目还可以导出为 Postman 集合（v2.1，含集合/目录/接口级前置与测试脚本；外部格式均不带入共享脚本）、OpenAPI 3（YAML）、HAR 1.2（`.har`）、HTTP 文件（`.http`）、单文件离线 HTML 文档（`.html`）或独立 Markdown 文档（`.md`）：

- OpenAPI：地址前面的变量成为 `servers`；`已废弃`接口写出 `deprecated: true`，自定义标签直接写出为操作的 `tags`（为空时沿用所在目录名）；项目共享 JSON Schema 写入 `components.schemas`（重新导入 OpenAPI 3 `components.schemas` 或 Swagger 2 `definitions` 时也会合并进项目共享 Schema）；请求体写成示例并带上从示例推断出的 schema；认证只写种类不写值（OAuth 2.0 写授权方式、令牌地址和范围，授权码另写授权地址和本机回调，*0.3.1*）；gRPC 和 WebSocket 调用不写进 OpenAPI 文档。
- HAR 1.2（`.har`）：尝试用当前环境的非秘密变量展开地址前缀，合并全局请求头、目录请求头和静态认证（Basic、Bearer、API Key），有示例时附带第一条响应，不导出秘密变量值，跳过 gRPC 和 WebSocket 调用。
- HTTP 文件（`.http`）：将共用的非秘密变量写为顶部的 `@name = value`，合并全局请求头、目录请求头和静态认证，保留接口说明、`# @no-redirect`、HTTP/2、GraphQL 和 WebSocket 请求，跳过 gRPC 调用；绝不写出秘密变量的值。
- Markdown 文档（`.md`）：生成包含目录导航、Base URL 对照表、继承参数与鉴权、请求/响应 Schema、响应示例和 cURL / grpcurl 代码示例的 GitHub Flavored Markdown，所有密钥值均保持脱敏（单接口也可直接在“说明”标签页点击**复制 Markdown**）。

## 复制为代码

任何请求都可以复制为代码；菜单按命令行、脚本语言、编译型语言分组，cURL 在第一个；会直接带入当前会话级运行时变量与模板求值结果（含共享脚本模板函数），不触发前置脚本执行。

cURL、HTTPie、wget、JavaScript `fetch`、Node.js axios、Python `requests`、PHP Guzzle、Ruby `Net::HTTP`、Dart `http`、PowerShell、Go `net/http`、Rust reqwest、Java `HttpClient`、Kotlin OkHttp、C# `HttpClient`、Swift `URLSession`。

cURL 一个选项一行，和 Postman、Insomnia 的写法一样：`--request`、`--url`、`--header`，最后是 `--data`（JSON 请求体按 4 个空格缩进展开）、`--data-binary` 或 `--form`，行尾用 `\` 续行，可以直接粘贴回来新建接口。

跟随重定向、是否校验证书照设置写出。库能自己应答 Digest 时，写成它的写法。OAuth 2.0 写当前的令牌；还没有令牌时写一句从哪里取。gRPC 一律是 grpcurl。WebSocket 一律是 websocat。
