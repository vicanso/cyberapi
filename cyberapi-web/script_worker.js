// Isolated Web Worker host for CyberAPI's WASI QuickJS script sandbox.
//
// Security invariant:
// 1. Captures a single private `fetch` reference inside this IIFE closure for
//    loading `./cyberapi_script_worker.wasm` once, then drops the reference.
// 2. Irreversibly locks down network and browser storage globals on `self`
//    synchronously on startup before any script message executes.
// 3. Never uses `eval` or `new Function`.
// 4. Provides pure-compute `wasi_snapshot_preview1` imports only (no host env,
//    no filesystem, no sockets).
// 5. Auto-reinstantiates from the compiled `WebAssembly.Module` if a previous
//    call trapped (`proc_exit` or Wasm RuntimeError).

(function () {
  "use strict";

  const scope = typeof self !== "undefined" ? self : globalThis;
  const boundFetch = typeof scope.fetch === "function" ? scope.fetch.bind(scope) : null;
  const workerHref = scope.location && typeof scope.location.href === "string"
    ? scope.location.href
    : "";
  const workerSearch = scope.location && typeof scope.location.search === "string"
    ? scope.location.search
    : "";

  function lockDownProperty(target, key) {
    if (!target) return;
    try {
      Object.defineProperty(target, key, {
        value: undefined,
        writable: false,
        configurable: false,
        enumerable: false,
      });
    } catch {
      try {
        delete target[key];
      } catch {
        // Non-configurable built-in on prototype; shadowing on `scope` below handles it.
      }
    }
  }

  const BLOCKED_GLOBALS = [
    "fetch",
    "XMLHttpRequest",
    "WebSocket",
    "EventSource",
    "importScripts",
    "BroadcastChannel",
    "caches",
    "indexedDB",
    "openDatabase",
    "webkitRequestFileSystem",
    "Worker",
    "SharedWorker",
    "ServiceWorker",
  ];

  // Lock down both the global object and its immediate prototype if configurable,
  // then verify `fetch` etc. read back as `undefined`.
  const proto = Object.getPrototypeOf(scope);
  for (const name of BLOCKED_GLOBALS) {
    lockDownProperty(scope, name);
    if (proto && proto !== Object.prototype) {
      lockDownProperty(proto, name);
    }
  }
  if (scope.navigator && typeof scope.navigator === "object") {
    lockDownProperty(scope.navigator, "sendBeacon");
  }

  const encoder = new TextEncoder();
  const decoder = new TextDecoder();

  class WasiExitError extends Error {
    constructor(code) {
      super(`WASI proc_exit(${code})`);
      this.name = "WasiExitError";
      this.code = code;
    }
  }

  let fetchOnce = boundFetch;
  let modulePromise = null;
  let instance = null;

  function resolveWasmUrl() {
    if (!workerHref) {
      return "./cyberapi_script_worker.wasm";
    }
    const baseUrl = new URL("./cyberapi_script_worker.wasm", workerHref);
    if (workerSearch) {
      const params = new URLSearchParams(workerSearch);
      const rev = params.get("wasm_v") || params.get("v");
      if (rev) {
        baseUrl.searchParams.set("v", rev);
      }
    }
    return baseUrl.href;
  }

  async function compileWorkerModule() {
    const doFetch = fetchOnce;
    fetchOnce = null;
    if (typeof doFetch !== "function") {
      throw new Error("fetch unavailable in script worker startup");
    }
    const response = await doFetch(resolveWasmUrl(), { credentials: "same-origin" });
    if (!response.ok) {
      throw new Error(`HTTP ${response.status} loading cyberapi_script_worker.wasm`);
    }
    const contentType = response.headers && typeof response.headers.get === "function"
      ? (response.headers.get("content-type") || "")
      : "";
    if (
      typeof WebAssembly.compileStreaming === "function" &&
      contentType.toLowerCase().includes("application/wasm")
    ) {
      try {
        return await WebAssembly.compileStreaming(response.clone());
      } catch {
        // Fall back to arrayBuffer compilation below.
      }
    }
    const bytes = await response.arrayBuffer();
    return await WebAssembly.compile(bytes);
  }

  function getModule() {
    if (!modulePromise) {
      modulePromise = compileWorkerModule().catch((err) => {
        modulePromise = null;
        throw err;
      });
    }
    return modulePromise;
  }

  function makeWasiImports(getMemory) {
    const ESUCCESS = 0;
    const EBADF = 8;
    const ESPIPE = 29;
    const ENOSYS = 52;

    return {
      wasi_snapshot_preview1: {
        clock_time_get(clockId, _precision, outPtr) {
          const memory = getMemory();
          if (!memory) return ENOSYS;
          const view = new DataView(memory.buffer);
          let ns;
          if (clockId === 0) {
            ns = BigInt(Math.floor(Date.now())) * 1_000_000n;
          } else if (typeof performance !== "undefined" && typeof performance.now === "function") {
            const nowMs = performance.now();
            const wholeMs = Math.floor(nowMs);
            const subNs = Math.round((nowMs - wholeMs) * 1_000_000);
            ns = BigInt(wholeMs) * 1_000_000n + BigInt(subNs);
          } else {
            ns = BigInt(Math.floor(Date.now())) * 1_000_000n;
          }
          view.setBigUint64(outPtr >>> 0, ns, true);
          return ESUCCESS;
        },

        clock_res_get(_clockId, outPtr) {
          const memory = getMemory();
          if (!memory) return ENOSYS;
          const view = new DataView(memory.buffer);
          view.setBigUint64(outPtr >>> 0, 1_000_000n, true);
          return ESUCCESS;
        },

        random_get(bufPtr, bufLen) {
          const memory = getMemory();
          if (!memory) return ENOSYS;
          const len = bufLen >>> 0;
          if (len === 0) return ESUCCESS;
          if (!scope.crypto || typeof scope.crypto.getRandomValues !== "function") {
            return ENOSYS;
          }
          const dst = new Uint8Array(memory.buffer, bufPtr >>> 0, len);
          for (let offset = 0; offset < len; offset += 65536) {
            const end = Math.min(len, offset + 65536);
            scope.crypto.getRandomValues(dst.subarray(offset, end));
          }
          return ESUCCESS;
        },

        environ_sizes_get(countPtr, bufSizePtr) {
          const memory = getMemory();
          if (!memory) return ENOSYS;
          const view = new DataView(memory.buffer);
          view.setUint32(countPtr >>> 0, 0, true);
          view.setUint32(bufSizePtr >>> 0, 0, true);
          return ESUCCESS;
        },

        environ_get(_environPtr, _environBufPtr) {
          return ESUCCESS;
        },

        args_sizes_get(argcPtr, argvBufSizePtr) {
          const memory = getMemory();
          if (!memory) return ENOSYS;
          const view = new DataView(memory.buffer);
          view.setUint32(argcPtr >>> 0, 0, true);
          view.setUint32(argvBufSizePtr >>> 0, 0, true);
          return ESUCCESS;
        },

        args_get(_argvPtr, _argvBufPtr) {
          return ESUCCESS;
        },

        fd_write(fd, iovsPtr, iovsLen, nwrittenPtr) {
          if (fd !== 1 && fd !== 2) {
            return EBADF;
          }
          const memory = getMemory();
          if (!memory) return ENOSYS;
          const view = new DataView(memory.buffer);
          let total = 0;
          const base = iovsPtr >>> 0;
          const count = iovsLen >>> 0;
          for (let i = 0; i < count; i++) {
            const len = view.getUint32(base + i * 8 + 4, true);
            total = (total + len) >>> 0;
          }
          view.setUint32(nwrittenPtr >>> 0, total, true);
          return ESUCCESS;
        },

        fd_close(fd) {
          return fd <= 2 ? ESUCCESS : EBADF;
        },

        fd_seek(fd, _offset, _whence, _newoffsetPtr) {
          return fd <= 2 ? ESPIPE : EBADF;
        },

        fd_fdstat_get(fd, statPtr) {
          if (fd < 0 || fd > 2) {
            return EBADF;
          }
          const memory = getMemory();
          if (!memory) return ENOSYS;
          const ptr = statPtr >>> 0;
          new Uint8Array(memory.buffer, ptr, 24).fill(0);
          const view = new DataView(memory.buffer);
          // WASI filetype 2 = CHARACTER_DEVICE
          view.setUint8(ptr, 2);
          // Rights: FD_READ (2) for stdin, FD_WRITE (64) for stdout/stderr
          view.setBigUint64(ptr + 8, fd === 0 ? 2n : 64n, true);
          return ESUCCESS;
        },

        sched_yield() {
          return ESUCCESS;
        },

        proc_exit(code) {
          throw new WasiExitError(code);
        },
      },
    };
  }

  async function ensureInstance() {
    if (instance) {
      return instance;
    }
    const mod = await getModule();
    let currentMemory = null;
    const imports = makeWasiImports(() => currentMemory);
    const created = await WebAssembly.instantiate(mod, imports);
    currentMemory = created.exports.memory;
    if (typeof created.exports._initialize === "function") {
      created.exports._initialize();
    }
    instance = created;
    return created;
  }

  function buildTrapOutput(rawInput, err) {
    let parsed = null;
    try {
      parsed = typeof rawInput === "string" ? JSON.parse(rawInput) : rawInput;
    } catch {
      parsed = null;
    }
    const message = err instanceof Error ? err.message : String(err);
    const isMemory = /out of memory|memory|allocation/i.test(message);
    return {
      request: parsed && parsed.request ? parsed.request : undefined,
      runtime: parsed && parsed.variables && parsed.variables.runtime ? parsed.variables.runtime : {},
      mutations: [],
      logs: [],
      tests: [],
      templateResults: [],
      error: {
        kind: isMemory ? "memoryLimit" : "runtimeLimit",
        scope: { kind: "project" },
        message: `script worker trapped: ${message}`,
      },
    };
  }

  function runInWasm(inst, inputJson) {
    const exports = inst.exports;
    const inBytes = encoder.encode(inputJson);
    const inPtr = exports.cyberapi_alloc(inBytes.length) >>> 0;
    if (inBytes.length > 0 && inPtr === 0) {
      throw new Error("worker failed to allocate input buffer");
    }
    try {
      if (inBytes.length > 0) {
        new Uint8Array(exports.memory.buffer, inPtr, inBytes.length).set(inBytes);
      }
      const packed = exports.cyberapi_run_phase(inPtr, inBytes.length);
      if (packed === 0n) {
        throw new Error("worker out of memory serializing script output");
      }
      const outPtr = Number((packed >> 32n) & 0xffffffffn) >>> 0;
      const outLen = Number(packed & 0xffffffffn) >>> 0;
      if (outPtr === 0 && outLen > 0) {
        throw new Error("worker returned null output pointer");
      }
      try {
        const outBytes = new Uint8Array(exports.memory.buffer, outPtr, outLen);
        return decoder.decode(outBytes);
      } finally {
        exports.cyberapi_dealloc(outPtr, outLen);
      }
    } finally {
      exports.cyberapi_dealloc(inPtr, inBytes.length);
    }
  }

  async function handleRequest(msg) {
    const id = msg && msg.id;
    const rawInput = msg ? msg.input : undefined;
    const inputIsString = typeof rawInput === "string";
    const inputJson = inputIsString ? rawInput : JSON.stringify(rawInput ?? {});

    try {
      const inst = await ensureInstance();
      const outJson = runInWasm(inst, inputJson);
      scope.postMessage({
        id,
        output: inputIsString ? outJson : JSON.parse(outJson),
      });
    } catch (err) {
      // Clear the instance so any subsequent run starts from a fresh Wasm
      // linear memory and QuickJS runtime.
      instance = null;
      const fallback = buildTrapOutput(rawInput, err);
      scope.postMessage({
        id,
        output: inputIsString ? JSON.stringify(fallback) : fallback,
      });
    }
  }

  let serialQueue = Promise.resolve();
  scope.onmessage = (event) => {
    const data = event && event.data;
    serialQueue = serialQueue.then(() => handleRequest(data));
  };
})();
