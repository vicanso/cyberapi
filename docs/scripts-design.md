# 前置 / 后置脚本设计规范（A5 & A5b）

> 状态：已定案并实施（2026-12-06 完成 `A5-spike` 与初代 Boa 落地；2026-12-19 完成向 QuickJS `rquickjs 0.15.0` + 懒加载 `wasm32-wasip1` Web Worker 迁移）。
>
> 依据：[ADR 0002（脚本只做计算，引擎用 QuickJS（rquickjs））](./adr/0002-scripts-are-pure-computation.md)、[ADR 0003（脚本写的变量只进会话级运行时变量）](./adr/0003-script-variable-writes-go-to-runtime-layer.md)、[issue-plan.md](./issue-plan.md#a5-前置--后置脚本)、[CONTEXT.md](../CONTEXT.md)、[architecture-and-storage.md](../.agents/rules/architecture-and-storage.md) 与 [web-wasm-and-gates.md](../.agents/rules/web-wasm-and-gates.md)。

## 术语对齐（依据 `CONTEXT.md`）

| 本文使用术语 | 含义 | 禁用别名 |
|---|---|---|
| 前置脚本 / 后置脚本 | 挂在接口、目录或项目上，在发送前或收到响应后执行的纯计算 JS | 预请求脚本 / 测试脚本 |
| 会话级运行时变量 | 发送后提取与脚本写入的变量层，按读者、按项目持久化，优先级高于环境且不属于项目内容 | 临时变量 / 当前值 / 运行变量 |
| 共享脚本 | 第 4 批 `A13` 的项目/目录公共 JS 模块（本文预留扩展挂点） | 插件 / 扩展 |
| 读者 / 查看者 / 编辑者 / 管理者 | 当前使用者及项目角色 | 用户（指当前使用者时） |
| 本地项目 / 服务器项目 / 工作副本 | 桌面本机项目、bridge 上的服务器项目、读者本地或页面工作副本 | 离线项目 / 云项目 / 缓存 |
| 监控 / 监控凭据 / 通知渠道 | `G7` 定时监控与专属秘密变量凭据及 webhook 去处 | 定时任务 / 巡检 / 监控密钥 |
| 目录格式 | `B12` 的 YAML 目录表示（`cyberapi.yaml`、`_folder.yaml`、`<slug>.yaml`） | 文件存储 / git 存储 |

---

## 1. 引擎迁移：从 Boa 到 QuickJS（`rquickjs`）与双 Wasm 体积画像

### 1.1 初代 Boa 选型回顾与迁移原因

2026-12-06 的 `A5-spike` 曾采用纯 Rust 的 `boa_engine = "0.22.0"`（`default-features = false, features = ["js"]`）单包编入 `cyberapi_web_bg.wasm`；随后的实测与正式落地暴露出两项硬伤：

1. **沙箱边界不完整**：Boa 的 `RuntimeLimits` 与 `HostHooks::max_buffer_size` 仅按字节码/调用帧与 `ArrayBuffer` 计数，既**无法打断单条灾难性正则回溯**（`/^(a+)+$/` 在原生端阻塞 `283.91 ms`、wasm 端阻塞 `707.23 ms`），也**无法拦住普通 JS 字符串/对象堆分配**（`22` 次 `s = s + s` 倍增即可突破限制，28 次耗尽内存），只能靠外部线程或单包阻塞承受风险。
2. **重复 ICU 表与主包膨胀**：`boa_engine 0.22.0` 强依赖 `icu_normalizer ~2.3.0`（与工作区 `icu_* 2.4.0` 并存两套数据表），使 `cyberapi_web_bg.wasm.zst` 净增 **`+725,178` bytes（`+708.18 KiB`）**，合入 `A5` 后达 `8,885,765` bytes，被迫将主包预算放宽到 `9,646,899` bytes（`9.20 MiB`）。

### 1.2 现行方案：QuickJS（`rquickjs 0.15.0`）+ 懒加载 WASI Web Worker 体积画像

2026-12-19 迁移至 **`rquickjs = "0.15.0"`**（QuickJS-ng），并按目标平台拆分编译边界：

- **原生端（桌面、`cyberapi-cli`、`cyberapi-bridge --script-worker`）**：通过 `rquickjs`（预生成 Rust 绑定，关闭 `bindgen`，不依赖 `clang`/`libclang`）直接由 `cc` 编译 QuickJS C11 源码（macOS 统一对齐 `SDKROOT` 与 `MACOSX_DEPLOYMENT_TARGET=11.0`；Linux `almalinux:8` 容器由 GCC 8.5 + binutils 编译；Windows 兼容 `+crt-static` `/MT`）。
- **网页主包（`cyberapi-web`，`wasm32-unknown-unknown` 不启用 `wasm-vm`）**：**零 C 代码、零 JS 引擎依赖**，彻底移除 `boa_engine` 及重复的 `icu_* 2.3` 数据表；只保留轻量的 `WasmScriptRunner` Worker 桥接。
- **网页脚本 Worker（`crates/cyberapi-script-worker`，`wasm32-wasip1` 开启 `cyberapi-script/wasm-vm`）**：使用固定的 **`wasi-sdk 35.0`**（`WASI_SDK` / `WASI_SDK_PATH`，默认 `/opt/wasi-sdk` 或 `$HOME/.cache/wasi-sdk/35.0`）与 `cyberapi-web` 同一 `nightly-2026-10-07` 工具链编译为独立 `cyberapi_script_worker.wasm`，经 `opt-level = "z"` + `lto = true` + `wasm-opt -Oz` 裁剪并以 `script_worker.js` 在浏览器 Web Worker 中**按需懒加载**。

实测 release 体积（`scripts/web-bundle.sh --release` + `scripts/wasm-size.sh`，`2026-12-19`）：

| 产物 | `wasm-opt -Oz` 后原始字节 | `.wasm.zst` 压缩字节 | `scripts/wasm-size.sh` 预算 | 余量 | 加载时机 |
|---|---:|---:|---:|---:|---|
| `cyberapi_web_bg.wasm` / `.zst`（纯 Rust UI，无 JS 引擎） | `29,553,936` B（`28.18 MiB`） | **`8,576,122` B（`8.18 MiB`）** | **`9,017,753` B（`8.60 MiB`）** | `441,631` B | 首屏加载 |
| `cyberapi_script_worker.wasm` / `.zst`（QuickJS + `cyberapi-core` + `jsonschema`） | `3,429,300` B（`3,348.93 KiB`） | **`1,031,909` B（`1,007.72 KiB`）** | **`1,105,920` B（`1,080.00 KiB`）** | `74,011` B | **仅在执行非空脚本或 `{{shared.*}}` 时懒加载** |

### 1.3 `CryptoJS` 兼容层（零新增外部加密依赖）

`CryptoJS` 通过 QuickJS 原生绑定复用工作区既有的 `md-5`、`sha1`、`sha2`、`hmac`、`base64`（不引入额外加密库）配合轻量 `WordArray` / `enc` 包装，全部通过标准测试向量：

- `CryptoJS.HmacSHA256("message", "secret").toString(CryptoJS.enc.Hex)` → `8b5f48702995c1598c573db1e21866a9b825d4a794d169d7060a03605796360b`
- `CryptoJS.HmacSHA256("message", "secret").toString(CryptoJS.enc.Base64)` → `i19IcCmVwVmMVz2x4hhmqbgl1KeU0WnXBgoDYFeWNgs=`
- `CryptoJS.MD5`、`CryptoJS.SHA1`、`CryptoJS.SHA256`、`CryptoJS.SHA512`、对应 `Hmac*` 及 `enc.{Hex, Base64, Base64url, Utf8, Latin1}` 均按同一模式支持。

---

## 2. 五层架构、Crate 边界与模块拆分

严格遵守 `.agents/rules/architecture-and-storage.md` 的五层单向依赖（`L0 Domain` → `L1 Infrastructure` → `L2 Services` → `L3 State` → `L4 View`）与文件复杂度门禁（新增模块目标 `<= 600` 行、单函数目标 `<= 80` 行、不向既有超大文件继续追加大块系统）。

```text
L0  crates/cyberapi-core          纯模型、继承链、RuntimeValues、B12/M3/Postman/MCP/RunRecord 规则（无 QuickJS、无 IO、无时钟）
        ▲
L1  crates/cyberapi-script        QuickJS (`rquickjs 0.15.0`) 沙箱、pm.*/bru.*/CryptoJS/Chai expect、ThreadedRunner / WasmRunner
L1  crates/cyberapi-script-worker 独立 WASI (`wasm32-wasip1`) 模块，开启 `cyberapi-script/wasm-vm` + `cyberapi-web/script_worker.js`
L1  crates/cyberapi-store*        PrefStore::{runtime_values, set_runtime_values} + Call::PrefsRuntimeValues / PrefsSetRuntimeValues
        ▲
L2  crates/cyberapi-service       Sender.scripts 管线、run/load/mcp 统一编排、SendFailure::PreScript
L2  cyberapi-bridge (A5b)         --script-worker 自举子进程、CapAllocator 64 MiB 堆上限、监控与 /v1/mcp 沙箱执行器
        ▲
L3  src/states/                   WorkspaceState / ApiState / RunState / LoadState 持久化运行时变量与执行状态
        ▲
L4  src/views/workspace/          scripts_editor.rs（独立子模块）、console_panel.rs（独立子模块）、variables_dialog.rs（清空运行时层）
```

### 2.1 L0：`crates/cyberapi-core`（零 JS 引擎、零时钟、零随机数）

1. **新增模块 `crates/cyberapi-core/src/script.rs`**（同步在 `crates/cyberapi-core/src/lib.rs` 导出 `pub mod script;`）：
   - `MAX_SCRIPT_SOURCE_BYTES: usize = 64 * 1024`（单层脚本文本上限 64 KiB）
   - `MAX_SCRIPT_CONSOLE_LINES: usize = 100`、`MAX_SCRIPT_CONSOLE_LINE_BYTES: usize = 4 * 1024`、`MAX_SCRIPT_CONSOLE_TOTAL_BYTES: usize = 64 * 1024`
   - `MAX_SCRIPT_TESTS_PER_PHASE: usize = 200`
   - `MAX_RUNTIME_VAR_KEY_BYTES: usize = 1024`、`MAX_RUNTIME_VAR_VALUE_BYTES: usize = 64 * 1024`、`MAX_RUNTIME_TOTAL_BYTES: usize = 512 * 1024`
   - `MAX_BRIDGE_RESPONSE_BODY_FOR_SCRIPT: usize = 2 * 1024 * 1024`（bridge 子进程向后置脚本传递响应体的上限，与历史保存上限 `HISTORY_BODY_LIMIT` 一致）
   - 核心数据结构（全部实现 `Clone, Debug, PartialEq, Eq, Serialize, Deserialize` 且所有新字段加 `#[serde(default)]`）：
     - `pub enum ScriptPhase { PreRequest, PostResponse }`
     - `pub enum ScriptScope { Project, Folder { id: ItemId, name: String }, Api { id: ItemId, name: String } }`（带格式化展示标签方法）
     - `pub struct ScriptLayer { pub scope: ScriptScope, pub source: String }`
     - `pub enum ScriptLogLevel { Log, Info, Warn, Error, Debug }`
     - `pub struct ScriptLogEntry { pub level: ScriptLogLevel, pub scope: ScriptScope, pub message: String, pub elapsed_ms: u64 }`
     - `pub struct ScriptTestResult { pub name: String, pub scope: ScriptScope, pub passed: bool, pub error: Option<String> }`
     - `pub enum ScriptErrorKind { TooLarge, Syntax, UncaughtException, ForbiddenApi, RuntimeLimit, Timeout, MemoryLimit }`
     - `pub struct ScriptError { pub kind: ScriptErrorKind, pub scope: ScriptScope, pub message: String, pub line: Option<u32>, pub column: Option<u32>, pub stack: Option<String> }`
     - `pub struct RuntimeValues(pub BTreeMap<String, String>)`（`#[serde(transparent)]`，与 `SecretValues` 同构；提供 `get`、`is_empty`、`apply_mutations(&mut self, &[RuntimeMutation]) -> bool`）
     - `pub enum RuntimeMutation { Set { key: String, value: String }, Unset { key: String }, ClearAll }`
     - `pub struct ScriptRequestDraft`：发送前可变副本，字段为 `method: HttpMethod`, `uri: String`, `query: Vec<KvParam>`, `headers: Vec<KvParam>`, `inherited_headers: Vec<KvParam>`, `removed_inherited_headers: Vec<String>`, `content_type: ContentType`, `body: String`。提供只读合并查询/头视图及 `apply_to_request(&self, &mut HttpRequest)`、`effective_inherited_headers(&self, inherited: &[KvParam]) -> Vec<KvParam>`。
     - `pub struct ScriptResponseView`：后置脚本只读视图：`status: u16`, `status_text: String`, `latency_ms: u64`, `body_size: u64`, `headers: Vec<(String, String)>`, `body: Vec<u8>`, `body_omitted_for_script: bool`。
     - `pub struct ScriptInfo`：`event_name: String`, `request_name: String`, `request_id: String`, `iteration: u32`, `iteration_count: u32`。
     - `pub struct ScriptVariableLayers`：按层拆分的明文变量视图（仅在沙箱内部使用，不离开 `script` 模块暴露给日志/历史）：
       - `shared_vars: Vec<(String, String)>`
       - `env_name: String`
       - `env_vars: Vec<(String, String)>`
       - `folder_vars: Vec<(String, String)>`（外层 → 内层，同名后者优先）
       - `api_vars: Vec<(String, String)>`
       - `run_row_vars: Vec<(String, String)>`（运行器 / CLI `--var` / `--data` 当前行）
       - `runtime: RuntimeValues`
       - `dynamic_vars_seed: u64`（供 `pm.variables.replaceIn` 中 `{{uuid()}}` / `{{$guid}}` 等函数使用，不要求 core 读系统时钟）
     - `pub struct ScriptPhaseInput` & `pub struct ScriptPhaseOutput`：`ScriptPhaseInput` 含 `phase`、`layers: Vec<ScriptLayer>`、`request: ScriptRequestDraft`、`response: Option<ScriptResponseView>`、`cookies: BTreeMap<String, String>`、`variables: ScriptVariableLayers`、`info: ScriptInfo`；`ScriptPhaseOutput` 含 `request: ScriptRequestDraft`、`runtime: RuntimeValues`、`mutations: Vec<RuntimeMutation>`、`logs: Vec<ScriptLogEntry>`、`tests: Vec<ScriptTestResult>`、`error: Option<ScriptError>`。
     - 纯打码辅助函数 `mask_phase_output(output: &mut ScriptPhaseOutput, secrets: &SecretValues)` 与 `mask_error(err: &mut ScriptError, secrets: &SecretValues)`，统一调用 `secrets::mask` 对所有 `logs[i].message`、`tests[i].error`、`error.message`、`error.stack` 打码。
2. **既有 `cyberapi-core` 模块改动点**：
   - `crates/cyberapi-core/src/version.rs`：`pub const MODEL: u32 = 28;`（从 `27` 递增到 `28`），更新注释记录 `28: pre-request and post-response scripts (A5)`。
   - `crates/cyberapi-core/src/model.rs`：
     - `FolderSettings`、`ProjectSettings`、`HttpRequest`（以及 `StoredRequest`）分别新增 `pre_request_script: String` 与 `post_response_script: String`（`#[serde(default, skip_serializing_if = "String::is_empty")]`）；
     - 核对 `FolderSettings::is_empty` 与 `ProjectSettings::is_empty`（两者均使用 `*self == Self::default()`，自动包含新字段）。
   - `crates/cyberapi-core/src/inherit.rs`：
     - `Inherited` 新增 `pub pre_scripts: Vec<ScriptLayer>` 与 `pub post_scripts: Vec<ScriptLayer>`，由 `inherited(tree, item)` 按 `Project → 最外层 Folder → … → 最近层 Folder` 收集非空白脚本文本；
     - 提供 `Inherited::pre_layers(&self, api: &ApiSetting) -> Vec<ScriptLayer>` 与 `Inherited::post_layers(&self, api: &ApiSetting) -> Vec<ScriptLayer>`，在末尾追加 `ScriptScope::Api`。
   - `crates/cyberapi-core/src/response.rs`：
     - `HttpResponse` 新增：
       ```rust
       #[serde(default, skip_serializing_if = "Vec::is_empty")]
       pub script_logs: Vec<ScriptLogEntry>,
       #[serde(default, skip_serializing_if = "Vec::is_empty")]
       pub script_tests: Vec<ScriptTestResult>,
       ```
     - **关键不变量**：`HttpResponse::summary(self)` **必须**清空 `script_logs: Vec::new()` 与 `script_tests: Vec::new()`（保持 `PERF-9` 摘要列表轻量）；`HttpResponse::for_history(&self)` 在截断大于 `2 MiB` 响应体时 **必须**保留并克隆 `script_logs` 与 `script_tests`（不能丢失脚本测试与 Console 记录）。
   - `crates/cyberapi-core/src/run.rs` 与 `crates/cyberapi-core/src/run_record.rs`：
     - `crates/cyberapi-core/src/run_record.rs:73` 已预留 `CheckKind::ScriptTest`；从 `ScriptTestResult` 转换为 `CheckRecord`（经 `sanitize_text` 打码并截断至 `1 KB`）及 `run::Case`（进入 CLI 与运行记录的 JUnit XML / HTML 导出，详见第 5 / 7 节）。

### 2.2 L1：`crates/cyberapi-script` 与独立 WASI Worker `crates/cyberapi-script-worker`

为避免把 `rquickjs` C 编译开销和时钟/随机数能力带入纯逻辑 `L0 cyberapi-core`，同时保持浏览器主包（`wasm32-unknown-unknown`）零 C / 零 JS 引擎依赖：

- **`crates/cyberapi-script`**（工作区 Crate）：将 `rquickjs = "0.15.0"` 放在 `[target.'cfg(not(target_family = "wasm"))'.dependencies]`，并设置可选 feature `wasm-vm = ["dep:rquickjs"]`（供 `wasm32-wasip1` Worker 开启）。其余公共依赖复用工作区：`cyberapi-core`, `md-5`, `sha1`, `sha2`, `hmac`, `base64`, `url`, `percent-encoding`, `jsonschema`, `serde`, `serde_json`, `getrandom`, `web-time`, `futures`。
- **`crates/cyberapi-script-worker`**（独立 Crate，列入根 `[workspace] exclude` 并自带 `Cargo.lock`）：依赖 `cyberapi-core`、`cyberapi-script`（`features = ["wasm-vm"]`）与 `serde_json`，以 `#![no_main]` `cdylib` 编译到 `wasm32-wasip1`，导出 `cyberapi_alloc`、`cyberapi_dealloc` 与 `cyberapi_run_phase`（经 `(out_ptr << 32) | out_len` 返回 `ScriptPhaseOutput` JSON）。

`crates/cyberapi-script` 内部文件拆分为职责单一的小模块（每个文件控制在 `600` 行以内）：

- `src/lib.rs`：导出 `ScriptFuture`、`ScriptRunner` trait、条件编译（`not(wasm)` 或 `wasm-vm`）的 `run_phase_in_process(input: ScriptPhaseInput) -> ScriptPhaseOutput` 及跨端 `default_runner() -> Arc<dyn ScriptRunner>`。
- `src/vm.rs`：`rquickjs::Runtime` / `Context` 初始化、精确 `64 MiB` 堆上限（`set_memory_limit`）、栈深上限（`set_max_stack_size`）、`set_interrupt_handler` 墙钟与操作步数中断、逐层循环执行（**每层单独新建干净的 `Context`，互不污染局部 `let/const`/全局变量**，上一层对 `ScriptRequestDraft` 与 `RuntimeValues` 的修改立即传入下一层）及异常行列/堆栈提取。
- `src/state.rs` / `src/draft.rs` / `src/pm.rs` / `src/pm_request.rs` / `src/bruno.rs`：注入 `pm.*`（`variables`、`environment`、`collectionVariables`、`globals`、`request`、`cookies`、`response`、`info`）与 Bruno 兼容对象 `bru`、`req`、`res`。
- `src/expect.rs` / `src/expect_chai.rs` / `src/expect_methods.rs` / `src/expect_response.rs`：实现 `pm.test` / `test`、`pm.expect` / `expect`（Chai BDD 断言链）及 `pm.response.to.have.*` / `pm.response.to.be.*`（其中 `jsonSchema` 通过 Rust 回调复用无网络 `jsonschema` crate）。
- `src/crypto_js.rs`：实现 `CryptoJS`（`MD5`、`SHA1`、`SHA256`、`SHA512`、`HmacMD5`、`HmacSHA1`、`HmacSHA256`、`HmacSHA512`、`WordArray`、`enc.{Hex, Base64, Base64url, Utf8, Latin1}`）。
- `src/url_globals.rs` / `src/web_globals.rs`：注入 `console.{log, info, warn, error, debug}`、`atob` / `btoa`、`URL` / `URLSearchParams`、`require('crypto-js')` 别名及禁用接口陷阱。
- `src/shared.rs`：A13 共享脚本 ES 模块 `Resolver` + `Loader`（受保护全局对象隔离、循环依赖检测与 `{{shared.fn(...)}}` 模板调用求值）。
- `src/lazy.rs` / `src/runner_native.rs`（`#[cfg(all(not(target_family = "wasm"), not(feature = "wasm-vm")))]`）：`ThreadedScriptRunner`（桌面 / CLI 使用，详见第 4 节）。
- `src/runner_wasm.rs`（`#[cfg(all(target_family = "wasm", not(feature = "wasm-vm")))]`）：`WasmScriptRunner`（主包 `wasm32-unknown-unknown` 使用，懒加载 `./wasm/script_worker.js` Web Worker，详见第 4 节）。

---

## 3. 支持与禁止的 JS API 逐项规范

### 3.1 变量作用域与读写语义（遵循 `ADR 0003`）

所有变量读写必须严格遵守 `ADR 0003` 与 `CONTEXT.md`：

1. **读取优先级**：
   - `pm.variables.get(key)` / `pm.variables.has(key)` / `pm.variables.toObject()` 与 `bru.getVar(key)` / `bru.hasVar(key)`：
     **`Run 数据行 (run_row_vars)` > `会话级运行时变量 (RuntimeValues)` > `接口自有变量 (api_vars)` > `目录继承变量 (folder_vars，内层优先于外层)` > `当前命名环境 (env_vars)` > `项目公共变量 (shared_vars)`**。
   - `pm.environment.get(key)` / `pm.environment.has(key)` / `pm.environment.toObject()` 与 `bru.getEnvVar(key)`：
     先查 `RuntimeValues`（因为脚本写入全部落在这里，同一次发送内的后续读取必须立刻命中），未命中再查当前激活的命名环境 `env_vars`。
   - `pm.collectionVariables.get(key)` / `has` / `toObject` 与 `pm.globals.get(key)` / `has` / `toObject`：
     先查 `RuntimeValues`，未命中再查 `api_vars` / `folder_vars` / `shared_vars`（`globals` 若在 `RuntimeValues` 中写入过也可读取）。
   - **秘密变量真实值**：传入 `ScriptVariableLayers` 的各层变量已由发送管线按读者（或监控凭据）填入秘密变量的真实明文值，以确保 HMAC / 摘要签名正常计算；任何日志、错误堆栈与历史记录在输出前都会统一打码（见 §3.7 与 §7.1）。
2. **写入 / 删除语义（全部进 `RuntimeValues`，不改项目内容）**：
   - `set(key, value)`：写入 `RuntimeValues` 并记录 `RuntimeMutation::Set`。类型强制规则如下：
     - `string`：原样写入；
     - `number` / `boolean` / `bigint`：转标准十进制或 `"true"`/`"false"` 字符串；
     - `null` / `undefined`：转 `""`；
     - `object` / `array` / `symbol`：尝试 `JSON.stringify`（失败或为 `undefined` 则抛 `TypeError`）。
   - `key.trim()` 为空时忽略；单键名上限 `1 KiB`、单键值上限 `64 KiB`、单个项目 `RuntimeValues` 总字节上限 **`512 KiB`**，超出时立即抛 `RangeError` 防止把持久化 `prefs` 撑爆。
   - `unset(key)` / `bru.deleteVar(key)`：仅从 `RuntimeValues` 移除 `key`（记录 `RuntimeMutation::Unset`），**绝不修改或删除项目内容里的环境变量或公共变量**。
   - `clear()`：清空当前 `RuntimeValues`（记录 `RuntimeMutation::ClearAll`）。
   - **持久写回约束**：同一层的后续语句以及同一次发送中的下一层脚本、`{{…}}` 模板求值立即可见上述修改；**只有当整个发送前置脚本阶段成功完成时才向运行器 / 持久存储提交修改**，前置脚本失败中止时回滚该阶段的变量修改（详见 §7.1）。
3. **模板插值**：
   - `pm.variables.replaceIn(templateStr)` 与 `bru.interpolate(templateStr)` 调用 `cyberapi_core::template::render`，支持 `{{VAR}}`、工作区内置模板函数（`{{uuid()}}`、`{{timestamp()}}`、`{{now()}}`、`{{md5(...)}}`、`{{sha256(...)}}`、`{{hmacSha256(...)}}`、`{{base64(...)}}` 等）及 Postman 动态占位符（`{{$guid}}`、`{{$timestamp}}`、`{{$isoTimestamp}}`、`{{$randomInt}}` 等）。
   - 注意：模板中遇到脚本沙箱不支持的桌面能力（如 `{{readFile(...)}}`、`{{env(...)}}`）时，在桌面/CLI 沿用对应运行器传入的 `FileReader` / `EnvReader` 能力；在网页与 bridge 上传 `NoFiles` / `NoEnv`，缺失时抛清晰模板错误。

| 对象 | 成员签名 | 可用阶段 | 返回类型 / 行为 |
|---|---|---|---|
| `pm.variables` | `get(key: string)` | Pre / Post | `string \| undefined` |
| `pm.variables` | `has(key: string)` | Pre / Post | `boolean` |
| `pm.variables` | `set(key: string, value: any)` | Pre / Post | `void`（写 `RuntimeValues`） |
| `pm.variables` | `unset(key: string)` | Pre / Post | `void`（仅移出 `RuntimeValues`） |
| `pm.variables` | `clear()` | Pre / Post | `void`（仅清 `RuntimeValues`） |
| `pm.variables` | `toObject()` | Pre / Post | 合并优先级后的普通 JS 对象 |
| `pm.variables` | `replaceIn(str: string)` | Pre / Post | `string` |
| `pm.environment` | `name`（只读属性） | Pre / Post | `string`（未选环境为 `""`） |
| `pm.environment` | `get / set / unset / clear / has / toObject` | Pre / Post | 同上作用域规则 |
| `pm.collectionVariables` | `get / set / unset / clear / has / toObject` | Pre / Post | 同上作用域规则 |
| `pm.globals` | `get / set / unset / clear / has / toObject` | Pre / Post | 同上作用域规则 |
| `bru` | `getVar(k) / setVar(k, v) / deleteVar(k) / hasVar(k)` | Pre / Post | 读写 `RuntimeValues` |
| `bru` | `getEnvVar(k) / setEnvVar(k, v)` | Pre / Post | 同 `pm.environment` |
| `bru` | `getEnvName()` | Pre / Post | `string`（当前环境名） |
| `bru` | `interpolate(str)` | Pre / Post | `string` |

### 3.2 请求对象（`pm.request` 与 Bruno `req`）

- **阶段权限**：
  - 前置脚本（`PreRequest`）：读写当前发送的请求草稿副本（`ScriptRequestDraft`），**绝不修改保存的 `ApiSetting.request` 与编辑器内容**。
  - 后置脚本（`PostResponse`）：只读（展示前置修改后最终发送前的请求草稿）；调用任何修改方法均抛出 `TypeError("pm.request / req cannot be mutated in post-response scripts")`。
- **大小写与继承头语义**：
  - `pm.request.headers` 与 `req.getHeader/setHeader/deleteHeader` 合并呈现项目全局头 + 启用目录继承头 + 接口自身头，且键名比较大小写不敏感；
  - 前置脚本中对某头调用 `upsert` 或 `remove`（或 `req.setHeader` / `req.deleteHeader`）且目标包含继承头时，会把该头名加入 `ScriptRequestDraft.removed_inherited_headers`，保证发送阶段不会让旧全局头 / 目录头再次冒出覆盖脚本修改。
- **`ContentType::Binary` 保护**：可读 `pm.request.body.mode === "file"`，但禁止通过 `pm.request.body.update(...)` 改写本地二进制文件路径，防止脚本诱导读取任意本地文件（抛 `TypeError("binary file request body path cannot be modified from scripts")`）。

| 对象 | 成员签名 | 返回 / 行为 |
|---|---|---|
| `pm.request.url` | 属性可读可写：`pm.request.url = "..."` 或 `String(pm.request.url)` | `Url` 对象（支持 `toString()` / `valueOf()`、`getHost()`、`getPath()`、`getPathWithQuery()`） |
| `pm.request.url.query` | `get(k)` / `has(k)` / `add({key, value})` / `upsert({key, value})` / `remove(k)` / `clear()` / `toObject()` / `each(fn)` | 操作当前请求的 `query` 参数列表 |
| `pm.request.method` | 字符串属性（Pre 阶段可赋值新 HTTP 方法名） | 仅 HTTP 方法（对 `GRPC`/`WS` 接口修改抛 `TypeError`） |
| `pm.request.headers` | `get(k)` / `has(k, v?)` / `add({key, value} \| "K: V")` / `upsert({key, value})` / `remove(k)` / `toObject()` / `each(fn)` | 大小写不敏感操作请求头 |
| `pm.request.body` | 属性 `{ mode, raw, urlencoded, formdata, graphql }` + `.raw = "..."` + `toString()` + `update(rawOrObj)` | 读取或替换原始请求体文本；JSON / GraphQL / URL-encoded 按文本更新 |
| `req` | `getUrl()` / `setUrl(url)` | 读取 / 替换 `uri` |
| `req` | `getMethod()` / `setMethod(method)` | 读取 / 修改 HTTP 方法 |
| `req` | `getHeader(name)` / `setHeader(name, value)` / `deleteHeader(name)` / `getHeaders()` / `setHeaders(obj)` | 大小写不敏感读写请求头 |
| `req` | `getBody(options?)` / `setBody(data)` | `getBody()` 在 `Json` 请求体默认自动 `JSON.parse`（`{ raw: true }` 返回原串）；`setBody(obj)` 用 4 空格 `JSON_INDENT` 格式化写入并置 `ContentType::Json`，字符串直接写入 |

### 3.3 Cookie 只读视图（`pm.cookies`）

遵循 `R19` 按项目配置的 `CookieScope`（共享库或项目独立库）：发送管线在构造 `ScriptPhaseInput` 时按当前 `uri` 的域名、路径与 `https` 状态筛选匹配且未过期的 Cookie，注入只读 `pm.cookies`：

| 成员签名 | 可用阶段 | 行为 |
|---|---|---|
| `pm.cookies.get(name: string)` | Pre / Post | `string \| undefined` |
| `pm.cookies.has(name: string)` | Pre / Post | `boolean` |
| `pm.cookies.toObject()` | Pre / Post | `Record<string, string>`（只读副本） |
| `pm.cookies.jar()` | 禁止 | 抛 `ForbiddenApi` 并提示使用请求头或服务端 `Set-Cookie` |

### 3.4 响应对象（仅后置脚本：`pm.response` 与 Bruno `res`）

前置脚本中访问 `pm.response` 或 `res` 立即抛 `TypeError("pm.response / res is only available in post-response scripts")`。

| 对象 | 成员签名 | 返回 / 行为 |
|---|---|---|
| `pm.response.code` | `number` | HTTP 状态码（如 `200`） |
| `pm.response.status` | `string` | HTTP 状态短语（如 `"OK"`） |
| `pm.response.responseTime` | `number` | 请求总耗时（毫秒） |
| `pm.response.responseSize` | `number` | 响应体字节大小（`body_size`） |
| `pm.response.headers` | `get(k)` / `has(k, v?)` / `toObject()` / `each(fn)` | 大小写不敏感读取响应头 |
| `pm.response.text()` | `string` | UTF-8 解码响应体（`body_omitted_for_script` 时提示超限） |
| `pm.response.json()` | `any` | 首次解析响应体并缓存在本次 `Context`；非法 JSON 抛 `SyntaxError` |
| `pm.response.to.have.*` | `status(code \| text)`、`header(k, v?)`、`body(str \| regex)`、`jsonBody(val \| path, val?)`、`jsonSchema(schemaObj)` | 支持 `.not` 取反；`jsonSchema` 通过 Rust `NativeFunction` 复用无网络 `jsonschema` crate |
| `pm.response.to.be.*` | `ok` (200)、`accepted` (202)、`badRequest` (400)、`unauthorized` (401)、`forbidden` (403)、`notFound` (404)、`rateLimited` (429)、`success` (2xx)、`redirection` (3xx)、`clientError` (4xx)、`serverError` (5xx)、`error` (4xx/5xx)、`info` (1xx)、`json` | 支持 `.not` 取反 |
| `res` | `status`（`number`）、`statusText`（`string`）、`headers`（`object`）、`body`（`any`，合法 JSON 时解析为对象，否则字符串）、`responseTime`（`number`） | Bruno 属性风格 |
| `res` | `getStatus()`、`getBody()`、`getHeader(name)`、`getHeaders()`、`getResponseTime()` | Bruno 方法风格 |

### 3.5 元信息、测试块与 Chai BDD 断言链

1. **`pm.info`（Pre / Post 只读）**：
   - `eventName`: `"prerequest"` 或 `"test"`
   - `requestName`: 当前接口名
   - `requestId`: 当前接口 ULID
   - `iteration`: 从 `0` 开始的当前迭代序号（单次发送为 `0`）
   - `iterationCount`: 本次运行总迭代次数（单次发送为 `1`）
2. **`pm.test(name, fn)` 与 `test(name, fn)`（Pre / Post，主要在 PostResponse 使用）**：
   - 同步调用 `fn()`；
   - **禁止静默假阳性**：若 `fn()` 返回带 `.then` 方法的对象（`async` 函数 / `Promise`），立即判定该条测试**失败**（`error = "async tests are not supported in pure-computation scripts"`）；
   - `fn()` 抛出断言失败或运行时异常时，记录 `ScriptTestResult { name, scope, passed: false, error: Some(...) }`，**不中止后续 `pm.test` 语句执行**；
   - 单次阶段最多收集 `200` 条 `ScriptTestResult`（超出抛出 `RuntimeLimit`）。
3. **`pm.expect(actual, message?)` 与 `expect(actual, message?)`（Chai BDD 风格）**：
   - **语义连接词（No-op 属性链）**：`to`, `be`, `been`, `is`, `that`, `which`, `and`, `has`, `have`, `with`, `at`, `of`, `same`, `but`, `does`, `still`, `also`；
   - **断言修饰符**：`.not`（取反）、`.deep`（深度结构比较）、`.nested`（支持 `a.b[0]` 路径访问）、`.own`（仅自身可枚举属性）、`.any` / `.all`（配合 `.keys(...)`）；
   - **属性型终止断言**：`.ok`、`.true`、`.false`、`.null`、`.undefined`、`.NaN`、`.exist`、`.empty`；
   - **方法型终止断言**：
     - `.equal(val)` / `.equals(val)` / `.eq(val)`（`===`；配合 `.deep` 做深比较）
     - `.eql(val)`（始终深结构相等）
     - `.a(type)` / `.an(type)`（`string`/`number`/`boolean`/`object`/`array`/`null`/`undefined`/`function`/`regexp`）
     - `.include(sub)` / `.includes(sub)` / `.contain(sub)` / `.contains(sub)`（字符串子串、数组元素、对象子集，支持 `.deep`）
     - `.above(n)` / `.gt(n)` / `.greaterThan(n)`、`.least(n)` / `.gte(n)`、`.below(n)` / `.lt(n)` / `.lessThan(n)`、`.most(n)` / `.lte(n)`、`.within(start, finish)`、`.closeTo(expected, delta)` / `.approximately(expected, delta)`
     - `.match(regexp)` / `.matches(regexp)`、`.string(substr)`
     - `.property(name, val?)`（支持 `.nested` 点路径）
     - `.keys(...keys)` / `.key(...keys)`（支持传入字符串列表、多参数或数组）
     - `.lengthOf(n)`（支持 `.above`/`.below` 或精确长度）
     - `.oneOf(list)`、`.satisfy(predicate)` / `.satisfies(predicate)`、`.throw(expected?)`。

### 3.6 加密、编码、日志与兼容全局函数

| API | 行为与约束 |
|---|---|
| `CryptoJS` | 内置：`MD5`, `SHA1`, `SHA256`, `SHA512`, `HmacMD5`, `HmacSHA1`, `HmacSHA256`, `HmacSHA512`, `WordArray` (`.words`, `.sigBytes`, `.concat(other)`, `.toString(enc?)`), `enc.{Hex, Base64, Base64url, Utf8, Latin1}` (`.stringify(wa)`, `.parse(str)`)。底层由工作区 `md-5` / `sha1` / `sha2` / `hmac` / `base64` NativeFunction 驱动。 |
| `require(specifier)` | **仅允许纯内存内置别名 `require('crypto-js')` 返回全局 `CryptoJS`（无任何文件系统、模块解析或网络 IO）**；传入任何其他模块名（如 `lodash`、`moment`、`axios`、`fs` 等）立即抛出 `Error("module '<name>' is not available: CyberAPI scripts run in a pure-computation sandbox without dynamic require")`（注：若维护者要求零例外禁用所有 `require`，见 §8 第 3 项拍板）。 |
| `atob(b64)` / `btoa(str)` | 标准 Base64 解码 / 编码（遵循 Web Latin1 字节规则，非 Latin1 字符在 `btoa` 抛 `DOMException/InvalidCharacterError`，非法 Base64 在 `atob` 抛错）。 |
| `URL` / `URLSearchParams` | 基于工作区 `url` crate NativeFunction 封装：支持 `new URL(input, base?)` 常用只读/可写属性（`href`, `origin`, `protocol`, `host`, `hostname`, `port`, `pathname`, `search`, `hash`, `searchParams`, `toString()`）及 `URLSearchParams`（`get`, `getAll`, `has`, `set`, `append`, `delete`, `toString`, `forEach`, `entries`, `keys`, `values`）。 |
| `console.{log, info, warn, error, debug}` | 将参数安全序列化（处理 `Error`、普通对象/数组、截断循环引用与超大输出）追加到 `logs`；记录前立刻经 `secrets::mask` 打码，并受单阶段 `100` 行 / 单行 `4 KiB` / 总量 `64 KiB` 截断上限约束。 |

### 3.7 明确禁止的 API 与可行动报错提示

| 禁用能力 | 触发行为 | 报错提示方向 |
|---|---|---|
| `pm.sendRequest` / `bru.sendRequest` | 调用时立即抛 `Error`（对应 `ScriptErrorKind::ForbiddenApi`） | `"pm.sendRequest is disabled by CyberAPI's pure-computation sandbox; extract variables and chain requests in a Runner"` |
| `fetch` / `XMLHttpRequest` / `WebSocket` | 若脚本访问均抛 `ForbiddenApi`（或不注入网络全局） | 同上，明确指出禁止在脚本中发起网络请求 |
| `postman.setNextRequest` / `pm.execution.setNextRequest` / `bru.setNextRequest` | 调用时立即抛 `ForbiddenApi` | `"setNextRequest is not supported; CyberAPI runs folders and collections in tree order"` |
| 非内置 `require(...)`（除已确认的 `require('crypto-js')` 外） | 调用时立即抛 `ForbiddenApi` | `"require('<name>') is not supported; built-in CryptoJS, URL, and atob/btoa are already available"` |
| `setTimeout` / `setInterval` / `queueMicrotask` / `fs` / `process` | 未定义或显式拒绝对象 | 脚本保持确定性同步执行，禁止异步定时器与宿主机访问 |

---

## 4. 沙箱限制与四端硬隔离实现（`A5` + `A5b` + QuickJS 迁移）

迁移到 QuickJS（`rquickjs 0.15.0`）后，VM 自身即具备硬堆上限与跨字节码/正则引擎的精确中断回调，再与分端进程/线程/Worker 隔离组成**两级硬边界**：

### 4.1 第一级：QuickJS VM 内置硬限额（原生与 WASI Worker 共用）

- **快速路径跳过（Zero-Cost Fast Path）**：当 `input.layers` 全部为空白且无 `template_calls` 时，直接在发送线程返回 `empty_output`，**不起 OS 线程、不起子进程、不加载或实例化浏览器 Web Worker 与 `.wasm` 模块**（Node E2E 实测耗时 `~0.07 ms`）。
- **源码体积上限**：单层脚本字节数 `<= 64 KiB`（`MAX_SCRIPT_SOURCE_BYTES`），超出直接在执行前返回 `ScriptErrorKind::TooLarge`。
- **精确 `64 MiB` 堆内存上限**：通过 `rt.set_memory_limit(64 * 1024 * 1024)` 直接限制 QuickJS 运行时总堆字节数，精确涵盖普通 JS 字符串拼接（如 `28` 次 `s = s + s` 内存炸弹）、数组/对象暴涨与字节码分配；超限后在 VM 内干净触发分配失败并返回 `ScriptErrorKind::MemoryLimit` / `RuntimeLimit`，**绝不 panic 或崩溃宿主机/Worker**。
- **栈深与 `ArrayBuffer` 限额**：`rt.set_max_stack_size(...)` 阻止无限递归；`new ArrayBuffer(...)` 大小校验拦截超过 `8 MiB` 的缓冲区分配。
- **中断处理器（`rt.set_interrupt_handler(...)`）**：在 QuickJS 字节码循环与 `libregexp` 正则回溯路径上同步轮询 **`1,000 ms` 墙钟截止时间与操作步数预算**——不仅能中断 `while (true) {}` 与跨帧循环放大，也能在 **`< 1 s` 内干净打断灾难性正则回溯（`/^(a+)+$/`）**，保证原生 OS 工作线程正常退出（`0` 泄漏/挂起线程），并在浏览器 Worker 内直接返回错误而无需丢弃状态。
- **时钟与随机数位置**：`web_time::SystemTime` 与 `getrandom` 保留在 `L1 crates/cyberapi-script`（WASI 端映射到受控纯计算 `wasi_snapshot_preview1` 的 `clock_time_get` / `random_get`），**严禁进入 `L0 cyberapi-core`**。

### 4.2 第二级：分端硬超时、内存上限与零浏览器 IO 逃逸边界

| 运行端 | 执行器 | 超时机制 | 内存边界 | 隔离与安全边界 |
|---|---|---|---|---|
| **桌面端 & `cyberapi-cli`** | `ThreadedScriptRunner` | 独立 OS 工作线程（`2 MiB` 栈）+ `futures::channel::oneshot` + QuickJS `1,000 ms` `interrupt_handler`；信号量限制并发 `4` | QuickJS VM **`64 MiB` 精确堆上限** + `8 MiB` Buffer 上限 | 中断处理器确保死循环与正则回溯均按时返回，`0` 挂起线程，永不卡死 GPUI 主 UI 线程 |
| **网页版（`wasm32-unknown-unknown` → `wasm32-wasip1` Worker）** | `WasmScriptRunner` + `script_worker.js` | QuickJS `interrupt_handler` + Worker 外层 **`1,000 ms` `worker.terminate()` 硬强杀**（清掉旧 Worker，下次重建） | QuickJS VM **`64 MiB` 精确堆上限** + `8 MiB` 线性内存/Buffer 上限 | **懒加载 + 零浏览器 IO 逃逸边界**（见 §4.3） |
| **`cyberapi-bridge`（`A5b`：监控 + HTTP `/v1/mcp` `send_api`）** | `SubprocessScriptRunner` | **`cyberapi-bridge --script-worker` 短生命周期沙箱子进程**：`tokio::time::timeout(1_000 ms)` + `kill_on_drop(true)`（`SIGKILL`） | **`CapAllocator<System>` `64 MiB` 进程硬堆上限** + QuickJS `64 MiB` VM 上限 + stdin/stdout `<= 4 MiB` | **多账号隔离面**；完整设计与不变量见 §4.4 |
| **桌面本地 MCP（`H2`）** | `ThreadedScriptRunner` | 同桌面端（`1,000 ms` 工作线程 + `interrupt_handler`） | 同桌面端（`64 MiB` VM 堆上限） | 仅监听 `127.0.0.1` 回环且跑当前读者本地项目 |

### 4.3 网页端懒加载 WASI Web Worker 与零浏览器 IO 逃逸边界

1. **按需懒加载与相对路径兼容性**：
   - `WasmScriptRunner`（`crates/cyberapi-script/src/runner_wasm.rs`）在首次遇到非空脚本或 `template_calls` 时，以相对 URL `new Worker("./wasm/script_worker.js")`（兼容 `--base-path /sub/` 子路径部署）启动单一共享 Worker 并通过消息队列按 `{ id, input }` / `{ id, output }` 串行调度。
   - 若单次调用触发 `1,000 ms` 外层超时，`runner_wasm.rs` 立即执行 `worker.terminate()`、清空缓存句柄并返回 `ScriptErrorKind::Timeout`；下次有脚本执行时自动拉起全新 Worker（若偶发 Wasm trap，`script_worker.js` 也会从已编译的 `WebAssembly.Module` 重新实例化）。
2. **零浏览器 IO 逃逸边界（`cyberapi-web/script_worker.js`）**：
   - **启动期不可逆封锁宿主全局接口**：Worker 启动时先捕获本地绑定的 `fetch` 引用，**仅用于拉取同源 `./cyberapi_script_worker.wasm` 一次**（编译缓存为 `WebAssembly.Module`）；在编译/执行任何脚本之前，立即通过 `Object.defineProperty(self, name, { value: undefined, writable: false, configurable: false })` 不可逆地封死 `fetch`、`XMLHttpRequest`、`WebSocket`、`EventSource`、`importScripts`、`BroadcastChannel`、`caches` 与 `indexedDB`。
   - **禁用动态代码求值**：`script_worker.js` 与 WASI 导入层绝不使用 `eval` 或 `new Function`。
   - **最小纯计算 `wasi_snapshot_preview1` 导入**：仅向 `cyberapi_script_worker.wasm` 提供 `clock_time_get`、`random_get`、`environ_sizes_get`、`environ_get`、`args_sizes_get`、`args_get`、`fd_write`（仅捕获 stdout/stderr 诊断）、`fd_close`、`fd_seek`、`fd_fdstat_get` 与 `proc_exit`——**不实现任何文件系统目录遍历、文件打开/写入或网络套接字 WASI 调用**（其余均返回 `ENOSYS`）。

### 4.4 `cyberapi-bridge --script-worker` 与 `CapAllocator` 硬隔离细节（`A5b`）

1. **自举入口**：在 `cyberapi-bridge/src/main.rs` 的 `main()` 最顶部（初始化 Tokio 运行时、解析数据库与主服务参数之前）检查 `std::env::args().nth(1).as_deref() == Some("--script-worker")`。命中则：
   - 将全局计数分配器上限切换为 **`64 * 1024 * 1024`（`64 MiB`）**；
   - 同步从 `stdin` 读取受限长度（`<= 4 MiB`）的 `ScriptPhaseInput` JSON；
   - 调用 `cyberapi_script::run_phase_in_process(input)`（内部 QuickJS 同样带有 `64 MiB` 堆限额与 `1,000 ms` 中断处理器）；
   - 将 `ScriptPhaseOutput` JSON 写回 `stdout` 并立刻 `exit(0)`（子进程天然销毁全部 VM / 堆，**绝对没有跨租户或跨运行的状态残留**）。
2. **跨平台硬堆限制 `CapAllocator<System>`**（解决 Linux `distroless` / macOS / Windows 上 `RLIMIT_AS` 不可靠的问题）：
   - 仅定义在 `cyberapi-bridge` 二进制（或仅供 `cyberapi-bridge` 使用的小模块）：内部维护 `ALLOCATED: AtomicUsize` 与 `LIMIT: AtomicUsize`（默认值 `usize::MAX`，因此常规主 server 进程几乎零开销，只多一次 Relaxed 原子加减，绝不阻塞、绝不限制主 server）；
   - 当 `--script-worker` 激活后，先把 `LIMIT` 设为 `64 MiB`（`alloc`/`realloc` 超限直接返回 `null_mut()`）；配合 `set_oom_hook` 或子进程异常退出码：一旦恶意脚本写出 `28` 次 `s = s + s` 字符串倍增，子进程在 `64 MiB` 处**立即中止且只杀掉该子进程本身**，父进程 `SubprocessScriptRunner` 将其转换为干净的 `ScriptErrorKind::MemoryLimit` 返回给调用方。
3. **子进程环境与并发受控**：
   - `Command::new(current_exe).arg("--script-worker").env_clear()`（确保子进程读不到 `CYBERAPI_BRIDGE_STORE`、`CYBERAPI_BRIDGE_OIDC_CLIENT_SECRET`、`CYBERAPI_BRIDGE_GIT_MIRROR_TOKEN`、环境变量密钥等任何敏感环境变量！）；
   - `stdin/stdout` 管道通讯，`stderr` 截断收集至多 `4 KiB`（绝不向子进程传文件句柄、不打开网络套接字）；
   - 子进程并发由 bridge 专属信号量 `Semaphore`（容量 `min(max_sends, 8)`）限流，避免大量并发监控 / MCP 同时派生海量 worker 进程，同时受既有 `InFlight::start(&account.id)` 与全局 `InFlight` 限流保护；
   - **响应体大小上限**：bridge 调用后置脚本构造 `ScriptResponseView` 时，若 HTTP 响应体超过 **`2 MiB`（`MAX_BRIDGE_RESPONSE_BODY_FOR_SCRIPT`）**，不向 worker 传全量 64 MiB body，而是截断/置空并设 `body_omitted_for_script = true`（若后置脚本调用 `.text()` / `.json()` 则报错提示响应体超过脚本 `2 MiB` 上限）。

---

## 5. 数据模型（`MODEL` `27 → 28`）、目录格式、历史对比、`M3` 导入导出与 MCP

### 5.1 模型与序列化（`crates/cyberapi-core`）

- `cyberapi_core::version::MODEL`: `27` → **`28`**。
- `HttpRequest`（含 `StoredRequest`）、`FolderSettings`、`ProjectSettings`（在 `crates/cyberapi-core/src/model.rs`）：
  ```rust
  #[serde(default, skip_serializing_if = "String::is_empty")]
  pub pre_request_script: String,
  #[serde(default, skip_serializing_if = "String::is_empty")]
  pub post_response_script: String,
  ```
- **向后兼容不变量**：所有结构体均保留 `#[serde(default)]` / `#[serde(from = "StoredRequest")]`，旧版本客户端序列化结果不含新字段时默认读取为空串；老版本号（`< 28`）仍走现有的同步只读保护机制（见 `version.rs:19`），`HttpRequest.extra` 机制保持不变。

### 5.2 `B12` 目录格式与 `G9` git 镜像（`crates/cyberapi-core/src/dir_format/`）

- `DirProjectSettings`（`cyberapi.yaml` 的 `settings` 节）、`FolderDoc`（`_folder.yaml`）与 `ApiDoc`（`<slug>.yaml`）同步增加可选 `pre_request_script` 与 `post_response_script`（均规范化换行并忽略空串）。
- 导出时使用 `normalize_newlines` 输出为确定性的 YAML 多行块标量（`|`），保证导出后再导入 **字节级往返无损**。

### 5.3 `G8` 历史版本对比（`crates/cyberapi-core/src/versions.rs`）

- `versions::request_text(request: &HttpRequest)`：把 `pre_request_script` 与 `post_response_script` 从首段 JSON 剥离，改由 `part("pre-request script", &request.pre_request_script)` 与 `part("post-response script", &request.post_response_script)` 按行展示，确保脚本换行改动能以逐行 Diff 高亮显示（遵循 `BUG-20` 约定）。
- 项目与目录设置的对比同样因为 `FolderSettings` / `ProjectSettings` 包含这两个字段而自动进入变更检测（`ProjectChanges`）。

### 5.4 `M3` 导入改造与各格式导出策略

1. **导入策略升级（`crates/cyberapi-core/src/import/script.rs` 与 `lost.rs` + 各导入器）**：
   - **前置脚本**：Postman `prerequest`、Bruno `script:pre-request`、OpenCollection `/runtime/scripts` (`before-request`)、Insomnia `preRequestScript` 等**直接原样写入对应 `HttpRequest::pre_request_script`、`FolderSettings::pre_request_script` 或 `ProjectSettings::pre_request_script`**（不再写入 `description` 也不记为整个脚本丢失）。
   - **后置 / 测试脚本（声明式优先，剩余转入脚本）**：
     - 继续执行现有静态转换 `convert_script(PostResponse, source)` 提取原生 `Assertion` 与 `Extraction`；
     - **关键防重与依赖保留**：`convert_script` 只把能完整转为原生 `Assertion` / `Extraction` 的语句消耗掉；任何剩余的 `unconverted` 语句（连同它所依赖的 `AliasDecl` 局部变量声明，如 `const data = pm.response.json();`）**不再追加到 `description`**，而是直接写入 `HttpRequest::post_response_script`（或 `FolderSettings`/`ProjectSettings::post_response_script`）；**已转成原生断言/提取的语句不保留在 `post_response_script` 里**，避免同一断言在发送时既跑声明式又跑 JS 跑两遍。
     - 保留特例：Bruno `.bru` 非 JS 的声明式 KV 语法段落 `apply_bru_asserts` / `apply_bru_post_vars` 若某行语法无法解析，仍保留现有写入 `description` + `Lost` 的行为（因其本身不是可执行的 JavaScript）。
     - **不迁移历史已导入的 `description`**：早先版本导入时已经拼进 `description` 的旧代码块保持不动。
   - **精确的 `Lost` 导入报告**：
     - 不再把正常可执行的 JS 脚本整体列入 `LostKind::Script`；
     - 新增轻量文本扫描：仅当导出的 `pre_request_script` 或 `post_response_script` 中检测到**本沙箱明确不支持的调用**（`pm.sendRequest`、`bru.sendRequest`、`setNextRequest`、`pm.cookies.jar`、除 `require('crypto-js')` 外的 `require(...)`、`fetch(`、`fs.`、`process.env`）时，才在 `Lost` 中列出对应条目与调用名称；
     - 若脚本中包含环境变量写操作（`pm.environment.set`、`pm.collectionVariables.set`、`pm.globals.set`、`bru.setEnvVar`），在导入报告中附带一条说明提示（依据 `ADR 0003`：脚本写入会在运行时进会话级运行时变量，不会改动共享环境定义）。
2. **导出与复制为代码策略**：
   - **Postman v2.1 导出（`crates/cyberapi-core/src/export/postman.rs`）**：将非空的 `pre_request_script` / `post_response_script` 写回集合根（`collection.event`）、目录（`folder.event`）与接口（`item.event`），格式为标准 `{ "listen": "prerequest" | "test", "script": { "type": "text/javascript", "exec": [...] } }`；
   - **CyberAPI 原生 JSON 导出 & `B12` 目录导出**：全量无损保留；
   - **OpenAPI / HAR / `.http`**：不导出脚本；
   - **复制为代码（`cyberapi_service::code`）**：直接使用读者当前持久化的 `RuntimeValues` 与 `{{…}}` 模板求值生成目标代码，**不执行前置脚本**（保证代码生成纯正、瞬时、无副作用）。

### 5.5 `H1` 与 `A5b` MCP 工具（`crates/cyberapi-core/src/mcp.rs` & `crates/cyberapi-service/src/mcp.rs`）

- `get_api`：返回字段新增 `"preRequestScript"`（`request.pre_request_script`）、`"postResponseScript"`（`request.post_response_script`）以及 `"inheritedScripts"`（列出项目与外层目录是否存在前置/后置脚本，供 AI 助手理解完整上下文，大文本经 `MAX_TEXT_CHARS` 截断）；
- `create_api` / `update_api`（`can_write` 令牌）：`cyberapi_core::mcp::written` 新增接受可选字符串字段 `preRequestScript` 与 `postResponseScript`（各自校验 `<= 64 KiB`）；
- `send_api`（`can_send` 令牌）：按 §6 / §7 执行前置脚本与后置脚本；响应 JSON 除了原有的 `"assertions"` 外，合并或附带 `"scriptTests"`（含名称、作用域、通过状态、打码后报错）与打码后的 `"console"` 日志摘要。

---

## 6. 会话级运行时变量持久化规范（`ADR 0003`）

### 6.1 零迁移复用 `prefs` 存储层

不新增数据库表，**零 SQLite / Turso 与 SQL 迁移**，直接沿用现有的 `prefs` 表及 `secrets/{collection}` 的架构模式：

- **`PrefStore` trait（`crates/cyberapi-store/src/lib.rs`）新增两方法**：
  ```rust
  /// A5 / ADR 0003: the reader's persisted session runtime variables for
  /// `collection` (written by extractions and scripts). Never synced or backed up.
  fn runtime_values(&self, collection: CollectionId) -> StoreFuture<RuntimeValues>;
  fn set_runtime_values(&self, collection: CollectionId, values: RuntimeValues) -> StoreFuture<()>;
  ```
- **作用域键约定**：`fn runtime_scope(collection: &CollectionId) -> String { format!("runtime/{collection}") }`。
- **各 Store 实现细则**：
  1. **`MemoryStore`（`crates/cyberapi-store/src/memory.rs`）**：按项目存放 `RuntimeValues`；`CollectionStore::delete` 时清零；纳入 `Probe::rows_of` 验证。
  2. **`TursoStore`（`crates/cyberapi-store-turso/src/lib.rs`）**：
     - 对每一个非空 value 在写入前使用 `inner.cipher`（即 `F18` 的 `MasterKeyCipher` AES-256-GCM `enc:v1:…`）逐条加密，读取时逐条解密（与 `secret_values` / `set_secret_values` 第 1693–1730 行完全一致）；
     - 同时覆盖桌面**本地项目**与桌面登录后持有的**服务器项目工作副本（`ServerCopy::desktop`）**，绝不触发项目 `revision` 递增或标记未同步；
     - `CollectionStore::delete` 的清理数组（第 927 行）补充 `runtime_scope(&id)`；
     - **绝不进入备份与导出**。
  3. **`SqlStore`（`crates/cyberapi-store-sql/src/scoped.rs`）**：
     - 按 `(account, scope = "runtime/{collection}")` 读写 `prefs` 表，复用现有 `PREF_GET`、`PREF_UPSERT`、`PREFS_DELETE_SCOPE`；
     - **权限**：允许 `CollectionRole::Viewer` 以上（`Viewer`、`Editor`、`Manager`）调用（只检查该账号对该项目有读取权限即可读写自己的 `runtime_values`），确保网页端只读查看者发送接口也能正常驱动登录脚本并保持自己的运行时令牌；
     - **安全与隔离**：不递增项目 `revision`，不写入 `project_versions` 与 `git_mirror_queue`，不同账号完全隔离，`CollectionStore::delete` 随项目一并清理 `PREFS_DELETE_SCOPE`；
     - 检查 `crates/cyberapi-store-sql/src/sql.rs`：若新增了清理语句 `PREFS_CLEAR_RUNTIME` 或按现有 `PREFS_DELETE_SCOPE` 清理，确保任何新 SQL 常量加入 `placeholders_count_up_from_one_in_order` 的 `ALL` 列表。
  4. **`BridgeStore` & `Call`（`crates/cyberapi-store-bridge/src/lib.rs`）**：
     - 新增 `Call::PrefsRuntimeValues { collection: CollectionId }` 与 `Call::PrefsSetRuntimeValues { collection: CollectionId, values: RuntimeValues }`；
     - 在 `Call::changes_project(&self)` 中显式返回 `false`；
     - 在 `cyberapi-store-bridge` 的服务端 `dispatch` 中转发到 `storage.prefs()`，在 `BridgeStore` 转发 `Call`。
  5. **一致性测试（`crates/cyberapi-store/src/conformance.rs`）**：
     - 新增一致性检查：验证 `runtime_values` 读写往返、`Viewer` 可读写、`A/B` 账号隔离、`CollectionStore::delete` 删除时连同清理；实施期间照规范临时改坏 `MemoryStore` 确认测试会挂并立即还原核对 `git diff`。

### 6.2 各执行入口的隔离矩阵与移除 `hydrate_extractions`

- **打开工作区时**：
  - `WorkspaceState` 直接通过 `storage.prefs().runtime_values(collection)` 加载已持久化的 `RuntimeValues`；
  - **彻底删除 `WorkspaceState::hydrate_extractions` 及其调用**（`src/states/workspace.rs:1823`、`:2046`、`:3162` 等相关逻辑），停止在打开项目或同步后用历史响应重算运行时变量。
- **不同执行模式的变量隔离矩阵**：

| 执行入口 | 初始运行时层 | 发送期间变量流转 | 结束后持久化目标 |
|---|---|---|---|
| **GUI 单次发送**（含网页查看者） | 读者该项目的 `RuntimeValues` | 提取与前后置脚本写入更新该层 | 串行 `run_serial` 写回 `prefs().set_runtime_values` |
| **GUI 运行器（`A3`）** | 读者该项目的 `RuntimeValues` | 各步骤之间延续提取与脚本写入；CSV/JSON 数据行仅作临时 `run_row_vars`（优先级更高但只活当前轮次，**不混入**持久化层） | 运行步骤结束后（或每步成功后）持久化非数据行的 `RuntimeValues` |
| **压测（`A7`）** | 读者初始 `RuntimeValues` 的**只读快照** | 仅执行**前置脚本**；脚本写入仅对当前那一次虚拟请求的模板生效，**丢弃不写回** | 不写 `prefs`（避免高并发竞态写库） |
| **监控（`G7` + `A5b`）** | **空 `RuntimeValues::default()`** | 仅在该次监控多步骤之间流转（用完即弃） | **不落库、不碰任何读者 `prefs`** |
| **MCP `send_api`（`A5b` & `H2`）** | 调用者账号的 `prefs().runtime_values(collection)` | 提取与前后置脚本写入更新该层 | 保存回调用者账号的 `prefs().set_runtime_values(collection, ...)` |
| **`cyberapi-cli run`** | 空内存 `RuntimeValues`（仅本次 CLI 运行存活） | `--var` / `--data` 作只读 `run_row_vars`，提取与脚本写入贯穿步骤 | 不写存储 |

- **变量弹窗（`src/views/variables_dialog.rs`）**：
  - 原展示 `session_extracted` 的区域统一升级为展示当前项目的 `RuntimeValues`（含提取与脚本写入的键值，标明“会话级运行时变量”，对匹配项目秘密变量值或敏感变量名的条目默认掩码并支持切换明文预览）；
  - 支持单条删除（从 `RuntimeValues` 移除该键并保存）与保留并语义更新一键清空按钮 **`"清空运行时变量"` / `"Clear runtime variables"`**（立即置空并持久化到 `prefs`）。

---

## 7. 执行管线、出错语义、编辑器与 Console 面板规范

### 7.1 单次请求执行管线与原子错误语义

```mermaid
flowchart TD
    S0["1. 组装层级链: 项目 -> 外层目录 -> 内层目录 -> 接口"] --> S1["2. 克隆为 ScriptRequestDraft 与 RuntimeValues 工作副本"]
    S1 --> S2{"有前置脚本?"}
    S2 -->|有| S3["3. 逐层执行前置脚本（每层全新 QuickJS Context）"]
    S2 -->|无| S4
    S3 -->|抛错 / 超限 / 超时| E1["中止发送: 返回 SendFailure::PreScript（回滚 RuntimeValues, 保留已输出日志并打码, 不入历史）"]
    S3 -->|成功| S4["4. 应用请求草稿修改与 RuntimeValues -> 模板求值 -> R19 Cookie -> Auth 签名"]
    S4 --> S5["5. HttpEngine 发送请求（重定向各跳不重复跑脚本）"]
    S5 --> S6["6. 记录 Set-Cookie -> 执行声明式提取（更新 RuntimeValues）"]
    S6 --> S7{"有后置脚本?"}
    S7 -->|有| S8["7. 逐层执行后置脚本（出错/超限仅记为失败的 ScriptTestResult, 不丢响应, 继续下层）"]
    S7 -->|无| S9
    S8 --> S9["8. 执行声明式断言 -> 持久化 RuntimeValues -> 秘密打码日志与测试 -> 写入历史"]
```

关键边界规则：

1. **前置脚本执行在模板求值与 `Auth` 签名之前**：允许前置脚本设置请求头、路径或更新 `RuntimeValues` 变量（例如生成时间戳/随机串供 `{{…}}` 或 `Auth` 使用），然后统一过模板求值、Cookie 附加与 `AwsSigV4` / `JwtBearer` / `OAuth2` / `Digest` 签名。
2. **前置脚本出错行为**：
   - 返回 `SendFailure::PreScript { error: ScriptError, logs: Vec<ScriptLogEntry> }`（所有内容已打码）；
   - **不发送网络请求、不写入响应历史、不向存储写入本轮前置脚本刚修改一半的 `RuntimeValues`（避免半成品脏状态污染后续发送）**；
   - 响应区显示醒目错误提示卡（精确展示出错作用域如 `[前置脚本 · 目录 Auth] 第 12 行第 5 列：ReferenceError: foo is not defined`），并把错误发生前收集到的 `logs` 填入当前标签页的 Console 面板便于排查。
3. **后置脚本出错行为**：
   - HTTP 响应体、头与耗时**照常显示并写入历史**（包括脚本 `console` 输出）；
   - 该出错层之前已经通过的 `pm.test` 结果全部保留；为出错层额外追加一条失败的 `ScriptTestResult { name: "<scope> post-response script", scope, passed: false, error: Some(...) }`；后续更内层的后置脚本与声明式断言仍照常执行；
   - 声明式**提取**先于后置脚本执行（以便后置脚本直接读取刚刚提取的变量），声明式**断言**最后执行（若只发生 HTTP 传输失败且无交换响应 `Exchange`，则跳过声明式提取和后置脚本，仅保留已有前置日志）。
4. **独立执行边界**：
   - WebSocket 与客户端流式 gRPC 在 `send_with` 入口前仍返回 `SendFailure::WebSocket` / `SendFailure::GrpcStream`，不运行 HTTP 脚本管线；
   - 运行器单步在前置脚本失败时，该步骤在界面与 `RunRecord`（`A12`）记为 `StepStatus::Failed` 并带一条 `CheckKind::ScriptTest` 失败记录，遵循 `--bail` / `bail` 停止策略。

### 7.2 UI 编辑器与 Console 面板拆分（`src/views/workspace/`）

为严控现有超大文件行数（`request_editor.rs` 与 `response_panel.rs`），新增组件全部拆为独立子模块：

1. **接口脚本标签页**：
   - 在 `crates/cyberapi-core/src/prefs.rs` 的 `RequestTab` 中新增 `Scripts`（放在 `Auth` 之后、`Assertions` 之前，对所有方法含 `gRPC` 与常规 HTTP 均可见）；当 `pre_request_script` 或 `post_response_script` 非空时在标签标题上展示圆点提示；
   - 新建 **`src/views/workspace/scripts_editor.rs`**：提供“前置脚本 / 后置脚本”两段切换（带各自非空状态标识）、继承链只读提示条（“继承上级脚本：项目、目录 Auth”）、等宽代码编辑器（遵循界面与代码字号设置 `TextPrefs` 及 `soft_wrap` 设置）、常用代码片段插入下拉菜单（“读写环境变量”、“HMAC-SHA256 签名头”、“状态码与 JSONPath 断言”、“响应耗时校验”）。对 `Viewer`（`!editable`）禁用编辑；
   - 修改时复用 `ApiState` 现有 `300 ms` 防抖保存并走 `states::run_serial` 串行队列；同样遵守“同一接口同时只能有一个活跃编辑器（`apart_window`）”。
2. **目录设置 / 项目设置中的脚本编辑（`src/views/workspace/settings_dialogs.rs`）**：
   - 在 `FolderSettingsView` 与 `ProjectSettingsView`（使用独立子视图或 `scripts_editor` 中的可复用组件）开放编辑该目录 / 该项目的 `pre_request_script` 与 `post_response_script`；保存时保留 `ProjectSettings` / `FolderSettings` 其余全部字段；`Viewer` 为只读展示。
3. **响应区 Console 面板**：
   - 在 `src/views/workspace/response_panel.rs` 的 `ResponseTab` 新增 `Console` 标签页（有日志或前置脚本错误日志时显示数量角标）；
   - 新建 **`src/views/workspace/console_panel.rs`**：按时间顺序展示 `ScriptLogEntry`（含级别色标 `LOG` / `INFO` / `WARN` / `ERROR` / `DEBUG`、来源层级标签如 `项目` / `目录 Auth` / `接口`、相对耗时 `+4ms` 及已打码日志内容），支持按级别过滤（全部 / 警告+错误）、复制全部、清空当前显示。
   - **断言结果聚合**：响应面板现有的断言列表与 `A12` 运行记录统一展示 `Assertion`（`CheckKind::Assertion`）与 `ScriptTestResult`（`CheckKind::ScriptTest`），通过/失败统计合并计算。

### 7.3 实施与迁移验证门禁

1. 静态与全量单测：`cargo fmt --check`、`make lint`、`cargo test --all`（含 `crates/cyberapi-script` 全套 QuickJS JS API、内存炸弹 / 灾难性正则中断、Chai 断言、CryptoJS、A13 共享脚本，以及 `M3` / `B12` / `G8` / `Postman` 导出单测）。
2. 数据库与一致性：`crates/cyberapi-store` 一致性测试、`make db-up && make test-sql`（覆盖 `SqlStore` `runtime_values` 与 `cyberapi-bridge` `--script-worker` 超时 / 64 MiB 堆溢 / 环境变量隔离 / 监控 & MCP 集成测试）。
3. 浏览器 Wasm 端与工作流验证（不得与 `make lint` 并行）：
   - `make check-web`（`wasm32-unknown-unknown` 纯 Rust 主包检查）与 `cyberapi-script-worker` 的 `wasm32-wasip1 --locked` clippy/check（使用 `WASI_SDK_VERSION=35.0`）；
   - `scripts/web-bundle.sh --release` 与 `./scripts/wasm-size.sh`（核实 `cyberapi_web_bg.wasm.zst <= 9,017,753` B 且 `cyberapi_script_worker.wasm.zst <= 1,105,920` B）；
   - `node scripts/test-script-worker.mjs`（验证 0 ms 快速路径、Worker 全局网络/存储封锁、`pm.*`/`CryptoJS`/`expect`/`jsonSchema`/`shared`、64 MiB 内存炸弹恢复及 1,000 ms 正则超时 `worker.terminate()` 后恢复）；
   - `actionlint .github/workflows/*`。
4. 双语与 UI 实测：补齐 `locales/zh-CN.toml` 与 `locales/en.toml`、双语用户文档（`docs/FEATURES*.md`、`docs/CHECKS*.md`、`docs/IMPORT*.md`、`docs/DEPLOY*.md`），并按 `.agents/rules/ui-inspection.md` 在 `/tmp` 隔离环境下实拍截图验证。

---

## 8. 架构与预算拍板记录（含 QuickJS + WASI Worker 迁移更新）

1. **网页版双 Wasm 包与体积预算（2026-12-19 更新）**：从单包 Boa（`9,646,899` B 预算）拆分为纯 Rust 主包 `cyberapi_web_bg.wasm.zst`（预算 **`9,017,753` B / `8.60 MiB`**，实测 `8,576,122` B）+ 懒加载 WASI 脚本 Worker `cyberapi_script_worker.wasm.zst`（预算 **`1,105,920` B / `1,080.00 KiB`**，实测 `1,031,909` B），构建固定 `wasi-sdk 35.0`（`WASI_SDK` / `WASI_SDK_PATH`）。
2. **四端沙箱硬隔离机制**：全部基于 QuickJS `64 MiB` VM 堆上限与 `1,000 ms` `interrupt_handler`；桌面端与 CLI 采用 OS 工作线程 + `1,000 ms` 超时；网页端采用懒加载 `wasm32-wasip1` Web Worker + 宿主全局网络/存储不可逆封锁 + `worker.terminate()` 硬强杀；`cyberapi-bridge`（`A5b`）采用 `--script-worker` + `env_clear()` + `CapAllocator` `64 MiB` 进程硬堆上限 + `SIGKILL`。
3. **`require('crypto-js')` 纯内存兼容别名**：严格禁止任意动态 `require(...)`，仅允许 `require('crypto-js')` 直接返回内置全局 `CryptoJS`（零文件/网络 IO），让存量 Postman / Bruno HMAC 签名脚本无需手动删改即可运行。
4. **L1 独立 Crate `crates/cyberapi-script`**：将 QuickJS 引擎、原生线程与 WASI Worker 桥接封装在 L1 `crates/cyberapi-script`（`wasm-vm` feature 隔离），使 L0 `crates/cyberapi-core` 保持纯数据类型、无时钟、无随机数和极速编译，且主页面 `wasm32-unknown-unknown` 保持零 C 依赖。
5. **压测与“复制为代码”的边界**：压测在有前置脚本时每次虚拟请求基于初始 `RuntimeValues` 只读副本执行前置脚本且**不回写**存储、**不执行**后置脚本；“复制为代码”直接按当前 `RuntimeValues` 与模板求值，**不触发**前置脚本执行。
