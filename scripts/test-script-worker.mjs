#!/usr/bin/env node
// Automated End-to-End test for CyberAPI's lazy WASI QuickJS Web Worker
// (`cyberapi-web/www/wasm/script_worker.js` + `cyberapi_script_worker.wasm`).
//
// Exercises:
// 1. Fast path: blank layers + empty templateCalls never spawns/fetches Worker.
// 2. Startup global lockdown inside Worker (`fetch`, `XMLHttpRequest`, `WebSocket`,
//    `EventSource`, `importScripts`, `BroadcastChannel`, `caches`, `indexedDB`,
//    `navigator.sendBeacon` are `undefined`, non-writable, non-configurable).
// 3. Relative `--base-path /sub/` loading + `pm.*`, `CryptoJS`, Chai `expect`,
//    `jsonSchema`, A13 `shared` modules, and `templateCalls`.
// 4. 64 MiB string bomb rejection (`s = s + s` x28) + same-Worker recovery.
// 5. QuickJS interrupt handler on infinite loop / catastrophic regex AND host
//    1,000 ms watchdog `worker.terminate()` + fresh-Worker recovery.

import assert from "node:assert/strict";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { Worker } from "node:worker_threads";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, "..");
const wasmDir = process.env.CYBERAPI_WASM_DIR
  ? path.resolve(process.env.CYBERAPI_WASM_DIR)
  : path.join(repoRoot, "cyberapi-web/www/wasm");

let workerJsName = "script_worker.js";
let workerWasmName = "cyberapi_script_worker.wasm";
const manifestPath = path.join(wasmDir, "asset-manifest.json");
if (fs.existsSync(manifestPath)) {
  const manifest = JSON.parse(fs.readFileSync(manifestPath, "utf8"));
  if (typeof manifest["wasm/script_worker.js"] === "string") {
    workerJsName = path.posix.basename(manifest["wasm/script_worker.js"]);
  }
  if (typeof manifest["wasm/cyberapi_script_worker.wasm"] === "string") {
    workerWasmName = path.posix.basename(manifest["wasm/cyberapi_script_worker.wasm"]);
  }
}

const workerJsPath = path.join(wasmDir, workerJsName);
const workerWasmPath = path.join(wasmDir, workerWasmName);

for (const file of [workerJsPath, workerWasmPath]) {
  if (!fs.existsSync(file)) {
    throw new Error(`Missing ${file}. Run scripts/web-bundle.sh first.`);
  }
}

const workerJsSource = fs.readFileSync(workerJsPath, "utf8");
const workerWasmBytes = fs.readFileSync(workerWasmPath);

let jsFetchCount = 0;
let wasmFetchCount = 0;

const server = http.createServer((req, res) => {
  const reqUrl = new URL(req.url, "http://127.0.0.1");
  if (reqUrl.pathname === `/sub/wasm/${workerJsName}`) {
    jsFetchCount += 1;
    res.writeHead(200, { "content-type": "application/javascript" });
    res.end(workerJsSource);
    return;
  }
  if (reqUrl.pathname === `/sub/wasm/${workerWasmName}`) {
    wasmFetchCount += 1;
    res.writeHead(200, { "content-type": "application/wasm" });
    res.end(workerWasmBytes);
    return;
  }
  res.writeHead(404);
  res.end("not found");
});

await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
const { port } = server.address();
const baseOrigin = `http://127.0.0.1:${port}/sub`;

