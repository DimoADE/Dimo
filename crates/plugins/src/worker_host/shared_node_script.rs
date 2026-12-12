pub(super) const SHARED_NODE_RUNNER_SCRIPT: &str = r#"
import { AsyncLocalStorage } from "node:async_hooks";
import { createInterface } from "node:readline";
import { PassThrough } from "node:stream";
import { pathToFileURL } from "node:url";

const als = new AsyncLocalStorage();
const realStdin = process.stdin;
const realStdoutWrite = process.stdout.write.bind(process.stdout);
const realStderrWrite = process.stderr.write.bind(process.stderr);
const realCwd = process.cwd.bind(process);

const slots = new Map();
const servicesMap = new Map();

function normalizeServiceKey(key) {
  return typeof key === "string" ? key : String(key?.id ?? "");
}

class SharedServiceContainer {
  constructor() {
    this.records = new Map();
    this.listeners = new Map();
    this.globalListeners = new Set();
    this.interceptors = new Map();
    this.pluginOwnedDisposers = new Map();
  }

  provide(key, implementation, ownerPluginId) {
    const id = normalizeServiceKey(key);
    const slot = als.getStore();
    const resolvedOwner =
      ownerPluginId ?? (slot ? slotKey(slot.pluginId, slot.generation) : undefined);
    const record = { id, ownerPluginId: resolvedOwner, value: implementation };
    this.records.set(id, record);
    servicesMap.set(id, implementation);
    this._notify(id);
    return () => {
      if (this.records.get(id) === record) {
        this.records.delete(id);
        servicesMap.delete(id);
        this._notify(id);
      }
    };
  }

  get(key) {
    return this.inject(key);
  }

  inject(keyOrDeps, effect, ownerPluginId) {
    if (!Array.isArray(keyOrDeps)) {
      const id = normalizeServiceKey(keyOrDeps);
      return this.records.get(id)?.value;
    }
    if (typeof effect !== "function") {
      throw new Error(
        "ServiceContainer.inject(deps, effect) requires an effect callback",
      );
    }
    const slot = als.getStore();
    const resolvedOwner =
      ownerPluginId ?? (slot ? slotKey(slot.pluginId, slot.generation) : undefined);
    const depIds = keyOrDeps.map((dep) => normalizeServiceKey(dep));
    let currentCleanup;
    let disposed = false;

    const evaluate = () => {
      if (disposed) return;
      if (typeof currentCleanup === "function") {
        const prev = currentCleanup;
        currentCleanup = undefined;
        try {
          prev();
        } catch {}
      }
      if (depIds.every((id) => this.records.has(id))) {
        const resolved = {};
        for (const id of depIds) {
          resolved[id] = this.records.get(id)?.value;
        }
        Object.defineProperty(resolved, Symbol.iterator, {
          enumerable: false,
          value: function* () {
            for (const id of depIds) {
              yield resolved[id];
            }
          },
        });
        try {
          currentCleanup = effect(resolved);
        } catch {}
      }
    };

    const unsubs = depIds.map((id) => this.onServiceChange(id, evaluate));
    evaluate();

    const disposer = () => {
      if (disposed) return;
      disposed = true;
      for (const unsub of unsubs) unsub();
      if (typeof currentCleanup === "function") {
        const prev = currentCleanup;
        currentCleanup = undefined;
        try {
          prev();
        } catch {}
      }
      if (resolvedOwner) {
        this.pluginOwnedDisposers.get(resolvedOwner)?.delete(disposer);
      }
    };

    if (resolvedOwner) {
      let owned = this.pluginOwnedDisposers.get(resolvedOwner);
      if (!owned) {
        owned = new Set();
        this.pluginOwnedDisposers.set(resolvedOwner, owned);
      }
      owned.add(disposer);
    }
    return disposer;
  }

  require(key) {
    const val = this.get(key);
    if (val === undefined) {
      throw new Error(
        `Required plugin service "${normalizeServiceKey(key)}" is not available`,
      );
    }
    return val;
  }

