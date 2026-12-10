import {
  configuredBackendTransport,
  type BackendTransport,
} from '@/lib/backendTransport';
import { hasAnyDesktopRuntime } from '@/lib/desktopShell';

export interface DbHealthReport {
  pageCount: number;
  freelistCount: number;
  fragmentationRatio: number;
  tableSizes: Record<string, number>;
  walSizeBytes: number;
  totalDbSizeBytes: number;
  conversationCount: number;
  eventCount: number;
  timelineRowCount: number;
  foldedEventCount: number;
}

export interface DbOptimizeReport {
  walSizeBefore: number;
  walSizeAfter: number;
  bytesReclaimed: number;
}

export interface EventFoldReport {
  conversationsScanned: number;
  eventsBefore: number;
  eventsAfter: number;
  bytesReclaimed: number;
  foldOperations: number;
}

export interface CheckpointCompactionReport {
  rowsScanned: number;
  rowsCompacted: number;
  bytesReclaimedEstimate: number;
  duplicateEventsPruned: number;
  diagnosticsTrimmed: number;
  skippedReasons: Record<string, number>;
}

export interface DatabaseMaintenanceStats {
  dbSizeBytes: number;
  walSizeBytes: number;
  shmSizeBytes: number;
  totalSizeBytes: number;
  pageCount: number;
  pageSize: number;
  freelistCount: number;
  freelistBytes: number;
  autoVacuumMode: string;
  availableDiskBytes: number | null;
  requiredDiskBytes: number;
  canCompact: boolean;
  legacyInlineCheckpointRows: number;
}

export interface DatabaseCompactResult {
  beforeDbSizeBytes: number;
  beforeWalSizeBytes: number;
  beforeShmSizeBytes: number;
  beforeTotalSizeBytes: number;
  afterDbSizeBytes: number;
  afterWalSizeBytes: number;
  afterShmSizeBytes: number;
  afterTotalSizeBytes: number;
  bytesReclaimed: number;
  autoVacuumMode: string;
  compaction: CheckpointCompactionReport;
  durationMs: number;
}

export interface DbHealthApi {
  getHealthReport(): Promise<DbHealthReport>;
  optimizeDatabase(): Promise<DbOptimizeReport>;
  triggerEventFolding(): Promise<EventFoldReport>;
  getMaintenanceStats?(): Promise<DatabaseMaintenanceStats>;
  compactDatabase?(): Promise<DatabaseCompactResult>;
}

export function formatStorageBytes(bytes: number): string {
  const safe = Number.isFinite(bytes) ? Math.max(0, bytes) : 0;
  if (safe < 1024) {
    return `${Math.round(safe)} B`;
  }
  const kb = safe / 1024;
  if (kb < 1024) {
    return `${kb.toFixed(1)} KB`;
  }
  const mb = kb / 1024;
  if (mb < 1024) {
    return `${mb.toFixed(1)} MB`;
  }
  const gb = mb / 1024;
  return `${gb.toFixed(2)} GB`;
}

function toSafeNumber(value: unknown, fallback = 0): number {
  const n = Number(value);
  return Number.isFinite(n) ? n : fallback;
}

export function normalizeDbHealthReport(raw: unknown): DbHealthReport {
  const rec = (raw && typeof raw === 'object' ? raw : {}) as Record<
    string,
    unknown
  >;
  const rawTables = (rec.tableSizes ?? rec.table_sizes ?? {}) as Record<
    string,
    unknown
  >;
  const tableSizes: Record<string, number> = {};
  if (rawTables && typeof rawTables === 'object') {
    for (const [table, count] of Object.entries(rawTables)) {
      tableSizes[table] = toSafeNumber(count, 0);
    }
  }
  const pageCount = toSafeNumber(rec.pageCount ?? rec.page_count, 0);
  const freelistCount = toSafeNumber(
    rec.freelistCount ?? rec.freelist_count,
    0
  );
  const rawFrag = rec.fragmentationRatio ?? rec.fragmentation_ratio;
  const fragmentationRatio =
    rawFrag !== undefined
      ? toSafeNumber(rawFrag, 0)
      : pageCount > 0
        ? freelistCount / pageCount
        : 0;

  return {
    pageCount,
    freelistCount,
    fragmentationRatio,
    tableSizes,
    walSizeBytes: toSafeNumber(rec.walSizeBytes ?? rec.wal_size_bytes, 0),
    totalDbSizeBytes: toSafeNumber(
      rec.totalDbSizeBytes ?? rec.total_db_size_bytes,
      0
    ),
    conversationCount: toSafeNumber(
      rec.conversationCount ?? rec.conversation_count,
      0
    ),
    eventCount: toSafeNumber(rec.eventCount ?? rec.event_count, 0),
    timelineRowCount: toSafeNumber(
      rec.timelineRowCount ?? rec.timeline_row_count,
      0
    ),
    foldedEventCount: toSafeNumber(
      rec.foldedEventCount ?? rec.folded_event_count,
      0
    ),
  };
}