// Bootstrap run inside a real Node `worker_threads` thread, mirroring a browser
// DedicatedWorkerGlobalScope before loading `/sub/wasm/script_worker.js`.
const WORKER_BOOTSTRAP = `
const { parentPort, workerData } = require("node:worker_threads");
const vm = require("node:vm");

(async () => {
  const resp = await fetch(workerData.scriptUrl);
  if (!resp.ok) throw new Error("failed to fetch worker script: " + resp.status);
  const code = await resp.text();

  const scope = globalThis;
  scope.self = scope;
  scope.location = {
    href: workerData.scriptUrl,
    search: new URL(workerData.scriptUrl).search,
  };
  scope.XMLHttpRequest = function MockXHR() {};
  scope.WebSocket = function MockWS() {};
  scope.EventSource = function MockES() {};
  scope.importScripts = function MockImportScripts() {};
  scope.BroadcastChannel = function MockBC() {};
  scope.caches = { open: async () => ({}) };
  scope.indexedDB = { open: () => ({}) };
  scope.openDatabase = function MockOpenDb() {};
  scope.Worker = function MockWorker() {};
  scope.SharedWorker = function MockSharedWorker() {};
  scope.ServiceWorker = function MockServiceWorker() {};
  scope.navigator = { sendBeacon: () => true };
  scope.postMessage = (msg) => parentPort.postMessage({ type: "reply", msg });

  vm.runInThisContext(code, { filename: workerData.scriptUrl });

  // Inspect global descriptors immediately after startup lockdown.
  const locked = {};
  for (const name of [
    "fetch",
    "XMLHttpRequest",
    "WebSocket",
    "EventSource",
    "importScripts",
    "BroadcastChannel",
    "caches",
    "indexedDB",
  ]) {
    const desc = Object.getOwnPropertyDescriptor(scope, name);
    locked[name] = {
      valueIsUndefined: scope[name] === undefined,
      writable: desc ? desc.writable : null,
      configurable: desc ? desc.configurable : null,
    };
  }
  locked.navigatorSendBeaconUndefined = scope.navigator.sendBeacon === undefined;
  parentPort.postMessage({ type: "locked", locked });

  parentPort.on("message", (msg) => {
    if (typeof scope.onmessage === "function") {
      scope.onmessage({ data: msg });
    }
  });
})().catch((err) => {
  parentPort.postMessage({ type: "fatal", error: String(err && err.stack || err) });
});
`;

class TestWorkerHarness {
  constructor() {
    this.worker = null;
    this.nextId = 0;
    this.pending = new Map();
    this.readyPromise = null;
  }

  isFastPath(input) {
    const allBlank = (input.layers || []).every((l) => !String(l.source || "").trim());
    const noTemplates = !input.templateCalls || input.templateCalls.length === 0;
    return allBlank && noTemplates;
  }

  async ensureWorker() {
    if (this.worker) {
      await this.readyPromise;
      return;
    }
    const scriptUrl = new URL(`./wasm/${workerJsName}`, `${baseOrigin}/`).href;
    const worker = new Worker(WORKER_BOOTSTRAP, {
      eval: true,
      workerData: { scriptUrl },
    });
    this.worker = worker;

    let resolveLocked;
    let rejectLocked;
    this.readyPromise = new Promise((res, rej) => {
      resolveLocked = res;
      rejectLocked = rej;
    });

    worker.on("message", (packet) => {
      if (packet.type === "locked") {
        resolveLocked(packet.locked);
        return;
      }
      if (packet.type === "fatal") {
        rejectLocked(new Error(packet.error));
        return;
      }
      if (packet.type === "reply") {
        const msg = packet.msg;
        const entry = this.pending.get(msg.id);
        if (!entry) return;
        clearTimeout(entry.timer);
        this.pending.delete(msg.id);
        const output = typeof msg.output === "string" ? JSON.parse(msg.output) : msg.output;
        entry.resolve(output);
      }
    });

    worker.on("error", (err) => {
      rejectLocked(err);
      for (const [id, entry] of this.pending) {
        clearTimeout(entry.timer);
        entry.reject(err);
        this.pending.delete(id);
      }
      this.worker = null;
    });

    return await this.readyPromise;
  }

  async terminate() {
    if (!this.worker) return;
    const w = this.worker;
    this.worker = null;
    this.readyPromise = null;
    await w.terminate();
  }

  async runPhase(input, timeoutMs = 1000) {
    if (this.isFastPath(input)) {
      return {
        request: input.request,
        runtime: (input.variables && input.variables.runtime) || {},
        mutations: [],
        logs: [],
        tests: [],
        templateResults: [],
        error: null,
      };
    }

    await this.ensureWorker();
    const id = ++this.nextId;
    const inputJson = JSON.stringify(input);

    return await new Promise((resolve) => {
      const timer = setTimeout(async () => {
        if (!this.pending.has(id)) return;
        this.pending.delete(id);
        await this.terminate();
        resolve({
          request: input.request,
          runtime: (input.variables && input.variables.runtime) || {},
          mutations: [],
          logs: [],
          tests: [],
          templateResults: [],
          error: {
            kind: "timeout",
            scope: { kind: "project" },
            message: `script execution exceeded ${timeoutMs} ms timeout`,
          },
        });
      }, timeoutMs);

      this.pending.set(id, { resolve, timer });
      this.worker.postMessage({ id, input: inputJson });
    });
  }
}