  has(key) {
    return this.records.has(normalizeServiceKey(key));
  }

  intercept(hookName, fn, order = 0, ownerPluginId) {
    const slot = als.getStore();
    const resolvedOwner =
      ownerPluginId ?? (slot ? slotKey(slot.pluginId, slot.generation) : undefined);
    if (this.records.has(hookName) && fn.length <= 1) {
      const prevRecord = this.records.get(hookName);
      const decoratedValue = fn(prevRecord.value);
      const nextRecord = {
        id: hookName,
        ownerPluginId: resolvedOwner ?? prevRecord.ownerPluginId,
        value: decoratedValue,
      };
      this.records.set(hookName, nextRecord);
      servicesMap.set(hookName, decoratedValue);
      this._notify(hookName);
      const disposer = () => {
        if (this.records.get(hookName) === nextRecord) {
          this.records.set(hookName, prevRecord);
          servicesMap.set(hookName, prevRecord.value);
          this._notify(hookName);
        }
        if (resolvedOwner) {
          this.pluginOwnedDisposers.get(resolvedOwner)?.delete(disposer);
        }
      };
      if (resolvedOwner) {
        let owned = this.pluginOwnedDisposers.get(resolvedOwner);
        if (!owned) {
          owned = new Set();
          this.pluginOwnedDisposers.set(resolvedOwner, owned);
        }
        owned.add(disposer);
      }
      return disposer;
    }
    let list = this.interceptors.get(hookName);
    if (!list) {
      list = [];
      this.interceptors.set(hookName, list);
    }
    const wrappedFn =
      fn.length <= 1
        ? async (payload, next) => {
            const transformed = await fn(payload);
            return await next(transformed);
          }
        : fn;
    const entry = { ownerPluginId: resolvedOwner, order, fn: wrappedFn };
    list.push(entry);
    list.sort((a, b) => a.order - b.order);
    const disposer = () => {
      const current = this.interceptors.get(hookName);
      if (!current) return;
      const idx = current.indexOf(entry);
      if (idx !== -1) current.splice(idx, 1);
      if (current.length === 0) this.interceptors.delete(hookName);
      if (resolvedOwner) {
        this.pluginOwnedDisposers.get(resolvedOwner)?.delete(disposer);
      }
    };
    if (resolvedOwner) {
      let owned = this.pluginOwnedDisposers.get(resolvedOwner);
      if (!owned) {
        owned = new Set();
        this.pluginOwnedDisposers.set(resolvedOwner, owned);
      }
      owned.add(disposer);
    }
    return disposer;
  }

  async runWaterfall(
    hookName,
    initialPayload,
    terminal = (payload) => payload,
    perHookTimeoutMs = 1500,
  ) {
    const chain = [...(this.interceptors.get(hookName) ?? [])];
    const dispatch = async (index, currentPayload) => {
      if (index >= chain.length) {
        return await terminal(currentPayload);
      }
      const current = chain[index];
      let nextCalled = false;
      const invokeHook = current.fn(currentPayload, async (nextPayload) => {
        nextCalled = true;
        return await dispatch(index + 1, nextPayload);
      });
      let timeoutHandle;
      const timeoutFallback = new Promise((resolve, reject) => {
        timeoutHandle = setTimeout(() => {
          if (!nextCalled) {
            dispatch(index + 1, currentPayload).then(resolve, reject);
          }
        }, perHookTimeoutMs);
      });
      try {
        return await Promise.race([invokeHook, timeoutFallback]);
      } catch {
        if (!nextCalled) {
          return await dispatch(index + 1, currentPayload);
        }
        throw new Error(`Waterfall hook "${hookName}" failed after next()`);
      } finally {
        if (timeoutHandle !== undefined) clearTimeout(timeoutHandle);
      }
    };
    return await dispatch(0, initialPayload);
  }

  onServiceChange(key, listener) {
    const id = normalizeServiceKey(key);
    let set = this.listeners.get(id);
    if (!set) {
      set = new Set();
      this.listeners.set(id, set);
    }
    set.add(listener);
    return () => {
      set.delete(listener);
      if (set.size === 0) this.listeners.delete(id);
    };
  }

