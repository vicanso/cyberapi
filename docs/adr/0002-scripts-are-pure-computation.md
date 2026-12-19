---
status: accepted
date: 2026-12-06
updated: 2026-12-19
---

# 脚本只做计算，引擎用 QuickJS（rquickjs）

从 Postman 等迁来的团队需要前置和后置脚本（签名、条件校验），而脚本不只在读者自己的机器上执行：网页版在页面里执行，监控和 MCP 在多账号共用的 bridge 上执行。因此：

- **脚本只做计算**：不能读写文件，没有网络（不提供 `pm.sendRequest`、`fetch`、`XMLHttpRequest`、`WebSocket`），没有通用 `require`（仅纯内存别名 `require('crypto-js')`），不加载任何远程代码，每次执行限时间（`1,000 ms`）、限内存（`64 MiB` 硬堆上限）。这样，在 bridge 上执行用户脚本不会变成借服务器访问内网（SSRF）或读服务器文件的入口，也守住了“不加载远程代码”这条底线（Apifox 2026 年 3 月的供应链事件）。
- **引擎用 QuickJS（`rquickjs`）**：初始实现曾使用纯 Rust 的 Boa，但实测其 VM 无法打断单次灾难性正则回溯，也无法在 VM 内精确拦住普通 JS 字符串倍增堆分配（`22` 次倍增即可绕过限制）；同时它向网页版主包 `cyberapi_web_bg.wasm` 引入了一套重复的 `icu_*` 数据表并推高首屏体积。改用 `rquickjs`（QuickJS-ng）后：
  - 原生与 WASI 均由 QuickJS 运行时直接执行 `set_memory_limit(64 MiB)`、`set_max_stack_size`、`ArrayBuffer` 限额（`8 MiB`）与 `set_interrupt_handler`（字节码与正则回溯路径上按 `1,000 ms` 墙钟与操作步数硬中断）；
  - 桌面端、`cyberapi-cli` 与 `cyberapi-bridge --script-worker` 编译原生 `rquickjs`；
  - 网页版保持主包 `cyberapi_web_bg.wasm`（`wasm32-unknown-unknown`）**零 C / 零 JS 引擎依赖**，改把 QuickJS（`cyberapi-script` 开启 `wasm-vm`）编译到独立轻量的 `wasm32-wasip1` 模块 `cyberapi_script_worker.wasm`，在浏览器 Web Worker 中**按需懒加载**（无脚本且无 `{{shared.*}}` 调用时不下载、不实例化）。
- **网页端零浏览器 IO 逃逸边界**：`script_worker.js` 在初始化阶段先绑定本地 `fetch` 仅用于拉取同源 `./cyberapi_script_worker.wasm`，随即通过不可写、不可配置的 `Object.defineProperty` 将 Worker 全局作用域内的 `fetch`、`XMLHttpRequest`、`WebSocket`、`EventSource`、`importScripts`、`BroadcastChannel`、`caches`、`indexedDB` 全部置为 `undefined`，禁用 `eval`/`new Function`，且仅向 WASI 实例暴露最小纯计算 `wasi_snapshot_preview1` 导入，保证浏览器沙箱与服务端沙箱具备同等的零网络、零存储、零逃逸面约束。

## 考虑过的做法

- 不做脚本，只扩充断言、提取和模板函数：每种脚本写法都要换成一个界面控件，迁移时转不了的脚本仍然丢失。
- 完整兼容 Postman（含 `pm.sendRequest`、内置 lodash / moment、`setNextRequest`）：等于在脚本里藏了一个能任意发请求的客户端，每一跳都要过发往地址检查，运行器的顺序也会被打乱。
- 继续使用 Boa（单块 `wasm32-unknown-unknown` 编译）：主包携带重复 `icu_*` 数据表且体积偏高，VM 内无法中断单条正则回溯或精确限制普通 JS 字符串堆分配，网页版一旦触发死正则会阻塞标签页。
- 将 QuickJS 直接静态链接进 `cyberapi_web_bg.wasm`（`wasm32-unknown-unknown`）：首屏主包体积仍会包含整套 JS 引擎，且失去独立 `Worker.terminate()` 的 `1,000 ms` 浏览器硬超时兜底。

## 后果

- 共享脚本（A13）、监控和 MCP 里执行脚本、AI 写脚本，都建立在这个 QuickJS 沙箱上。以后要给脚本加任何 IO 能力，都必须重新评估 bridge 与浏览器 Worker 上的安全边界。
- 网页版主包 `cyberapi_web_bg.wasm.zst` 摆脱 JS 引擎与重复 `icu_*` 依赖后体积显著回落；脚本能力拆入按需加载的 `cyberapi_script_worker.wasm.zst`（与 `script_worker.js`），两者分别受体积预算约束。
- 原生桌面、`cyberapi-cli` 与 `cyberapi-bridge` 通过 `cc` 编译 QuickJS C11 源码（使用 `rquickjs-sys` 预生成绑定，无需 `clang`/`libclang`）；网页脚本 Worker 构建链需要 `wasm32-wasip1` Rust target 与固定版本的 `wasi-sdk`。
