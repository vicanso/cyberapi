# 前置 / 后置脚本设计文档（A5 草案与 A5-spike 验证结论）

> 状态：草案（`A5-spike` 原型验证数据已实测完成，2026-12-06；第 3 批动手写 `A5` 代码前由维护者审阅拍板）。
>
> 依据：[ADR 0002（脚本只做计算，引擎用 Boa）](./adr/0002-scripts-are-pure-computation.md)、[ADR 0003（脚本写的变量只进会话级运行时变量）](./adr/0003-script-variable-writes-go-to-runtime-layer.md)、[issue-plan.md](./issue-plan.md#a5-前置--后置脚本) 与 [CONTEXT.md](../CONTEXT.md)。

---

## 1. A5-spike：Boa 原型验证实测结果

验证目标：`boa_engine = "0.22.0"`（`default-features = false, features = ["js"]`，不启用 `intl` 与 `temporal`）在主仓库 `nightly-2026-10-07` `wasm32-unknown-unknown` 与 macOS 原生 `--release` 下的体积、耗时、沙箱可控性及 `CryptoJS` 兼容度。**本次原型未合并进 `main` 的依赖。**

### 1.1 第 1 项：网页版 `.wasm.zst` 真实体积增量

将原型（含 `ContextBuilder`、`HostHooks`、`FixedClock`、`RuntimeLimits` 与 `CryptoJS` 垫片）临时接入 `cyberapi-web`，使用 `scripts/web-bundle.sh --release`（`--profile web-release` + `wasm-opt -Oz --strip-debug --strip-producers` + `zstd -19`）实测：

| 指标 | PERF-17 基线（无 Boa） | 接入 Boa 0.22.0 + CryptoJS 后 | 增量 | 相对基线 |
|---|---:|---:|---:|---:|
| `cyberapi_web_bg.wasm`（`wasm-opt -Oz` 后） | `26,423,819` bytes（25.20 MiB） | `29,779,685` bytes（28.40 MiB） | `+3,355,866` bytes（+3.20 MiB） | `+12.70%` |
| `cyberapi_web_bg.wasm.gz` | `10,612,633` bytes（10.12 MiB） | `~11.2 MiB` | — | — |
| `cyberapi_web_bg.wasm.zst` | `7,841,059` bytes（7.48 MiB） | `8,566,237` bytes（8.17 MiB） | **`+725,178` bytes（+708.18 KiB）** | **`+9.25%`** |

关键结论与预警：

- **可编译性**：`boa_engine 0.22.0`（`features = ["js"]`）与 `cyberapi-web` 的 `nightly-2026-10-07` 及 `gpui-fast-web` 锁定的依赖树**兼容，零构建冲突**。
- **预算余量**：`PERF-17` 设定的预算为 `8,625,164` bytes（余量 `784,105` bytes）。仅引擎与 `CryptoJS` 垫片已消耗掉 **92.5%** 的余量，仅剩 **`58,927` bytes（约 57.5 KiB）** 空间。第 3 批正式实现 `A5`（`pm.*`/`bru.*` 完整桥接 + 界面编辑器 + console 面板）及后续 `A13`、`H3` 时，**极有可能超出当前 10% 预算上限**，届时需由维护者拍板调高 `scripts/wasm-size.sh` 预算（或考虑进一步裁剪特性 / 分离 Web Worker 独立包）。
- **重复 ICU 依赖观察**：`boa_engine 0.22.0` 强依赖 `icu_normalizer ~2.3.0`（含 `icu_normalizer_data 2.3.0` 与 `icu_properties_data 2.3.0`），与工作区 `Cargo.lock` 中现有的 `icu_* 2.4.0` 会并存两套数据表。若第 3 批时升级 `boa_engine` 至支持 `icu 2.4` 的版本（或对齐 `icu`），有望省回部分体积。

### 1.2 第 2 项：105 行脚本执行耗时

测试脚本包含 20 条数组元素的遍历聚合、字段校验、3 次 `pm.test` / `pm.expect` 断言、`pm.environment.get/set` 读写、以及规范化查询串 + `CryptoJS.SHA256` / `CryptoJS.HmacSHA256`（Hex 与 Base64 输出）+ `CryptoJS.MD5` 计算。各预热后连续新建 `Context` 并执行 200 次：

| 运行环境 | 新建 `Context` + 注入全局环境（平均 / P95） | 编译并执行 105 行脚本（平均 / P95） | 单次总计（平均） |
|---|---:|---:|---:|
| macOS 原生 `--release` | `0.443 ms` / `0.825 ms` | `0.353 ms` / `0.372 ms` | `~0.80 ms` |
| `wasm32-unknown-unknown`（Node v24） | `1.036 ms` / `2.625 ms` | `0.880 ms` / `1.064 ms` | `~1.92 ms` |

结论：每次发送新建一个干净的 `Context`（无跨请求状态泄漏）的开销在原生端不到 1 ms、在 wasm 端约 2 ms，完全满足实时请求发送、运行器、压测和批量场景。

### 1.3 第 3 项：沙箱限制（时间、内存与逃逸面实测）

针对 Boa `0.22.0` 内置限制机制做了 7 项边界实测：

| 测试场景 | 实测结果 | 结论与风险 |
|---|---|---|
| `while (true) {}` | `Err(RuntimeLimitError::LoopIteration)` | **可拦** |
| `'x'.repeat(10_000_000)` | `Err(RuntimeLimitError::LoopIteration)` | **可拦**（`String.prototype.repeat` 接入了循环计数） |
| 无限递归 `f(n + 1)` | `Err(RuntimeLimitError::Recursion)` | **可拦** |
| 跨帧循环放大（`loop_limit = 1000, recursion = 64` 时递归内各跑 900 次循环） | `Ok("54900")` | **存在绕过**：`RuntimeLimits::loop_iteration_limit` 按**单个调用帧**计数，未做全局累计（最坏可放大 `recursion_limit × loop_iteration_limit` 倍） |
| `new ArrayBuffer(16 MiB)`（`HostHooks::max_buffer_size` 返回 `8 MiB`） | `Err(RangeError)`（`1 MiB` 返回 `Ok`） | **可拦 Buffer**（注：源码实际按**字节**而非文档注释的比特数比较） |
| 字符串倍增（仅 22 次循环：`s = s + s`） | `Ok("33554432")`（单串占 32 MiB+） | **无法靠 `RuntimeLimits` 拦住**：普通 JS 字符串 / 对象 / 数组堆分配不受 `RuntimeLimits` 或 `max_buffer_size` 限制，28 次循环即可耗尽进程或 wasm 内存 |
| 灾难性正则回溯 `/^(a+)+$/.test('a'.repeat(24) + '!')` | 阻塞并 `Ok("false")`，原生 `283.91 ms` / wasm `707.23 ms` | **无法靠 `RuntimeLimits` 拦住**：单条正则执行期间不触发 VM 字节码循环计数 |

另外核实了 `boa_engine 0.22.0` 源码中的可选项：

- `fuzz` feature 在 `Context::execute_one` 中对**每条字节码指令**扣减全局 `instructions_remaining`（`ContextBuilder::instructions_remaining(n)`），一旦归零即返回不可恢复的 `EngineError::NoInstructionsRemain`，能够从根本上堵住“跨帧循环放大”和 `try { while(true){} } catch {}`（但会引入 `arbitrary` dev/fuzz 传递依赖，需在正式设计阶段决定是否开启，或只给 `cyberapi-core` 按需开启）。
- 但是，**无论是否开启 `fuzz`，Boa 在单个原生函数/正则调用内都不会被字节码计数器打断，也不统计普通 JS 字符串和对象堆字节数。**

#### 第 3 批建议采取的分端硬隔离方案（需维护者确认）

不更换 Boa 引擎，按执行端特征补齐硬超时与内存上限：

1. **桌面端（原生）**：在独立工作线程执行脚本并配合执行超时监控；在“第 3 批”设计阶段评估是否允许可选全局字节码预算。
2. **网页版（`wasm32`）**：由于浏览器单线程无法抢占，若将脚本放在独立 Web Worker 中执行（或保留在主线程前先经明确超时决策），遇到死正则或内存膨胀时宿主页面可直接 `worker.terminate()` 释放整个 wasm 实例，不卡死主界面。
3. **`cyberapi-bridge`（A5b，多账号服务器端，高风险隔离面）**：监控与 MCP `send_api` 都在公用服务器上跑团队成员编写的脚本，**必须**做到硬时间截断与硬内存限制，建议采用**短生命周期沙箱子进程**（`cyberapi-bridge --script-worker`，通过 stdin/stdout 传单次请求 JSON，无网络无文件权限、`kill_on_drop(true)` + `tokio::time::timeout` 硬杀超时，并配合进程级内存上限或计数型分配器限制单次脚本堆内存）。

### 1.4 第 4 项：`CryptoJS` 兼容层验证

采用 Rust `NativeFunction`（底层复用工作区已有的 `md-5`、`sha1`、`sha2`、`hmac`、`base64`，**不新增加密库依赖**）+ 轻量 JS `WordArray` / `enc` 包装，已通过标准测试向量验证：

- `CryptoJS.HmacSHA256("message", "secret").toString(CryptoJS.enc.Hex)` → `8b5f48702995c1598c573db1e21866a9b825d4a794d169d7060a03605796360b`
- `CryptoJS.HmacSHA256("message", "secret").toString(CryptoJS.enc.Base64)` → `i19IcCmVwVmMVz2x4hhmqbgl1KeU0WnXBgoDYFeWNgs=`
- `CryptoJS.HmacSHA256("message", "secret").toString()`（默认 Hex）一致
- `CryptoJS.HmacSHA256(CryptoJS.enc.Utf8.parse("message"), CryptoJS.enc.Utf8.parse("secret")).toString(CryptoJS.enc.Hex)` 一致
- `CryptoJS.MD5`、`CryptoJS.SHA1`、`CryptoJS.SHA256`、`CryptoJS.SHA512`（及对应的 `Hmac*`）均按相同模式支持。

---

## 2. 第 3 批 A5 设计草案（待第 1、2 批期间细化并由维护者确认）

### 2.1 支持的 `pm.*` / `bru.*` 成员清单（初稿）

只做纯计算与请求/响应/变量操作；**明确不提供** `pm.sendRequest`、`require`、文件系统与任何远程加载能力。

- **日志**：`console.log` / `info` / `warn` / `error`（写入脚本输出面板；输出前经 `secrets::mask_sent` / `secrets::mask` 打码）。
- **变量读写**（全部写入会话级运行时变量，见 [ADR 0003](./adr/0003-script-variable-writes-go-to-runtime-layer.md)）：
  - `pm.variables.get/set/unset/has/toObject`
  - `pm.environment.get/set/unset/has/toObject`
  - `pm.collectionVariables.get/set/unset/has/toObject`
  - `pm.globals.get/set/unset/has/toObject`
  - `pm.variables.replaceIn(str)`（复用 `cyberapi-core` 模板求值）
  - `bru.getVar/setVar/getEnvVar/setEnvVar`
- **请求对象（`pm.request` / `req`）**：
  - 只读与前置修改：`url`、`method`、`headers`（`get/add/upsert/remove`）、`body`（raw 读取与替换）；前置脚本修改只作用于本次发送的临时请求副本，**不改写**保存的接口定义。
- **Cookie（`pm.cookies`）**：
  - `get/has/toObject`（遵循 `R19` 按项目配置的 `CookieScope`）。
- **响应对象（仅后置脚本，`pm.response` / `res`）**：
  - `code`、`status`、`responseTime`、`headers`（`get/has`）、`text()`、`json()`。
- **测试与断言（`pm.test` / `pm.expect`）**：
  - `pm.test(name, fn)`、`pm.expect(val).to.{eql,equal,be.a,be.an,include,match,have.property,have.lengthOf,be.below,be.above,be.true,be.false,be.null,be.undefined}` 及 `.not` 取反链。
  - 结果结构化为断言列表（`TestResult`），和原生断言一同显示在响应面板、运行器、运行记录（`A12`）、命令行 JUnit / HTML 及 MCP 回答中。
- **全局工具**：`CryptoJS`（见 1.4）、`atob` / `btoa`（Boa 未内置 Web API，需由宿主提供）、`URL` / `URLSearchParams`（常用签名与查询参数构造评估）。

### 2.2 数据模型字段与版本（`MODEL` +1）

- `HttpRequest` 新增 `pre_request_script: String` 与 `post_response_script: String`（`#[serde(default, skip_serializing_if = "String::is_empty")]`）。
- `FolderSettings` 与 `ProjectSettings` 同理新增可选的 `pre_request_script` / `post_response_script`。
- `cyberapi_core::version::MODEL` 递增 1；所有 `ProjectConfig`、备份、`B12` 目录格式与 Postman 导入/导出（写回 `event`）同步带上。

### 2.3 执行顺序、各端落点与出错表现

- **执行顺序**：
  1. **发送前**：先按 `项目 → 外层目录 → 内层目录 → 接口` 依次执行前置脚本（每步对请求副本和会话级运行时变量的修改传递到下一步与模板求值）；随后做模板求值、Cookie 附加与认证签名（SigV4 / JWT Bearer / OAuth）。
  2. **收到响应后**：先执行声明式**提取**，再按 `项目 → 外层目录 → 内层目录 → 接口` 执行后置脚本（写入会话级运行时变量与生成 `pm.test` 结果），最后运行原生**断言**。
- **出错表现**：
  - **前置脚本抛错或超限**：中止发送，不发请求，清晰展示错误堆栈及出错脚本所属层级（项目 / 目录名 / 接口）。
  - **后置脚本抛错或超限**：响应体正常显示与存入历史，该段后置脚本记为一条失败的测试并展示报错位置。
- **各端执行位置**：
  - 桌面端、命令行（`cyberapi-cli`）：本机执行；压测仅执行前置脚本。
  - 网页版：在浏览器端执行（运行完前置脚本并定稿请求副本后再交给 bridge 发送；查看者发送时也执行）。
  - 监控与 MCP（`A5b`）：在 `cyberapi-bridge` 的沙箱隔离工作单元内执行。

### 2.4 会话级运行时变量持久化与 Console 面板

- **持久化（取代启动重算）**：移除当前打开项目时用历史响应重算提取值的逻辑（`WorkspaceState::hydrate_extractions`）；改为按读者、按项目持久化会话级运行时变量（桌面端存在本机 `TursoStore` 并用 `F18` 主密钥加密；网页版随账号存在服务器 `prefs` 范围；不同步、不进备份）。变量弹窗提供一键清空该层入口。
- **Console 面板**：接口请求/响应区内嵌或可折叠显示脚本输出（按时间、级别、来源脚本层级展示），所有与当前项目秘密变量值匹配的子串在展示与记录前强制打码。