  subscribe(listener) {
    this.globalListeners.add(listener);
    return () => {
      this.globalListeners.delete(listener);
    };
  }

  disposeByPlugin(pluginId, generation) {
    let removedCount = 0;
    const targetKey =
      generation !== undefined && generation !== null
        ? slotKey(pluginId, generation)
        : null;
    const matchesOwner = (owner) => {
      if (!owner) return false;
      if (targetKey !== null) {
        return owner === targetKey;
      }
      return (
        owner === pluginId ||
        (typeof owner === "string" && owner.startsWith(`${pluginId}#`))
      );
    };
    for (const [ownerKey, owned] of Array.from(this.pluginOwnedDisposers.entries())) {
      if (!matchesOwner(ownerKey)) continue;
      this.pluginOwnedDisposers.delete(ownerKey);
      for (const disposer of Array.from(owned)) {
        try {
          disposer();
        } catch {}
        removedCount += 1;
      }
    }
    for (const [hookName, entries] of this.interceptors.entries()) {
      const before = entries.length;
      const filtered = entries.filter((e) => !matchesOwner(e.ownerPluginId));
      removedCount += before - filtered.length;
      if (filtered.length === 0) this.interceptors.delete(hookName);
      else if (filtered.length !== before) this.interceptors.set(hookName, filtered);
    }
    const removedIds = [];
    for (const [id, record] of this.records.entries()) {
      if (matchesOwner(record.ownerPluginId)) {
        this.records.delete(id);
        servicesMap.delete(id);
        removedIds.push(id);
        removedCount += 1;
      }
    }
    for (const id of removedIds) {
      this._notify(id);
    }
    return removedCount;
  }

  disposePlugin(pluginId, generation) {
    return this.disposeByPlugin(pluginId, generation);
  }

  clear() {
    for (const disposers of this.pluginOwnedDisposers.values()) {
      for (const d of Array.from(disposers)) {
        try {
          d();
        } catch {}
      }
    }
    this.pluginOwnedDisposers.clear();
    this.interceptors.clear();
    const ids = Array.from(this.records.keys());
    this.records.clear();
    servicesMap.clear();
    for (const id of ids) this._notify(id);
  }

  _notify(id) {
    const set = this.listeners.get(id);
    if (set) {
      for (const l of Array.from(set)) {
        try {
          l();
        } catch {}
      }
    }
    for (const l of Array.from(this.globalListeners)) {
      try {
        l();
      } catch {}
    }
  }
}

const sharedServiceContainer = new SharedServiceContainer();
globalThis[Symbol.for("dimo.plugin-sdk.serviceContainer")] = sharedServiceContainer;
globalThis.__DIMO_SHARED_PLUGIN_HOST__ = {
  slots,
  services: servicesMap,
  serviceContainer: sharedServiceContainer,
};

function createScopedServices(pluginId) {
  return {
    provide(key, implementation) {
      return sharedServiceContainer.provide(key, implementation, pluginId);
    },
    get(key) {
      return sharedServiceContainer.get(key);
    },
    inject(keyOrDeps, effect) {
      if (Array.isArray(keyOrDeps)) {
        return sharedServiceContainer.inject(keyOrDeps, effect, pluginId);
      }
      return sharedServiceContainer.inject(keyOrDeps);
    },
    require(key) {
      return sharedServiceContainer.require(key);
    },
    has(key) {
      return sharedServiceContainer.has(key);
    },
    intercept(hookName, fn, order = 0) {
      return sharedServiceContainer.intercept(hookName, fn, order, pluginId);
    },
    runWaterfall(hookName, initialPayload, terminal, perHookTimeoutMs) {
      return sharedServiceContainer.runWaterfall(
        hookName,
        initialPayload,
        terminal,
        perHookTimeoutMs,
      );
    },
    subscribe(listener) {
      return sharedServiceContainer.subscribe(listener);
    },
  };
}

function slotKey(pluginId, generation) {
  return `${pluginId}#${generation}`;
}