export function normalizeDbOptimizeReport(raw: unknown): DbOptimizeReport {
  const rec = (raw && typeof raw === 'object' ? raw : {}) as Record<
    string,
    unknown
  >;
  const walSizeBefore = toSafeNumber(
    rec.walSizeBefore ?? rec.wal_size_before,
    0
  );
  const walSizeAfter = toSafeNumber(rec.walSizeAfter ?? rec.wal_size_after, 0);
  const bytesReclaimed = toSafeNumber(
    rec.bytesReclaimed ?? rec.bytes_reclaimed,
    Math.max(0, walSizeBefore - walSizeAfter)
  );
  return {
    walSizeBefore,
    walSizeAfter,
    bytesReclaimed,
  };
}

export function normalizeEventFoldReport(raw: unknown): EventFoldReport {
  if (Array.isArray(raw)) {
    return raw.reduce<EventFoldReport>(
      (acc, item) => {
        const part = normalizeEventFoldReport(item);
        return {
          conversationsScanned:
            acc.conversationsScanned + part.conversationsScanned,
          eventsBefore: acc.eventsBefore + part.eventsBefore,
          eventsAfter: acc.eventsAfter + part.eventsAfter,
          bytesReclaimed: acc.bytesReclaimed + part.bytesReclaimed,
          foldOperations: acc.foldOperations + part.foldOperations,
        };
      },
      {
        conversationsScanned: 0,
        eventsBefore: 0,
        eventsAfter: 0,
        bytesReclaimed: 0,
        foldOperations: 0,
      }
    );
  }

  const rec = (raw && typeof raw === 'object' ? raw : {}) as Record<
    string,
    unknown
  >;
  return {
    conversationsScanned: toSafeNumber(
      rec.conversationsScanned ?? rec.conversations_scanned,
      0
    ),
    eventsBefore: toSafeNumber(rec.eventsBefore ?? rec.events_before, 0),
    eventsAfter: toSafeNumber(rec.eventsAfter ?? rec.events_after, 0),
    bytesReclaimed: toSafeNumber(rec.bytesReclaimed ?? rec.bytes_reclaimed, 0),
    foldOperations: toSafeNumber(rec.foldOperations ?? rec.fold_operations, 0),
  };
}

export function normalizeDatabaseMaintenanceStats(
  raw: unknown
): DatabaseMaintenanceStats {
  const rec = (raw && typeof raw === 'object' ? raw : {}) as Record<
    string,
    unknown
  >;
  const dbSizeBytes = toSafeNumber(rec.dbSizeBytes ?? rec.db_size_bytes, 0);
  const walSizeBytes = toSafeNumber(rec.walSizeBytes ?? rec.wal_size_bytes, 0);
  const shmSizeBytes = toSafeNumber(rec.shmSizeBytes ?? rec.shm_size_bytes, 0);
  const totalSizeBytes = toSafeNumber(
    rec.totalSizeBytes ?? rec.total_size_bytes,
    dbSizeBytes + walSizeBytes + shmSizeBytes
  );
  const rawAvail = rec.availableDiskBytes ?? rec.available_disk_bytes;
  const availableDiskBytes =
    rawAvail === null || rawAvail === undefined ? null : toSafeNumber(rawAvail);
  const requiredDiskBytes = toSafeNumber(
    rec.requiredDiskBytes ?? rec.required_disk_bytes,
    dbSizeBytes * 2
  );
  const canCompact =
    typeof rec.canCompact === 'boolean'
      ? rec.canCompact
      : typeof rec.can_compact === 'boolean'
        ? rec.can_compact
        : availableDiskBytes !== null && availableDiskBytes > requiredDiskBytes;

  return {
    dbSizeBytes,
    walSizeBytes,
    shmSizeBytes,
    totalSizeBytes,
    pageCount: toSafeNumber(rec.pageCount ?? rec.page_count, 0),
    pageSize: toSafeNumber(rec.pageSize ?? rec.page_size, 4096),
    freelistCount: toSafeNumber(rec.freelistCount ?? rec.freelist_count, 0),
    freelistBytes: toSafeNumber(rec.freelistBytes ?? rec.freelist_bytes, 0),
    autoVacuumMode: String(
      rec.autoVacuumMode ?? rec.auto_vacuum_mode ?? 'NONE'
    ),
    availableDiskBytes,
    requiredDiskBytes,
    canCompact,
    legacyInlineCheckpointRows: toSafeNumber(
      rec.legacyInlineCheckpointRows ?? rec.legacy_inline_checkpoint_rows,
      0
    ),
  };
}

