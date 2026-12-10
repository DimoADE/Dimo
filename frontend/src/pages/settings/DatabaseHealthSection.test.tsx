import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import type {
  DatabaseMaintenanceStats,
  DbHealthApi,
  DbHealthReport,
} from '@/lib/dbHealthApi';
import { DatabaseHealthSection } from './DatabaseHealthSection';

const FRAGMENTED_REPORT: DbHealthReport = {
  pageCount: 10000,
  freelistCount: 3500,
  fragmentationRatio: 0.35,
  tableSizes: {
    conversation_events: 85000,
    conversation_timeline_rows: 12000,
    conversations: 320,
  },
  walSizeBytes: 64 * 1024 * 1024, // 64.0 MB
  totalDbSizeBytes: 256 * 1024 * 1024, // 256.0 MB
  conversationCount: 320,
  eventCount: 100000,
  timelineRowCount: 12000,
  foldedEventCount: 42000,
};

const HEALTHY_REPORT: DbHealthReport = {
  ...FRAGMENTED_REPORT,
  freelistCount: 800,
  fragmentationRatio: 0.08,
  walSizeBytes: 2 * 1024 * 1024, // 2.0 MB
  eventCount: 68000,
  foldedEventCount: 50000,
};

describe('DatabaseHealthSection', () => {
  it('displays DB storage metrics with tabular-nums, fragmentation advisory > 30%, non-blocking WAL optimize, and event folding', async () => {
    let current = FRAGMENTED_REPORT;
    const api: DbHealthApi = {
      getHealthReport: vi.fn(async () => current),
      optimizeDatabase: vi.fn(async () => {
        current = HEALTHY_REPORT;
        return {
          walSizeBefore: 64 * 1024 * 1024,
          walSizeAfter: 2 * 1024 * 1024,
          bytesReclaimed: 62 * 1024 * 1024,
        };
      }),
      triggerEventFolding: vi.fn(async () => {
        current = {
          ...current,
          foldedEventCount: 55000,
          eventCount: 63000,
        };
        return {
          conversationsScanned: 48,
          eventsBefore: 68000,
          eventsAfter: 63000,
          bytesReclaimed: 8 * 1024 * 1024,
          foldOperations: 120,
        };
      }),
    };

    render(<DatabaseHealthSection api={api} />);

    const totalSizeEl = await screen.findByTestId('db-total-size-stat');
    expect(totalSizeEl).toHaveClass('tabular-nums');
    expect(totalSizeEl).toHaveTextContent('256.0 MB');

    const walSizeEl = screen.getByTestId('db-wal-size-stat');
    expect(walSizeEl).toHaveClass('tabular-nums');
    expect(walSizeEl).toHaveTextContent('64.0 MB');

    const fragEl = screen.getByTestId('db-fragmentation-stat');
    expect(fragEl).toHaveClass('tabular-nums');
    expect(fragEl).toHaveTextContent('35.0%');
    expect(screen.getByTestId('db-fragmentation-advisory')).toBeInTheDocument();

    const foldedStatEl = screen.getByTestId('db-folded-events-stat');
    expect(foldedStatEl).toHaveClass('tabular-nums');
    expect(foldedStatEl).toHaveTextContent('42,000 / 100,000');

    expect(screen.getByTestId('database-health-section')).toHaveClass(
      'settings-row'
    );

    const tableSizesEl = screen.getByTestId('db-table-sizes');
    expect(tableSizesEl).toHaveTextContent('conversation_events');
    expect(tableSizesEl).toHaveClass('max-h-56', 'overflow-y-auto');

    // Optimize Database -> PRAGMA wal_checkpoint(TRUNCATE)
    fireEvent.click(screen.getByTestId('db-optimize-btn'));
    const optResult = await screen.findByTestId('db-optimize-result');
    expect(api.optimizeDatabase).toHaveBeenCalledTimes(1);
    expect(optResult).toHaveTextContent('62.0 MB');

    // Fragmentation advisory clears after refreshed report drops to 8.0%
    await waitFor(() => {
      expect(screen.getByTestId('db-fragmentation-stat')).toHaveTextContent(
        '8.0%'
      );
    });
    expect(screen.queryByTestId('db-fragmentation-advisory')).toBeNull();

    // Trigger Event Folding
    fireEvent.click(screen.getByTestId('db-fold-events-btn'));
    const foldBanner = await screen.findByTestId('db-fold-result');
    expect(api.triggerEventFolding).toHaveBeenCalledTimes(1);
    expect(foldBanner).toHaveTextContent('120');
    expect(foldBanner).toHaveTextContent('48');
    expect(foldBanner).toHaveTextContent('8.0 MB');
  });

  it('renders Database Storage & Compaction card, disables when free disk <= 2x DB size, and compacts on click', async () => {
    const GIB = 1024 * 1024 * 1024;
    let stats: DatabaseMaintenanceStats = {
      dbSizeBytes: 3 * GIB,
      walSizeBytes: 256 * 1024 * 1024,
      shmSizeBytes: 32 * 1024,
      totalSizeBytes: 3 * GIB + 256 * 1024 * 1024,
      pageCount: 786432,
      pageSize: 4096,
      freelistCount: 500000,
      freelistBytes: 2 * GIB,
      autoVacuumMode: 'NONE',
      availableDiskBytes: 5 * GIB, // <= 2x (6 GB) -> disabled
      requiredDiskBytes: 6 * GIB,
      canCompact: false,
      legacyInlineCheckpointRows: 142,
    };

    const lowDiskApi: DbHealthApi = {
      getHealthReport: vi.fn(async () => FRAGMENTED_REPORT),
      optimizeDatabase: vi.fn(async () => ({
        walSizeBefore: 0,
        walSizeAfter: 0,
        bytesReclaimed: 0,
      })),
      triggerEventFolding: vi.fn(async () => ({
        conversationsScanned: 0,
        eventsBefore: 0,
        eventsAfter: 0,
        bytesReclaimed: 0,
        foldOperations: 0,
      })),
      getMaintenanceStats: vi.fn(async () => stats),
      compactDatabase: vi.fn(),
    };

    const { unmount } = render(<DatabaseHealthSection api={lowDiskApi} />);

    const lowDiskWarning = await screen.findByTestId(
      'db-compact-low-disk-warning'
    );
    expect(lowDiskWarning).toHaveClass('tabular-nums');
    expect(lowDiskWarning).toHaveTextContent('6.00 GB');
    expect(lowDiskWarning).toHaveTextContent('5.00 GB');
    expect(screen.getByTestId('db-compact-now-btn')).toBeDisabled();
    expect(screen.getByTestId('db-legacy-checkpoints-stat')).toHaveTextContent(
      '142'
    );

    unmount();

    // Sufficient disk space -> button enabled and compacts cleanly
    stats = {
      ...stats,
      availableDiskBytes: 20 * GIB,
      canCompact: true,
    };
    const compactMock = vi.fn(async () => {
      stats = {
        ...stats,
        dbSizeBytes: 420 * 1024 * 1024,
        walSizeBytes: 0,
        totalSizeBytes: 420 * 1024 * 1024,
        freelistCount: 0,
        freelistBytes: 0,
        autoVacuumMode: 'INCREMENTAL',
        legacyInlineCheckpointRows: 0,
      };
      return {
        beforeDbSizeBytes: 3 * GIB,
        beforeWalSizeBytes: 256 * 1024 * 1024,
        beforeShmSizeBytes: 32 * 1024,
        beforeTotalSizeBytes: 3 * GIB + 256 * 1024 * 1024,
        afterDbSizeBytes: 420 * 1024 * 1024,
        afterWalSizeBytes: 0,
        afterShmSizeBytes: 0,
        afterTotalSizeBytes: 420 * 1024 * 1024,
        bytesReclaimed: 3 * GIB + 256 * 1024 * 1024 - 420 * 1024 * 1024,
        autoVacuumMode: 'INCREMENTAL',
        compaction: {
          rowsScanned: 142,
          rowsCompacted: 142,
          bytesReclaimedEstimate: 2 * GIB,
          duplicateEventsPruned: 30,
          diagnosticsTrimmed: 5,
          skippedReasons: {},
        },
        durationMs: 1200,
      };
    });

    const ampleDiskApi: DbHealthApi = {
      ...lowDiskApi,
      getMaintenanceStats: vi.fn(async () => stats),
      compactDatabase: compactMock,
    };

    render(<DatabaseHealthSection api={ampleDiskApi} />);

    const compactBtn = await screen.findByTestId('db-compact-now-btn');
    await waitFor(() => {
      expect(compactBtn).not.toBeDisabled();
    });
    expect(screen.getByTestId('db-free-disk-stat')).toHaveTextContent(
      '20.00 GB'
    );

    fireEvent.click(compactBtn);

    const compactResult = await screen.findByTestId('db-compact-result');
    expect(compactMock).toHaveBeenCalledTimes(1);
    expect(compactResult).toHaveClass('tabular-nums');
    expect(compactResult).toHaveTextContent('3.25 GB');
    expect(compactResult).toHaveTextContent('420.0 MB');
    expect(compactResult).toHaveTextContent('INCREMENTAL');
    await waitFor(() => {
      expect(screen.getByTestId('db-auto-vacuum-mode')).toHaveTextContent(
        'INCREMENTAL'
      );
    });
  });

  it('renders a clear unavailable state and disables compaction when database_maintenance_stats fails', async () => {
    const failingStatsApi: DbHealthApi = {
      getHealthReport: vi.fn(async () => HEALTHY_REPORT),
      optimizeDatabase: vi.fn(async () => ({
        walSizeBefore: 0,
        walSizeAfter: 0,
        bytesReclaimed: 0,
      })),
      triggerEventFolding: vi.fn(async () => ({
        conversationsScanned: 0,
        eventsBefore: 0,
        eventsAfter: 0,
        bytesReclaimed: 0,
        foldOperations: 0,
      })),
      getMaintenanceStats: vi.fn(async () => {
        throw new Error('maintenance telemetry unavailable');
      }),
      compactDatabase: vi.fn(),
    };

    render(<DatabaseHealthSection api={failingStatsApi} />);

    const unavailable = await screen.findByTestId('db-compact-unavailable');
    expect(unavailable).toBeInTheDocument();
    expect(screen.getByTestId('db-compact-now-btn')).toBeDisabled();
  });
});