function sendMux(payload) {
  realStdoutWrite(`${JSON.stringify({ __mux: 1, ...payload })}\n`);
}

Object.defineProperty(process, "stdin", {
  configurable: true,
  enumerable: true,
  get() {
    const slot = als.getStore();
    return slot ? slot.stdin : realStdin;
  },
});

process.cwd = function () {
  const slot = als.getStore();
  return slot && slot.cwd ? slot.cwd : realCwd();
};

const MAX_SLOT_LINE_BUFFER_CHARS = 1024 * 1024;

function appendBoundedSlotBuffer(slot, field, text, muxField) {
  let buf = slot[field] + text;
  let idx;
  while ((idx = buf.indexOf("\n")) !== -1) {
    const line = buf.slice(0, idx).replace(/\r$/, "");
    buf = buf.slice(idx + 1);
    if (line.length > 0) {
      sendMux({
        pluginId: slot.pluginId,
        generation: slot.generation,
        [muxField]: line,
      });
    }
  }
  if (buf.length > MAX_SLOT_LINE_BUFFER_CHARS) {
    const truncated = buf.slice(0, MAX_SLOT_LINE_BUFFER_CHARS).replace(/\r$/, "");
    buf = "";
    if (truncated.length > 0) {
      sendMux({
        pluginId: slot.pluginId,
        generation: slot.generation,
        [muxField]: `${truncated}...[truncated]`,
      });
    }
  }
  slot[field] = buf;
}

process.stdout.write = function (chunk, encoding, cb) {
  const slot = als.getStore();
  if (slot) {
    const text =
      typeof chunk === "string"
        ? chunk
        : Buffer.from(chunk).toString(
            typeof encoding === "string" ? encoding : "utf8",
          );
    appendBoundedSlotBuffer(slot, "stdoutBuffer", text, "line");
    if (typeof encoding === "function") encoding();
    else if (typeof cb === "function") cb();
    return true;
  }
  return realStdoutWrite(chunk, encoding, cb);
};

process.stderr.write = function (chunk, encoding, cb) {
  const slot = als.getStore();
  if (slot) {
    const text =
      typeof chunk === "string"
        ? chunk
        : Buffer.from(chunk).toString(
            typeof encoding === "string" ? encoding : "utf8",
          );
    appendBoundedSlotBuffer(slot, "stderrBuffer", text, "stderr");
    if (typeof encoding === "function") encoding();
    else if (typeof cb === "function") cb();
    return true;
  }
  return realStderrWrite(chunk, encoding, cb);
};

process.on("unhandledRejection", (reason) => {
  const slot = als.getStore();
  const text = reason instanceof Error ? reason.stack || reason.message : String(reason);
  if (slot) {
    sendMux({
      pluginId: slot.pluginId,
      generation: slot.generation,
      stderr: `UnhandledRejection: ${text}`,
    });
  } else {
    realStderrWrite(`UnhandledRejection: ${text}\n`);
  }
});

process.on("uncaughtException", (err) => {
  const slot = als.getStore();
  const text = err instanceof Error ? err.stack || err.message : String(err);
  if (slot) {
    sendMux({
      pluginId: slot.pluginId,
      generation: slot.generation,
      stderr: `UncaughtException: ${text}`,
    });
  } else {
    realStderrWrite(`UncaughtException: ${text}\n`);
  }
});

function waitForSlotReady(slot, importPromise) {
  return new Promise((resolve, reject) => {
    if (
      slot.stdin.listenerCount("data") > 0 ||
      slot.stdin.listenerCount("readable") > 0
    ) {
      setImmediate(() => resolve({ mode: "stdio" }));
      return;
    }
    const onNewListener = (event) => {
      if (event === "data" || event === "readable") {
        slot.stdin.removeListener("newListener", onNewListener);
        setImmediate(() => resolve({ mode: "stdio" }));
      }
    };
    slot.stdin.on("newListener", onNewListener);
    importPromise.then(
      (mod) => {
        slot.stdin.removeListener("newListener", onNewListener);
        resolve({ mode: "module", mod });
      },
      (err) => {
        slot.stdin.removeListener("newListener", onNewListener);
        reject(err);
      },
    );
  });
}