function makeInput(overrides = {}) {
  return {
    phase: "preRequest",
    layers: [],
    sharedLayers: [],
    templateCalls: [],
    request: {
      method: "GET",
      uri: "https://api.example.com/items",
      query: [],
      headers: [],
      inheritedHeaders: [],
      removedInheritedHeaders: [],
      contentType: "none",
      body: "",
    },
    response: null,
    cookies: {},
    variables: {
      sharedVars: [],
      envName: "staging",
      envVars: [["apiKey", "k1"]],
      folderVars: [],
      apiVars: [],
      runRowVars: [],
      runtime: {},
      dynamicVarsSeed: 123,
    },
    info: {
      eventName: "prerequest",
      requestName: "List Items",
      requestId: "api-1",
      iteration: 0,
      iterationCount: 1,
    },
    ...overrides,
  };
}

const harness = new TestWorkerHarness();

try {
  // 1. Fast path: blank layers must NOT spawn Worker or fetch .wasm.
  const t0 = performance.now();
  const fastOut = await harness.runPhase(
    makeInput({ layers: [{ scope: { kind: "project" }, source: "   \n  " }] }),
  );
  const fastMs = performance.now() - t0;
  assert.equal(fastOut.error, null);
  assert.equal(jsFetchCount, 0, "fast path must not load script_worker.js");
  assert.equal(wasmFetchCount, 0, "fast path must not fetch cyberapi_script_worker.wasm");
  console.log(`1. fast path ok (${fastMs.toFixed(2)} ms, 0 worker fetches)`);

  // 2. Startup lockdown verification inside the lazy Worker.
  const locked = await harness.ensureWorker();
  for (const [name, state] of Object.entries(locked)) {
    if (name === "navigatorSendBeaconUndefined") {
      assert.equal(state, true, "navigator.sendBeacon must be undefined");
      continue;
    }
    assert.equal(state.valueIsUndefined, true, `${name} must be undefined inside worker`);
    assert.equal(state.writable, false, `${name} must be non-writable`);
    assert.equal(state.configurable, false, `${name} must be non-configurable`);
  }
  assert.equal(jsFetchCount, 1);
  console.log("2. worker lockdown verified (fetch/XHR/WS/EventSource/importScripts/BroadcastChannel/caches/indexedDB blocked)");

  // 3. Full pm.*, CryptoJS, Chai expect, jsonSchema, A13 shared & templateCalls.
  const sharedLayers = [
    {
      scope: { kind: "project" },
      source: `export function hmacSign(msg, key) {
        return CryptoJS.HmacSHA256(msg, key).toString(CryptoJS.enc.Hex);
      }`,
    },
  ];
  const preOut = await harness.runPhase(
    makeInput({
      sharedLayers,
      layers: [
        {
          scope: { kind: "api", id: "api-1", name: "List Items" },
          source: `
            const sig = hmacSign("message", "secret");
            pm.request.headers.add({ key: "X-Sig", value: sig });
            pm.environment.set("sig", sig);
            console.log("signed", sig);
            pm.test("hmac & expect", () => {
              pm.expect(sig).to.equal("8b5f48702995c1598c573db1e21866a9b825d4a794d169d7060a03605796360b");
            });
          `,
        },
      ],
    }),
  );
  assert.equal(preOut.error ?? null, null);
  assert.equal(preOut.tests.length, 1);
  assert.equal(preOut.tests[0].passed, true, JSON.stringify(preOut.tests));
  assert.equal(
    preOut.runtime.sig,
    "8b5f48702995c1598c573db1e21866a9b825d4a794d169d7060a03605796360b",
  );
  assert.equal(
    preOut.request.headers.find((h) => h.key === "X-Sig")?.value,
    "8b5f48702995c1598c573db1e21866a9b825d4a794d169d7060a03605796360b",
  );

  const postOut = await harness.runPhase(
    makeInput({
      phase: "postResponse",
      response: {
        status: 200,
        statusText: "OK",
        latencyMs: 12,
        bodySize: 18,
        headers: [["Content-Type", "application/json"]],
        body: Buffer.from(JSON.stringify({ ok: true, n: 7 })).toString("base64"),
        bodyOmittedForScript: false,
      },
      layers: [
        {
          scope: { kind: "api", id: "api-1", name: "List Items" },
          source: `
            pm.test("status and jsonSchema", () => {
              pm.response.to.have.status(200);
              pm.response.to.have.jsonSchema({
                type: "object",
                required: ["ok", "n"],
                properties: { ok: { type: "boolean" }, n: { type: "integer" } }
              });
            });
          `,
        },
      ],
    }),
  );
  assert.equal(postOut.error ?? null, null);
  assert.equal(postOut.tests.length, 1);
  assert.equal(postOut.tests[0].passed, true, JSON.stringify(postOut.tests));

  const tplOut = await harness.runPhase(
    makeInput({
      sharedLayers,
      templateCalls: [{ name: "hmacSign", args: ["message", "secret"] }],
    }),
  );
  assert.equal(tplOut.error ?? null, null);
  assert.deepEqual(tplOut.templateResults, [
    {
      status: "value",
      value: "8b5f48702995c1598c573db1e21866a9b825d4a794d169d7060a03605796360b",
    },
  ]);

  const forbiddenOut = await harness.runPhase(
    makeInput({
      layers: [{ scope: { kind: "project" }, source: 'fetch("https://example.com");' }],
    }),
  );
  assert.equal(forbiddenOut.error?.kind, "forbiddenApi");
  assert.equal(wasmFetchCount, 1, "worker must fetch cyberapi_script_worker.wasm once");
  console.log("3. pm.* / CryptoJS / expect / jsonSchema / shared / templateCalls / forbiddenApi verified");

  // 4. 64 MiB string bomb rejection + same-Worker recovery.
  for (const bombSrc of [
    'let s = "a"; for (let i = 0; i < 28; i++) s = s + s; s.indexOf("z");',
    '"x".repeat(70 * 1024 * 1024);',
    'const arr = []; for (let i = 0; i < 20000; i++) arr.push(new Uint8Array(4096));',
  ]) {
    const bombOut = await harness.runPhase(
      makeInput({
        layers: [{ scope: { kind: "project" }, source: bombSrc }],
      }),
    );
    assert.ok(bombOut.error, `memory bomb must fail inside 64 MiB limit: ${bombSrc}`);
    assert.equal(
      bombOut.error.kind,
      "memoryLimit",
      `unexpected bomb error kind: ${JSON.stringify(bombOut.error)}`,
    );
  }
  const afterBomb = await harness.runPhase(
    makeInput({
      layers: [{ scope: { kind: "project" }, source: 'pm.environment.set("afterBomb", "ok");' }],
    }),
  );
  assert.equal(afterBomb.error ?? null, null);
  assert.equal(afterBomb.runtime.afterBomb, "ok");
  assert.equal(wasmFetchCount, 1, "same Worker recovered cleanly without refetch");
  console.log("4. 64 MiB memory bombs rejected (memoryLimit) & same-worker recovered");

  // 5a. QuickJS interrupt handler aborts catastrophic regex / infinite loop within 1,000 ms.
  const regexStart = performance.now();
  const regexOut = await harness.runPhase(
    makeInput({
      layers: [
        {
          scope: { kind: "project" },
          source: '/^(a+)+$/.test("a".repeat(32) + "!");',
        },
      ],
    }),
    1500,
  );
  const regexMs = performance.now() - regexStart;
  assert.ok(regexOut.error, "catastrophic regex must abort");
  assert.ok(regexMs < 1200, `catastrophic regex took too long (${regexMs.toFixed(1)} ms)`);

  // 5b. Host 1,000 ms watchdog termination + fresh Worker recovery on next run.
  // Use a short host watchdog (60 ms) against a heavy regex so we force the
  // worker.terminate() path deterministically even faster than QuickJS's 800 ms
  // internal interrupt handler, then verify a full 1,000 ms recovery run.
  const termOut = await harness.runPhase(
    makeInput({
      layers: [
        {
          scope: { kind: "project" },
          source: '/^(a+)+$/.test("a".repeat(28) + "!");',
        },
      ],
    }),
    60,
  );
  assert.equal(termOut.error?.kind, "timeout");
  assert.equal(harness.worker, null, "terminated worker handle must be cleared");

  const recoveredOut = await harness.runPhase(
    makeInput({
      layers: [{ scope: { kind: "project" }, source: 'pm.environment.set("afterTerminate", "fresh");' }],
    }),
    1000,
  );
  assert.equal(recoveredOut.error ?? null, null);
  assert.equal(recoveredOut.runtime.afterTerminate, "fresh");
  assert.equal(wasmFetchCount, 2, "fresh Worker spawned cleanly after terminate()");
  console.log(
    `5. catastrophic regex (${regexMs.toFixed(0)} ms, ${regexOut.error.kind}) + worker.terminate() & fresh recovery verified`,
  );
} finally {
  await harness.terminate();
  server.close();
}
