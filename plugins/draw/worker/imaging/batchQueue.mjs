const MIN_CONCURRENCY = 1;
const MAX_CONCURRENCY = 8;
const DEFAULT_CONCURRENCY = 3;
const DEFAULT_MAX_RETRIES = 3;
const DEFAULT_BASE_DELAY_MS = 500;
const DEFAULT_MAX_DELAY_MS = 8000;

const RETRYABLE_HTTP_STATUS = new Set([429, 503]);
const RETRYABLE_ERROR_CODES = new Set([
  'ETIMEDOUT',
  'ECONNRESET',
  'ECONNREFUSED',
  'EAI_AGAIN',
  'ENETUNREACH',
  'UND_ERR_CONNECT_TIMEOUT',
  'UND_ERR_HEADERS_TIMEOUT',
]);

/**
 * Clamp concurrency strictly to `[1, 8]`.
 *
 * @param {number | undefined} value
 * @returns {number}
 */
export function clampConcurrency(value) {
  const n = Number(value);
  if (!Number.isFinite(n)) return DEFAULT_CONCURRENCY;
  return Math.min(MAX_CONCURRENCY, Math.max(MIN_CONCURRENCY, Math.floor(n)));
}

/**
 * Create a standardized AbortError.
 *
 * @param {unknown} [reason]
 * @returns {Error}
 */
function createAbortError(reason) {
  const message =
    reason instanceof Error
      ? reason.message
      : typeof reason === 'string' && reason
        ? reason
        : 'Batch task aborted';
  const err = new Error(message);
  err.name = 'AbortError';
  err.code = 'ABORTED';
  return err;
}

/**
 * Check whether an error represents an abort/cancellation.
 *
 * @param {unknown} err
 * @returns {boolean}
 */
function isAbortError(err) {
  if (!err || typeof err !== 'object') return false;
  return err.name === 'AbortError' || err.code === 'ABORTED' || err.code === 'ABORT_ERR';
}

/**
 * Determine whether an error is retryable (HTTP 429/503, explicit `retryable: true`,
 * or transient transport errors). Never retries AbortError or explicit `retryable: false`.
 *
 * @param {unknown} err
 * @returns {boolean}
 */
export function isRetryableBatchError(err) {
  if (!err || isAbortError(err)) return false;
  if (typeof err === 'object') {
    if (err.retryable === false) return false;
    if (err.retryable === true) return true;

    const status = Number(err.status ?? err.statusCode ?? err.httpStatus);
    if (RETRYABLE_HTTP_STATUS.has(status)) return true;

    if (typeof err.code === 'string' && RETRYABLE_ERROR_CODES.has(err.code)) {
      return true;
    }

    if (typeof err.message === 'string') {
      if (/\b(429|503)\b/.test(err.message)) return true;
    }
  }
  return false;
}

/**
 * Abort-aware sleep without timer or event-listener leaks.
 *
 * @param {number} delayMs
 * @param {AbortSignal | undefined} signal
 * @returns {Promise<void>}
 */
function sleepWithAbort(delayMs, signal) {
  if (signal?.aborted) {
    return Promise.reject(createAbortError(signal.reason));
  }
  if (delayMs <= 0) return Promise.resolve();

  return new Promise((resolve, reject) => {
    const onAbort = () => {
      clearTimeout(timer);
      reject(createAbortError(signal.reason));
    };

    const timer = setTimeout(() => {
      if (signal) {
        signal.removeEventListener('abort', onAbort);
      }
      resolve();
    }, delayMs);

    if (signal) {
      signal.addEventListener('abort', onAbort, { once: true });
    }
  });
}

/**
 * Compute bounded exponential backoff delay with slight jitter.
 *
 * @param {number} attempt 1-based failed attempt number
 * @param {number} baseDelayMs
 * @param {number} maxDelayMs
 * @param {unknown} err
 * @returns {number}
 */
function computeBackoffMs(attempt, baseDelayMs, maxDelayMs, err) {
  const retryAfterMs =
    err && typeof err === 'object' && Number.isFinite(Number(err.retryAfterMs))
      ? Number(err.retryAfterMs)
      : null;
  if (retryAfterMs !== null && retryAfterMs >= 0) {
    return Math.min(maxDelayMs, retryAfterMs);
  }
  const exp = baseDelayMs * 2 ** Math.max(0, attempt - 1);
  const capped = Math.min(maxDelayMs, exp);
  const jitter = Math.floor(Math.random() * Math.min(100, Math.max(1, Math.floor(capped * 0.2))));
  return Math.min(maxDelayMs, capped + jitter);
}

/**
 * Execute a batch of items with bounded concurrency (`1..8`), non-fail-fast partial
 * success semantics, AbortSignal cancellation, exponential backoff retry for `429/503`,
 * and per-item lifecycle progress callbacks (`queued` -> `running` -> `done | error`).
 *
 * @template TItem, TResult
 * @param {{
 *   items: readonly TItem[],
 *   concurrency?: number,
 *   signal?: AbortSignal,
 *   executeItem: (item: TItem, ctx: { index: number, attempt: number, signal?: AbortSignal }) => Promise<TResult>,
 *   onItemUpdate?: (update: {
 *     index: number,
 *     item: TItem,
 *     status: 'queued' | 'running' | 'done' | 'error',
 *     attempt: number,
 *     result?: TResult,
 *     error?: unknown,
 *     errorMessage?: string,
 *     retryable?: boolean,
 *     aborted?: boolean,
 *     durationMs?: number,
 *   }) => void,
 *   maxRetries?: number,
 *   baseDelayMs?: number,
 *   maxDelayMs?: number,
 *   isRetryableError?: (err: unknown) => boolean,
 * }} options
 */