function createVolatileValue(initialValue, onDispose) {
  let current = initialValue;
  const listeners = new Set();
  const derivedChildren = new Set();
  const volatile = {
    get() {
      return current;
    },
    get value() {
      return current;
    },
    select(selector) {
      let derived;
      const forward = (next) => {
        derived.set(selector(next));
      };
      derived = createVolatileValue(selector(current), () => {
        listeners.delete(forward);
        derivedChildren.delete(derived);
      });
      listeners.add(forward);
      derivedChildren.add(derived);
      return derived;
    },
    subscribe(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    set(next) {
      if (JSON.stringify(current) === JSON.stringify(next)) {
        return false;
      }
      const prev = current;
      current = next;
      for (const listener of [...listeners]) {
        try {
          listener(next, prev);
        } catch {}
      }
      return true;
    },
    clearListeners() {
      for (const child of [...derivedChildren]) {
        child.clearListeners();
      }
      derivedChildren.clear();
      listeners.clear();
      if (typeof onDispose === "function") {
        onDispose();
      }
    },
    dispose() {
      this.clearListeners();
    },
  };
  return volatile;
}

function attachExportedWorkerLoop(slot, mod) {
  if (
    slot.stdin.listenerCount("data") > 0 ||
    slot.stdin.listenerCount("readable") > 0
  ) {
    return;
  }
  const def = mod?.default ?? mod?.worker ?? mod;
  const rl = createInterface({ input: process.stdin, crlfDelay: Infinity });
  const handlers = new Map();
  const disposables = [];
  const controller = new AbortController();
  const scopedServices = createScopedServices(slotKey(slot.pluginId, slot.generation));
  const volatileConfig = createVolatileValue({});
  let workerDisposed = false;
  let hostPending = new Map();
  let hostSeq = 0;
  let workerEnv = null;
  let maxFrameBytes = 32 * 1024 * 1024;
  let maxLogicalBytes = 64 * 1024 * 1024;
  const chunkStreams = new Map();

  const runDisposeSequence = async () => {
    if (workerDisposed) return;
    workerDisposed = true;
    controller.abort();
    volatileConfig.clearListeners();
    for (const pending of hostPending.values()) {
      try {
        if (pending.timer) clearTimeout(pending.timer);
        pending.reject(new Error("Plugin worker disposed"));
      } catch {}
    }
    hostPending.clear();
    chunkStreams.clear();
    for (const d of [...disposables].reverse()) {
      try {
        if (typeof d === "function") await d();
        else if (typeof d?.dispose === "function") await d.dispose();
      } catch {}
    }
    disposables.length = 0;
    handlers.clear();
    sharedServiceContainer.disposeByPlugin(slot.pluginId, slot.generation);
  };
  slot.disposeWorker = runDisposeSequence;

  const send = (obj) => {
    const raw = JSON.stringify(obj);
    const byteLen = Buffer.byteLength(raw, "utf8");
    if (byteLen > maxLogicalBytes) {
      process.stdout.write(`${JSON.stringify({ id: obj.id ?? "unknown", ok: false, error: { code: "message_too_large", message: "Logical message exceeded limit" } })}\n`);
      return;
    }
    const maxChunkData = Math.max(64, maxFrameBytes - 256);
    if (byteLen <= maxFrameBytes) {
      process.stdout.write(`${raw}\n`);
      return;
    }
    const streamId = String(obj.id ?? `stream:${++hostSeq}`);
    const parts = [];
    for (let offset = 0; offset < raw.length; offset += maxChunkData) {
      parts.push(raw.slice(offset, offset + maxChunkData));
    }
    for (let index = 0; index < parts.length; index += 1) {
      process.stdout.write(`${JSON.stringify({
        id: `chunk:${streamId}:${index}`,
        method: "frame.chunk",
        params: { streamId, index, count: parts.length, data: parts[index] },
      })}\n`);
    }
  };

  const host = {
    call(capability, operation, input = null) {
      const id = `host:${++hostSeq}`;
      const requestedSecs =
        input && typeof input === "object" && !Array.isArray(input) && typeof input.timeoutSecs === "number" && Number.isFinite(input.timeoutSecs)
          ? Math.min(220, Math.max(1, Math.ceil(input.timeoutSecs)))
          : 0;
      const callTimeoutMs =
        requestedSecs > 0
          ? Math.max(30000, (requestedSecs + 15) * 1000)
          : capability === "ui" && operation === "confirm"
            ? 195000
            : 30000;
      return new Promise((resolve, reject) => {
        const timer = setTimeout(() => {
          const pending = hostPending.get(id);
          if (!pending) return;
          hostPending.delete(id);
          pending.reject(new Error("Host call timed out"));
        }, callTimeoutMs);
        hostPending.set(id, {
          timer,
          resolve: (value) => {
            clearTimeout(timer);
            resolve(value);
          },
          reject: (err) => {
            clearTimeout(timer);
            reject(err);
          },
        });
        send({
          id,
          method: "host.call",
          params: { capability, operation, input },
        });
      });
    },
  };

  const log = {
    debug: (m, f) => process.stderr.write(`${JSON.stringify({ level: "debug", message: m, fields: f ?? null })}\n`),
    info: (m, f) => process.stderr.write(`${JSON.stringify({ level: "info", message: m, fields: f ?? null })}\n`),
    warn: (m, f) => process.stderr.write(`${JSON.stringify({ level: "warn", message: m, fields: f ?? null })}\n`),
    error: (m, f) => process.stderr.write(`${JSON.stringify({ level: "error", message: m, fields: f ?? null })}\n`),
  };

  (async () => {
    for await (const line of rl) {
      if (!line.trim()) continue;
      if (Buffer.byteLength(line, "utf8") > maxFrameBytes) {
        send({ id: "unknown", ok: false, error: { code: "worker_frame_too_large", message: "Protocol frame exceeded limit" } });
        continue;
      }
      let msg;
      try {
        msg = JSON.parse(line);
      } catch {
        send({ id: "unknown", ok: false, error: { code: "protocol_invalid", message: "Invalid JSON" } });
        continue;
      }
      if (msg?.method === "frame.chunk") {
        const p = msg.params ?? {};
        const entry = chunkStreams.get(p.streamId) ?? { count: p.count, parts: [] };
        if (entry.count !== p.count || p.index !== entry.parts.length) {
          chunkStreams.delete(p.streamId);
          send({ id: "unknown", ok: false, error: { code: "worker_frame_chunk_invalid", message: "Invalid frame.chunk sequence" } });
          continue;
        }
        entry.parts.push(String(p.data ?? ""));
        if (entry.parts.length < entry.count) {
          chunkStreams.set(p.streamId, entry);
          continue;
        }
        chunkStreams.delete(p.streamId);
        try {
          msg = JSON.parse(entry.parts.join(""));
        } catch {
          send({ id: "unknown", ok: false, error: { code: "protocol_invalid", message: "Invalid reassembled JSON" } });
          continue;
        }
      }
      if ("ok" in msg && hostPending.has(msg.id)) {
        const pending = hostPending.get(msg.id);
        hostPending.delete(msg.id);
        if (msg.ok) pending.resolve(msg.result);
        else pending.reject(Object.assign(new Error(msg.error?.message ?? "Host call failed"), { code: msg.error?.code ?? "host_failed" }));
        continue;
      }
      try {
        if (msg.method === "initialize") {
          const advertised = msg.params?.limits;
          if (typeof advertised?.maxFrameBytes === "number" && advertised.maxFrameBytes > 0) {
            maxFrameBytes = advertised.maxFrameBytes;
          }
          if (typeof advertised?.maxLogicalMessageBytes === "number" && advertised.maxLogicalMessageBytes > 0) {
            maxLogicalBytes = advertised.maxLogicalMessageBytes;
          }
          send({
            id: msg.id,
            ok: true,
            result: {
              protocolVersion: "1.1",
              sdkVersion: "1.0.0",
              registrations: [],
              requestedFeatures: [],
            },
          });
        } else if (msg.method === "activate") {
          const initialCfg =
            msg.params?.config && typeof msg.params.config === "object" && !Array.isArray(msg.params.config)
              ? msg.params.config
              : {};
          volatileConfig.set(initialCfg);
          workerEnv = {
            context: msg.params,
            config: volatileConfig,
            host,
            services: scopedServices,
            log,
            signal: controller.signal,
          };
          const registrar = {
            handle(id, fn) {
              handlers.set(id, fn);
            },
            onDispose(d) {
              disposables.push(d);
            },
            onConfigUpdate(listener) {
              return volatileConfig.subscribe(listener);
            },
          };
          Promise.resolve()
            .then(async () => {
              if (typeof def?.setup === "function") {
                const ret = await def.setup(registrar, workerEnv);
                if (ret) disposables.push(ret);
              } else if (def?.handlers && typeof def.handlers === "object") {
                for (const [id, fn] of Object.entries(def.handlers)) {
                  if (typeof fn === "function") handlers.set(id, fn);
                }
              }
              send({
                id: msg.id,
                ok: true,
                result: { handlers: [...handlers.keys()].sort() },
              });
            })
            .catch((err) => {
              const code = err?.code || "worker_failed";
              const message = err instanceof Error ? err.message : String(err);
              send({ id: msg.id, ok: false, error: { code, message } });
            });
        } else if (msg.method === "config.volatile-update") {
          const nextCfg =
            msg.params?.config && typeof msg.params.config === "object" && !Array.isArray(msg.params.config)
              ? msg.params.config
              : {};
          const updated = volatileConfig.set(nextCfg);
          if (workerEnv && workerEnv.context && typeof workerEnv.context === "object") {
            workerEnv.context.config = nextCfg;
          }
          send({
            id: msg.id,
            ok: true,
            result: { updated },
          });
        } else if (msg.method === "invoke") {
          const fn = handlers.get(msg.params?.handler);
          if (!fn) {
            send({
              id: msg.id,
              ok: false,
              error: { code: "handler_not_found", message: `Handler ${msg.params?.handler} not registered` },
            });
            continue;
          }
          Promise.resolve(fn(msg.params?.input, workerEnv))
            .then((result) => send({ id: msg.id, ok: true, result: result ?? null }))
            .catch((err) => {
              const code = err?.code || "worker_failed";
              const message = err instanceof Error ? err.message : String(err);
              send({ id: msg.id, ok: false, error: { code, message } });
            });
        } else if (msg.method === "dispose" || msg.method === "plugin.unload") {
          Promise.resolve()
            .then(() => runDisposeSequence())
            .then(() => send({ id: msg.id, ok: true, result: null }))
            .catch((err) => {
              const code = err?.code || "worker_failed";
              const message = err instanceof Error ? err.message : String(err);
              send({ id: msg.id, ok: false, error: { code, message } });
            });
        } else if (msg.method === "ping") {
          send({ id: msg.id, ok: true, result: { apiVersion: "1.0" } });
        }
      } catch (err) {
        const code = err?.code || "worker_failed";
        const message = err instanceof Error ? err.message : String(err);
        send({ id: msg.id, ok: false, error: { code, message } });
      }
    }
  })().catch(() => {});
}

let mountCounter = 0;
let shutdownScheduled = false;
let exitFailsafe = null;
function scheduleExit() {
  if (shutdownScheduled) return;
  shutdownScheduled = true;
  exitFailsafe = setTimeout(() => process.exit(0), 1500);
  if (typeof exitFailsafe.unref === "function") {
    exitFailsafe.unref();
  }
}
realStdin.on("end", scheduleExit);
realStdin.on("close", scheduleExit);

const hostInput = createInterface({ input: realStdin, crlfDelay: Infinity });
hostInput.on("close", scheduleExit);
for await (const rawLine of hostInput) {
  if (!rawLine.trim()) continue;
  let msg;
  try {
    msg = JSON.parse(rawLine);
  } catch {
    continue;
  }
  if (!msg || msg.__mux !== 1) continue;

  if (msg.action === "mount") {
    const key = slotKey(msg.pluginId, msg.generation);
    const existing = slots.get(key);
    if (existing) {
      existing.disposed = true;
      try {
        await existing.disposeWorker?.();
      } catch {}
      sharedServiceContainer.disposeByPlugin(existing.pluginId, existing.generation);
      try {
        existing.stdin.end();
      } catch {}
      slots.delete(key);
    }
    const slot = {
      pluginId: msg.pluginId,
      generation: msg.generation,
      cwd: msg.cwd,
      entrypoint: msg.entrypoint,
      stdin: new PassThrough(),
      stdoutBuffer: "",
      stderrBuffer: "",
      disposed: false,
      disposeWorker: null,
    };
    slots.set(key, slot);
    try {
      const entryUrl = `${pathToFileURL(msg.entrypoint).href}?dimoGen=${msg.generation}&m=${++mountCounter}`;
      const importPromise = als.run(slot, () => import(entryUrl));
      importPromise.catch((err) => {
        const text = err instanceof Error ? err.stack || err.message : String(err);
        sendMux({
          pluginId: slot.pluginId,
          generation: slot.generation,
          stderr: text,
        });
      });
      const ready = await waitForSlotReady(slot, importPromise);
      if (ready.mode === "module") {
        als.run(slot, () => attachExportedWorkerLoop(slot, ready.mod));
        await new Promise((r) => setImmediate(r));
      }
      sendMux({
        pluginId: slot.pluginId,
        generation: slot.generation,
        control: "mounted",
        ok: true,
      });
    } catch (err) {
      slots.delete(key);
      sharedServiceContainer.disposeByPlugin(msg.pluginId, msg.generation);
      const text = err instanceof Error ? err.message : String(err);
      sendMux({
        pluginId: msg.pluginId,
        generation: msg.generation,
        control: "mounted",
        ok: false,
        error: text,
      });
    }
    continue;
  }

  if (
    msg.action === "unmount" ||
    msg.action === "plugin.unload" ||
    msg.method === "plugin.unload"
  ) {
    const key = slotKey(msg.pluginId, msg.generation);
    const slot = slots.get(key);
    if (slot) {
      try {
        await slot.disposeWorker?.();
      } catch {}
      sharedServiceContainer.disposeByPlugin(slot.pluginId, slot.generation);
      slot.stdoutBuffer = "";
      if (slot.stderrBuffer.trim().length > 0) {
        sendMux({
          pluginId: slot.pluginId,
          generation: slot.generation,
          stderr: slot.stderrBuffer.replace(/\r$/, ""),
        });
      }
      slot.stderrBuffer = "";
      slot.disposed = true;
      try {
        slot.stdin.end();
      } catch {}
      slots.delete(key);
    } else if (msg.pluginId) {
      sharedServiceContainer.disposeByPlugin(msg.pluginId, msg.generation);
    }
    sendMux({
      pluginId: msg.pluginId,
      generation: msg.generation,
      control: "unmounted",
      ok: true,
    });
    continue;
  }

  if (typeof msg.line === "string") {
    const key = slotKey(msg.pluginId, msg.generation);
    const slot = slots.get(key);
    if (slot && !slot.disposed) {
      als.run(slot, () => {
        slot.stdin.write(`${msg.line}\n`);
      });
    }
  }
}

scheduleExit();
try {
  for (const [key, slot] of [...slots.entries()]) {
    slots.delete(key);
    slot.disposed = true;
    try {
      await slot.disposeWorker?.();
    } catch {}
    try {
      sharedServiceContainer.disposeByPlugin(slot.pluginId, slot.generation);
    } catch {}
    try {
      slot.stdin.end();
    } catch {}
  }
} finally {
  if (exitFailsafe) clearTimeout(exitFailsafe);
  process.exit(0);
}
"#;
