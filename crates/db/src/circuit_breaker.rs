//! Lock-free SQLite `SQLITE_FULL` write circuit-breaker with bounded cooldown
//! and half-open self-healing recovery probes.

use std::{
    path::PathBuf,
    sync::{
        OnceLock,
        atomic::{AtomicI64, AtomicU8, AtomicU32, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use chrono::Utc;
use sqlx::{Pool, Sqlite};
use thiserror::Error;

/// Default initial cooldown after `SQLITE_FULL` before probing write recovery.
pub const DEFAULT_RECOVERY_BASE_COOLDOWN: Duration = Duration::from_secs(10);
/// Upper bound on exponential backoff between consecutive failed recovery probes.
pub const DEFAULT_RECOVERY_MAX_COOLDOWN: Duration = Duration::from_secs(60);

const DEFAULT_RECOVERY_BASE_COOLDOWN_MS: u64 = 10_000;
const DEFAULT_RECOVERY_MAX_COOLDOWN_MS: u64 = 60_000;

const BREAKER_CLOSED: u8 = 0;
const BREAKER_OPEN: u8 = 1;
const BREAKER_HALF_OPEN: u8 = 2;

/// Structured database fault error for disk-full and corruption handling.
#[derive(Debug, Error)]
pub enum DbError {
    #[error("SQLite disk full (SQLITE_FULL): {0}")]
    DiskFull(String),
    #[error("SQLite database corrupt at {db_path}; quarantined to {backup_path}: {message}")]
    CorruptDatabase {
        db_path: PathBuf,
        backup_path: PathBuf,
        message: String,
    },
    #[error(transparent)]
    Sqlx(#[from] sqlx::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

fn monotonic_now_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    let elapsed = START.get_or_init(Instant::now).elapsed();
    u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
}

pub(crate) fn circuit_breaker_open_error() -> sqlx::Error {
    sqlx::Error::Protocol(
        "SQLITE_FULL: database write circuit-breaker is open (disk full)".to_string(),
    )
}

/// Outcome of attempting an automatic half-open write recovery probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryProbeOutcome {
    /// Breaker was already closed; no probe needed.
    AlreadyClosed,
    /// Breaker is open but cooldown has not elapsed yet (or another probe is already active).
    NotDue,
    /// Recovery probe succeeded and closed the circuit-breaker.
    Recovered,
    /// Recovery probe hit `SQLITE_FULL` again and re-opened the breaker with backoff.
    StillFull,
    /// Recovery probe hit a non-`SQLITE_FULL` error (e.g. `SQLITE_BUSY`); breaker remains open.
    TransientError,
}

/// RAII guard for a single in-flight half-open recovery probe.
///
/// If dropped without calling [`Self::mark_succeeded`] or [`Self::mark_failed`]
/// (for example due to async future cancellation or panic), automatically returns
/// the breaker from `HALF_OPEN` to `OPEN` so it can never wedge permanently.
#[derive(Debug)]
pub struct HalfOpenProbeGuard<'a> {
    breaker: &'a WriteCircuitBreaker,
    finished: bool,
}

impl<'a> HalfOpenProbeGuard<'a> {
    /// Record that the write recovery probe succeeded and close the breaker.
    pub fn mark_succeeded(mut self) {
        self.finished = true;
        self.breaker.mark_recovered();
    }

    /// Record that the write recovery probe hit `SQLITE_FULL` again and re-open with backoff.
    pub fn mark_failed(mut self, reason: &str) {
        self.finished = true;
        self.breaker.reopen_after_failed_probe(reason);
    }

    /// Abort the probe after a non-`SQLITE_FULL` error without escalating backoff.
    pub fn cancel(mut self) {
        self.finished = true;
        self.breaker.reopen_after_cancelled_probe();
    }
}

impl Drop for HalfOpenProbeGuard<'_> {
    fn drop(&mut self) {
        if !self.finished {
            self.breaker.reopen_after_cancelled_probe();
        }
    }
}

/// Lock-free atomic circuit-breaker opened when SQLite reports `SQLITE_FULL`.
///
/// Prevents cascading write failures or WAL corruption once the target volume
/// runs out of space while keeping [`crate::ReadPool`] unaffected. After a
/// bounded exponential-backoff cooldown, allows a single half-open recovery
/// probe so transient OS/disk pressure never permanently locks writes.
#[derive(Debug)]
pub struct WriteCircuitBreaker {
    state: AtomicU8,
    tripped_at_epoch_secs: AtomicI64,
    next_probe_at_ms: AtomicU64,
    consecutive_trips: AtomicU32,
    base_cooldown_ms: AtomicU64,
    max_cooldown_ms: AtomicU64,
}

impl Default for WriteCircuitBreaker {
    fn default() -> Self {
        Self::new()
    }
}

impl WriteCircuitBreaker {
    pub const fn new() -> Self {
        Self {
            state: AtomicU8::new(BREAKER_CLOSED),
            tripped_at_epoch_secs: AtomicI64::new(0),
            next_probe_at_ms: AtomicU64::new(0),
            consecutive_trips: AtomicU32::new(0),
            base_cooldown_ms: AtomicU64::new(DEFAULT_RECOVERY_BASE_COOLDOWN_MS),
            max_cooldown_ms: AtomicU64::new(DEFAULT_RECOVERY_MAX_COOLDOWN_MS),
        }
    }

    /// Construct a circuit-breaker with explicit cooldown bounds (useful for tests).
    pub fn with_cooldown(base_cooldown: Duration, max_cooldown: Duration) -> Self {
        let base_ms = u64::try_from(base_cooldown.as_millis()).unwrap_or(u64::MAX);
        let max_ms = u64::try_from(max_cooldown.as_millis())
            .unwrap_or(u64::MAX)
            .max(base_ms);
        Self {
            state: AtomicU8::new(BREAKER_CLOSED),
            tripped_at_epoch_secs: AtomicI64::new(0),
            next_probe_at_ms: AtomicU64::new(0),
            consecutive_trips: AtomicU32::new(0),
            base_cooldown_ms: AtomicU64::new(base_ms),
            max_cooldown_ms: AtomicU64::new(max_ms),
        }
    }

    /// Override cooldown bounds at runtime (primarily for deterministic recovery tests).
    pub fn set_cooldown(&self, base_cooldown: Duration, max_cooldown: Duration) {
        let base_ms = u64::try_from(base_cooldown.as_millis()).unwrap_or(u64::MAX);
        let max_ms = u64::try_from(max_cooldown.as_millis())
            .unwrap_or(u64::MAX)
            .max(base_ms);
        self.base_cooldown_ms.store(base_ms, Ordering::Release);
        self.max_cooldown_ms.store(max_ms, Ordering::Release);
    }

    pub fn is_open(&self) -> bool {
        self.state.load(Ordering::Acquire) != BREAKER_CLOSED
    }

    pub fn is_half_open(&self) -> bool {
        self.state.load(Ordering::Acquire) == BREAKER_HALF_OPEN
    }

    pub fn consecutive_trips(&self) -> u32 {
        self.consecutive_trips.load(Ordering::Acquire)
    }

    pub fn tripped_at_epoch_secs(&self) -> Option<i64> {
        if !self.is_open() {
            return None;
        }
        let ts = self.tripped_at_epoch_secs.load(Ordering::Acquire);
        (ts > 0).then_some(ts)
    }

    /// Remaining cooldown before the next half-open recovery probe is allowed.
    pub fn cooldown_remaining(&self) -> Option<Duration> {
        if self.state.load(Ordering::Acquire) != BREAKER_OPEN {
            return None;
        }
        let next_at = self.next_probe_at_ms.load(Ordering::Acquire);
        let now = monotonic_now_ms();
        Some(Duration::from_millis(next_at.saturating_sub(now)))
    }

    fn backoff_ms_for_trips(&self, trips: u32) -> u64 {
        let base = self.base_cooldown_ms.load(Ordering::Acquire);
        let max = self.max_cooldown_ms.load(Ordering::Acquire).max(base);
        let shift = trips.saturating_sub(1).min(16);
        let factor = 1_u64 << shift;
        base.saturating_mul(factor).min(max)
    }

    pub fn trip_disk_full(&self, reason: &str) {
        let now = monotonic_now_ms();
        let current = self.state.load(Ordering::Acquire);
        match current {
            BREAKER_CLOSED => {
                let cooldown_ms = self.backoff_ms_for_trips(1);
                // Publish deadline & metadata BEFORE releasing `BREAKER_OPEN` so any reader
                // observing `OPEN` sees a valid cooldown window.
                self.next_probe_at_ms
                    .store(now.saturating_add(cooldown_ms), Ordering::Release);
                self.tripped_at_epoch_secs
                    .store(Utc::now().timestamp(), Ordering::Release);
                self.consecutive_trips.store(1, Ordering::Release);
                if self
                    .state
                    .compare_exchange(
                        BREAKER_CLOSED,
                        BREAKER_OPEN,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    )
                    .is_ok()
                {
                    tracing::error!(
                        reason,
                        cooldown_ms,
                        "SQLite SQLITE_FULL write circuit-breaker OPENED; blocking writes until recovery probe"
                    );
                }
            }
            BREAKER_HALF_OPEN => {
                self.reopen_after_failed_probe(reason);
            }
            _ => {
                // Already open; keep the scheduled recovery probe deadline intact.
            }
        }
    }

    fn reopen_after_failed_probe(&self, reason: &str) {
        let now = monotonic_now_ms();
        let trips = self
            .consecutive_trips
            .load(Ordering::Acquire)
            .saturating_add(1)
            .max(1);
        let cooldown_ms = self.backoff_ms_for_trips(trips);
        self.consecutive_trips.store(trips, Ordering::Release);
        self.next_probe_at_ms
            .store(now.saturating_add(cooldown_ms), Ordering::Release);
        self.tripped_at_epoch_secs
            .store(Utc::now().timestamp(), Ordering::Release);
        if self
            .state
            .compare_exchange(
                BREAKER_HALF_OPEN,
                BREAKER_OPEN,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
        {
            tracing::warn!(
                reason,
                consecutive_trips = trips,
                next_retry_ms = cooldown_ms,
                "SQLite write recovery probe hit SQLITE_FULL; keeping circuit-breaker open with backoff"
            );
        }
    }

    fn reopen_after_cancelled_probe(&self) {
        let now = monotonic_now_ms();
        let base_ms = self.base_cooldown_ms.load(Ordering::Acquire);
        self.next_probe_at_ms
            .store(now.saturating_add(base_ms), Ordering::Release);
        let _ = self.state.compare_exchange(
            BREAKER_HALF_OPEN,
            BREAKER_OPEN,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }

    fn mark_recovered(&self) {
        let prev = self.state.swap(BREAKER_CLOSED, Ordering::AcqRel);
        self.tripped_at_epoch_secs.store(0, Ordering::Release);
        self.next_probe_at_ms.store(0, Ordering::Release);
        self.consecutive_trips.store(0, Ordering::Release);
        if prev != BREAKER_CLOSED {
            tracing::info!(
                "SQLite write circuit-breaker CLOSED after recovery probe succeeded; database writes resumed"
            );
        }
    }

    pub fn reset(&self) {
        let prev = self.state.swap(BREAKER_CLOSED, Ordering::AcqRel);
        self.tripped_at_epoch_secs.store(0, Ordering::Release);
        self.next_probe_at_ms.store(0, Ordering::Release);
        self.consecutive_trips.store(0, Ordering::Release);
        if prev != BREAKER_CLOSED {
            tracing::info!("SQLite write circuit-breaker manually RESET; database writes resumed");
        }
    }

    /// Claim the single half-open recovery probe slot if the breaker is open and cooldown has elapsed.
    pub fn try_begin_probe(&self) -> Option<HalfOpenProbeGuard<'_>> {
        if self.state.load(Ordering::Acquire) != BREAKER_OPEN {
            return None;
        }
        let next_at = self.next_probe_at_ms.load(Ordering::Acquire);
        if monotonic_now_ms() < next_at {
            return None;
        }
        self.state
            .compare_exchange(
                BREAKER_OPEN,
                BREAKER_HALF_OPEN,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .ok()
            .map(|_| HalfOpenProbeGuard {
                breaker: self,
                finished: false,
            })
    }

    pub fn check_write_allowed(&self) -> Result<(), DbError> {
        if self.is_open() {
            return Err(DbError::DiskFull(
                "database write circuit-breaker is open due to previous SQLITE_FULL".to_string(),
            ));
        }
        Ok(())
    }

    pub fn inspect_error(&self, err: &sqlx::Error) -> bool {
        if is_sqlite_full_error(err) {
            self.trip_disk_full(&err.to_string());
            true
        } else {
            false
        }
    }
}

/// Execute a lightweight, schema-neutral SQLite write probe directly on `pool`:
/// 1. `BEGIN IMMEDIATE`, read `PRAGMA user_version`, rewrite the identical `PRAGMA user_version`
///    value (dirtying page 1 so SQLite writes a 4 KiB frame through the OS VFS), and `COMMIT`.
/// 2. Run a non-blocking `PRAGMA wal_checkpoint(PASSIVE)` to confirm dirty WAL frames can flush
///    into the main database file without hitting `SQLITE_FULL`.
async fn execute_write_recovery_probe(pool: &Pool<Sqlite>) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let user_version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&mut *tx)
        .await?;
    let pragma_sql = format!("PRAGMA user_version = {user_version}");
    sqlx::query(&pragma_sql).execute(&mut *tx).await?;
    tx.commit().await?;

    let _ckpt: (i64, i64, i64) = sqlx::query_as("PRAGMA wal_checkpoint(PASSIVE)")
        .fetch_one(pool)
        .await?;
    Ok(())
}

/// Attempt a single half-open recovery probe if `breaker` is open and its cooldown has elapsed.
///
/// Safe to invoke concurrently from both interactive write paths and background maintenance:
/// atomic `OPEN -> HALF_OPEN` CAS guarantees at most one probe runs per cooldown window.
pub async fn probe_write_recovery_if_due(
    pool: &Pool<Sqlite>,
    breaker: &WriteCircuitBreaker,
) -> RecoveryProbeOutcome {
    if !breaker.is_open() {
        return RecoveryProbeOutcome::AlreadyClosed;
    }
    let Some(guard) = breaker.try_begin_probe() else {
        return RecoveryProbeOutcome::NotDue;
    };

    tracing::info!(
        consecutive_trips = breaker.consecutive_trips(),
        "SQLite write circuit-breaker cooldown elapsed; probing database write recovery"
    );

    match execute_write_recovery_probe(pool).await {
        Ok(()) => {
            guard.mark_succeeded();
            RecoveryProbeOutcome::Recovered
        }
        Err(err) if is_sqlite_full_error(&err) => {
            guard.mark_failed(&err.to_string());
            RecoveryProbeOutcome::StillFull
        }
        Err(err) => {
            tracing::warn!(
                %err,
                "SQLite write recovery probe encountered transient error; keeping circuit-breaker open"
            );
            guard.cancel();
            RecoveryProbeOutcome::TransientError
        }
    }
}

/// Gate a write operation behind `breaker`, transparently running a half-open recovery probe
/// once the cooldown expires so writes self-heal without restarting the server.
pub(crate) async fn ensure_write_allowed_or_recover(
    pool: &Pool<Sqlite>,
    breaker: &WriteCircuitBreaker,
) -> Result<(), sqlx::Error> {
    if !breaker.is_open() {
        return Ok(());
    }
    match probe_write_recovery_if_due(pool, breaker).await {
        RecoveryProbeOutcome::AlreadyClosed | RecoveryProbeOutcome::Recovered => Ok(()),
        RecoveryProbeOutcome::NotDue
        | RecoveryProbeOutcome::StillFull
        | RecoveryProbeOutcome::TransientError => Err(circuit_breaker_open_error()),
    }
}

/// Returns `true` if `err` represents SQLite `SQLITE_FULL` (code 13) or OS out-of-space.
pub fn is_sqlite_full_error(err: &sqlx::Error) -> bool {
    if let Some(db_err) = err.as_database_error() {
        if let Some(code) = db_err.code()
            && matches!(code.as_ref(), "13" | "525" | "781")
        {
            return true;
        }
        let msg = db_err.message().to_ascii_lowercase();
        if msg.contains("database or disk is full") || msg.contains("sqlite_full") {
            return true;
        }
    }
    if let sqlx::Error::Io(io_err) = err {
        if io_err.kind() == std::io::ErrorKind::StorageFull {
            return true;
        }
        if matches!(io_err.raw_os_error(), Some(28) | Some(112)) {
            return true;
        }
    }
    let text = err.to_string().to_ascii_lowercase();
    text.contains("database or disk is full") || text.contains("sqlite_full")
}

/// Returns `true` if `err` represents whole-database SQLite corruption
/// (`SQLITE_CORRUPT` 11, `SQLITE_NOTADB` 26, or `SQLITE_CORRUPT_SEQUENCE`/`SQLITE_CORRUPT_INDEX`
/// 523/779).
///
/// Generic `SQLITE_ERROR` (1) (such as `"malformed database schema"` from a missing/broken
/// virtual table or syntax/DDL error) and rebuildable `SQLITE_CORRUPT_VTAB` (267) return `false`
/// so whole-database quarantine is never triggered on recoverable schema or FTS5 errors.
pub fn is_sqlite_corrupt_error(err: &sqlx::Error) -> bool {
    if let Some(db_err) = err.as_database_error() {
        if let Some(code) = db_err.code() {
            return matches!(code.as_ref(), "11" | "26" | "523" | "779");
        }
        let msg = db_err.message().to_ascii_lowercase();
        return msg.contains("database disk image is malformed")
            || msg.contains("file is not a database")
            || msg.contains("sqlite_corrupt")
            || msg.contains("sqlite_notadb");
    }
    let text = err.to_string().to_ascii_lowercase();
    text.contains("database disk image is malformed")
        || text.contains("file is not a database")
        || text.contains("sqlite_corrupt")
        || text.contains("sqlite_notadb")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DBService, WalCheckpointOwner, WalOwnerConfig, begin_immediate_tx, optimize_wal};

    #[test]
    fn half_open_guard_enforces_single_probe_backoff_and_cancel_safety() {
        let breaker =
            WriteCircuitBreaker::with_cooldown(Duration::from_secs(25), Duration::from_secs(80));
        // Expire the cooldown directly so the test does not depend on timing.
        let elapse_cooldown = || breaker.next_probe_at_ms.store(0, Ordering::Release);
        assert!(!breaker.is_open());

        breaker.trip_disk_full("disk full #1");
        assert!(breaker.is_open());
        assert_eq!(breaker.consecutive_trips(), 1);
        assert!(
            breaker.try_begin_probe().is_none(),
            "probe must not start before cooldown elapses"
        );

        elapse_cooldown();
        let guard = breaker
            .try_begin_probe()
            .expect("single probe slot must open after cooldown");
        assert!(breaker.is_half_open());
        assert!(breaker.is_open());
        assert!(
            breaker.try_begin_probe().is_none(),
            "concurrent callers must not acquire a second half-open probe"
        );

        // Dropping the guard without resolution must return HALF_OPEN -> OPEN cleanly.
        drop(guard);
        assert!(!breaker.is_half_open());
        assert!(breaker.is_open());
        assert_eq!(breaker.consecutive_trips(), 1);

        // After cooldown, mark_failed must double backoff (25s -> 50s -> capped 80s).
        elapse_cooldown();
        let guard2 = breaker
            .try_begin_probe()
            .expect("probe slot available again after cancelled probe");
        guard2.mark_failed("disk still full");
        assert!(!breaker.is_half_open());
        assert!(breaker.is_open());
        assert_eq!(breaker.consecutive_trips(), 2);
        let rem = breaker
            .cooldown_remaining()
            .expect("cooldown remaining after failed probe");
        assert!(
            rem > Duration::from_secs(25),
            "backoff must exceed base 25s on second trip, got {rem:?}"
        );

        // After backed-off cooldown, mark_succeeded closes the breaker and resets trip count.
        elapse_cooldown();
        let guard3 = breaker
            .try_begin_probe()
            .expect("probe slot opens after backed-off cooldown");
        guard3.mark_succeeded();
        assert!(!breaker.is_open());
        assert_eq!(breaker.consecutive_trips(), 0);
        assert_eq!(breaker.tripped_at_epoch_secs(), None);
    }

    #[tokio::test]
    async fn begin_immediate_tx_auto_recovers_after_cooldown_preserving_user_version() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = DBService::new_at(dir.path())
            .await
            .expect("open disk DBService");
        db.write_circuit_breaker()
            .set_cooldown(Duration::from_millis(40), Duration::from_millis(120));

        sqlx::query("PRAGMA user_version = 42")
            .execute(db.write_pool())
            .await
            .expect("set user_version");

        db.write_circuit_breaker()
            .trip_disk_full("transient SQLITE_FULL");
        assert!(db.writer().is_disk_full());

        // Immediately rejected while cooldown is active.
        let blocked = begin_immediate_tx(db.write_pool())
            .await
            .expect_err("write must fail fast during cooldown");
        assert!(is_sqlite_full_error(&blocked));

        // After cooldown elapses, the next interactive write transparently probes and heals.
        tokio::time::sleep(Duration::from_millis(55)).await;
        let mut tx = begin_immediate_tx(db.write_pool())
            .await
            .expect("write must auto-recover after cooldown elapses");
        sqlx::query(
            "INSERT INTO conversation_fts (conversation_id, row_id, role, text)
             VALUES ('recover-conv', 'recover-row', 'assistant', 'recovered after transient full')",
        )
        .execute(&mut *tx)
        .await
        .expect("insert after recovery");
        tx.commit().await.expect("commit after recovery");

        assert!(!db.writer().is_disk_full());
        let user_version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(db.read_pool())
            .await
            .expect("read user_version");
        assert_eq!(
            user_version, 42,
            "recovery probe must preserve PRAGMA user_version"
        );

        db.close_reader().await;
        db.write_pool().close().await;
    }

    #[tokio::test]
    async fn wal_owner_automatically_recovers_open_circuit_breaker_in_background() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = DBService::new_at(dir.path())
            .await
            .expect("open disk DBService");
        db.write_circuit_breaker()
            .set_cooldown(Duration::from_millis(30), Duration::from_millis(120));

        let owner = WalCheckpointOwner::spawn(
            &db,
            Some(dir.path().to_path_buf()),
            WalOwnerConfig {
                probe_interval: Duration::from_millis(20),
                ..WalOwnerConfig::default()
            },
        );

        db.write_circuit_breaker()
            .trip_disk_full("transient checkpoint SQLITE_FULL");
        assert!(db.writer().is_disk_full());

        let deadline = Instant::now() + Duration::from_secs(3);
        while db.writer().is_disk_full() {
            assert!(
                Instant::now() < deadline,
                "WalCheckpointOwner must automatically recover circuit-breaker after cooldown"
            );
            tokio::time::sleep(Duration::from_millis(15)).await;
        }

        // Subsequent writes succeed without manual reset.
        let tx = db
            .writer()
            .begin_immediate()
            .await
            .expect("writes must succeed once WalCheckpointOwner healed breaker");
        tx.rollback().await.expect("rollback");

        owner.stop().await;
        db.close_reader().await;
        db.write_pool().close().await;
    }

    #[tokio::test]
    async fn optimize_wal_resets_open_circuit_breaker_on_success() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = DBService::new_at(dir.path())
            .await
            .expect("open disk DBService");
        // Long cooldown ensures recovery comes from optimize_wal rather than cooldown expiry.
        db.write_circuit_breaker()
            .set_cooldown(Duration::from_secs(300), Duration::from_secs(300));
        db.write_circuit_breaker()
            .trip_disk_full("simulated SQLITE_FULL before manual optimize");
        assert!(db.writer().is_disk_full());

        let _report = optimize_wal(db.writer(), Some(dir.path()))
            .await
            .expect("optimize_wal should succeed when disk is healthy");
        assert!(
            !db.writer().is_disk_full(),
            "successful optimize_wal must reset write circuit-breaker immediately"
        );

        db.close_reader().await;
        db.write_pool().close().await;
    }
}