export function normalizeDatabaseCompactResult(
  raw: unknown
): DatabaseCompactResult {
  const rec = (raw && typeof raw === 'object' ? raw : {}) as Record<
    string,
    unknown
  >;
  const rawComp = (rec.compaction ?? {}) as Record<string, unknown>;
  const rawSkipped = (rawComp.skippedReasons ??
    rawComp.skipped_reasons ??
    {}) as Record<string, unknown>;
  const skippedReasons: Record<string, number> = {};
  for (const [k, v] of Object.entries(rawSkipped)) {
    skippedReasons[k] = toSafeNumber(v, 0);
  }
  const beforeTotalSizeBytes = toSafeNumber(
    rec.beforeTotalSizeBytes ?? rec.before_total_size_bytes,
    0
  );
  const afterTotalSizeBytes = toSafeNumber(
    rec.afterTotalSizeBytes ?? rec.after_total_size_bytes,
    0
  );
  return {
    beforeDbSizeBytes: toSafeNumber(
      rec.beforeDbSizeBytes ?? rec.before_db_size_bytes,
      0
    ),
    beforeWalSizeBytes: toSafeNumber(
      rec.beforeWalSizeBytes ?? rec.before_wal_size_bytes,
      0
    ),
    beforeShmSizeBytes: toSafeNumber(
      rec.beforeShmSizeBytes ?? rec.before_shm_size_bytes,
      0
    ),
    beforeTotalSizeBytes,
    afterDbSizeBytes: toSafeNumber(
      rec.afterDbSizeBytes ?? rec.after_db_size_bytes,
      0
    ),
    afterWalSizeBytes: toSafeNumber(
      rec.afterWalSizeBytes ?? rec.after_wal_size_bytes,
      0
    ),
    afterShmSizeBytes: toSafeNumber(
      rec.afterShmSizeBytes ?? rec.after_shm_size_bytes,
      0
    ),
    afterTotalSizeBytes,
    bytesReclaimed: toSafeNumber(
      rec.bytesReclaimed ?? rec.bytes_reclaimed,
      Math.max(0, beforeTotalSizeBytes - afterTotalSizeBytes)
    ),
    autoVacuumMode: String(
      rec.autoVacuumMode ?? rec.auto_vacuum_mode ?? 'INCREMENTAL'
    ),
    compaction: {
      rowsScanned: toSafeNumber(
        rawComp.rowsScanned ?? rawComp.rows_scanned,
        0
      ),
      rowsCompacted: toSafeNumber(
        rawComp.rowsCompacted ?? rawComp.rows_compacted,
        0
      ),
      bytesReclaimedEstimate: toSafeNumber(
        rawComp.bytesReclaimedEstimate ?? rawComp.bytes_reclaimed_estimate,
        0
      ),
      duplicateEventsPruned: toSafeNumber(
        rawComp.duplicateEventsPruned ?? rawComp.duplicate_events_pruned,
        0
      ),
      diagnosticsTrimmed: toSafeNumber(
        rawComp.diagnosticsTrimmed ?? rawComp.diagnostics_trimmed,
        0
      ),
      skippedReasons,
    },
    durationMs: toSafeNumber(rec.durationMs ?? rec.duration_ms, 0),
  };
}

function isUnavailableDbHealthTransport(transport: BackendTransport): boolean {
  return (
    transport === configuredBackendTransport &&
    transport.environment === 'desktop' &&
    typeof window !== 'undefined' &&
    !hasAnyDesktopRuntime()
  );
}

function isUnimplementedDbHealthError(error: unknown): boolean {
  const msg = error instanceof Error ? error.message : String(error);
  return /404|not\s*found|unknown\s+command|unimplemented|not\s+implemented|__tauri_internals__|reading\s+'invoke'/i.test(
    msg
  );
}

export function createDbHealthApi(transport: BackendTransport): DbHealthApi {
  const call = <T>(
    command: string,
    args?: Record<string, unknown>
  ): Promise<T> => transport.call(command, args) as Promise<T>;

  return {
    async getHealthReport(): Promise<DbHealthReport> {
      if (isUnavailableDbHealthTransport(transport)) {
        return normalizeDbHealthReport({});
      }
      try {
        const raw = await call<unknown>('db_health_report');
        return normalizeDbHealthReport(raw);
      } catch (error) {
        if (isUnimplementedDbHealthError(error)) {
          return normalizeDbHealthReport({});
        }
        throw error;
      }
    },

    async optimizeDatabase(): Promise<DbOptimizeReport> {
      // Triggers non-blocking PRAGMA wal_checkpoint(TRUNCATE); never full VACUUM.
      const raw = await call<unknown>('db_optimize');
      return normalizeDbOptimizeReport(raw);
    },

    async triggerEventFolding(): Promise<EventFoldReport> {
      const raw = await call<unknown>('trigger_event_folding');
      return normalizeEventFoldReport(raw);
    },

    async getMaintenanceStats(): Promise<DatabaseMaintenanceStats> {
      if (isUnavailableDbHealthTransport(transport)) {
        return normalizeDatabaseMaintenanceStats({});
      }
      try {
        const raw = await call<unknown>('database_maintenance_stats');
        return normalizeDatabaseMaintenanceStats(raw);
      } catch (error) {
        if (isUnimplementedDbHealthError(error)) {
          return normalizeDatabaseMaintenanceStats({});
        }
        throw error;
      }
    },

    async compactDatabase(): Promise<DatabaseCompactResult> {
      const raw = await call<unknown>('database_compact_now');
      return normalizeDatabaseCompactResult(raw);
    },
  };
}

export const dbHealthApi = createDbHealthApi(configuredBackendTransport);