export async function runBoundedBatch(options) {
  if (!options || typeof options !== 'object') {
    throw new TypeError('runBoundedBatch expects an options object');
  }

  const items = Array.isArray(options.items) ? options.items : [];
  if (typeof options.executeItem !== 'function') {
    throw new TypeError('runBoundedBatch requires an executeItem function');
  }

  const effectiveConcurrency = clampConcurrency(options.concurrency);
  const signal = options.signal;
  const maxRetries =
    Number.isInteger(options.maxRetries) && options.maxRetries >= 0
      ? options.maxRetries
      : DEFAULT_MAX_RETRIES;
  const baseDelayMs =
    Number.isFinite(Number(options.baseDelayMs)) && Number(options.baseDelayMs) >= 0
      ? Number(options.baseDelayMs)
      : DEFAULT_BASE_DELAY_MS;
  const maxDelayMs =
    Number.isFinite(Number(options.maxDelayMs)) && Number(options.maxDelayMs) >= baseDelayMs
      ? Number(options.maxDelayMs)
      : Math.max(baseDelayMs, DEFAULT_MAX_DELAY_MS);
  const retryCheck =
    typeof options.isRetryableError === 'function'
      ? options.isRetryableError
      : isRetryableBatchError;

  const notify = (payload) => {
    if (typeof options.onItemUpdate !== 'function') return;
    try {
      options.onItemUpdate(payload);
    } catch {
      // Observer errors must never abort or poison the batch queue.
    }
  };

  if (items.length === 0) {
    return {
      status: 'completed',
      total: 0,
      completed: 0,
      failed: 0,
      aborted: Boolean(signal?.aborted),
      concurrency: effectiveConcurrency,
      results: [],
    };
  }

  // Emit initial queued state for every item
  for (let i = 0; i < items.length; i += 1) {
    notify({
      index: i,
      item: items[i],
      status: 'queued',
      attempt: 0,
    });
  }

  const results = new Array(items.length);
  let nextIndex = 0;

  async function processSingleItem(index) {
    const item = items[index];
    const startedAt = Date.now();

    if (signal?.aborted) {
      const abortErr = createAbortError(signal.reason);
      const entry = {
        index,
        status: 'error',
        attempt: 0,
        error: abortErr,
        errorMessage: abortErr.message,
        aborted: true,
        durationMs: 0,
      };
      results[index] = entry;
      notify({
        index,
        item,
        status: 'error',
        attempt: 0,
        error: abortErr,
        errorMessage: abortErr.message,
        retryable: false,
        aborted: true,
        durationMs: 0,
      });
      return;
    }

    let attempt = 0;
    while (true) {
      attempt += 1;
      notify({
        index,
        item,
        status: 'running',
        attempt,
      });

      try {
        const result = await options.executeItem(item, { index, attempt, signal });
        const durationMs = Date.now() - startedAt;
        const entry = {
          index,
          status: 'done',
          attempt,
          result,
          durationMs,
        };
        results[index] = entry;
        notify({
          index,
          item,
          status: 'done',
          attempt,
          result,
          durationMs,
        });
        return;
      } catch (err) {
        const aborted = Boolean(signal?.aborted) || isAbortError(err);
        const retryable = !aborted && retryCheck(err);

        if (retryable && attempt <= maxRetries) {
          const delayMs = computeBackoffMs(attempt, baseDelayMs, maxDelayMs, err);
          try {
            await sleepWithAbort(delayMs, signal);
            continue;
          } catch (abortErr) {
            const durationMs = Date.now() - startedAt;
            const entry = {
              index,
              status: 'error',
              attempt,
              error: abortErr,
              errorMessage: abortErr instanceof Error ? abortErr.message : String(abortErr),
              aborted: true,
              durationMs,
            };
            results[index] = entry;
            notify({
              index,
              item,
              status: 'error',
              attempt,
              error: abortErr,
              errorMessage: entry.errorMessage,
              retryable: false,
              aborted: true,
              durationMs,
            });
            return;
          }
        }

        const durationMs = Date.now() - startedAt;
        const errorMessage = err instanceof Error ? err.message : String(err);
        const entry = {
          index,
          status: 'error',
          attempt,
          error: err,
          errorMessage,
          aborted,
          durationMs,
        };
        results[index] = entry;
        notify({
          index,
          item,
          status: 'error',
          attempt,
          error: err,
          errorMessage,
          retryable,
          aborted,
          durationMs,
        });
        return;
      }
    }
  }

  async function workerLoop() {
    while (true) {
      const current = nextIndex;
      if (current >= items.length) return;
      nextIndex += 1;
      await processSingleItem(current);
    }
  }

  const workerCount = Math.min(effectiveConcurrency, items.length);
  await Promise.all(Array.from({ length: workerCount }, () => workerLoop()));

  let completed = 0;
  let failed = 0;
  for (const r of results) {
    if (r && r.status === 'done') completed += 1;
    else failed += 1;
  }

  const status =
    failed === 0 ? 'completed' : completed === 0 ? 'failed' : 'partial_failed';

  return {
    status,
    total: items.length,
    completed,
    failed,
    aborted: Boolean(signal?.aborted),
    concurrency: effectiveConcurrency,
    results,
  };
}
