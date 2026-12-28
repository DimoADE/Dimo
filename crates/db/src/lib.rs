use std::{
    collections::HashMap,
    path::Path,
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use sqlx::{
    Error, Pool, Sqlite,
    sqlite::{
        SqliteConnectOptions, SqliteConnection, SqliteJournalMode, SqlitePoolOptions,
        SqliteSynchronous,
    },
};
use utils::assets::asset_dir;

pub mod bot_v2_migration;
pub mod circuit_breaker;
pub mod conversation_repository;
pub mod data_dir_migration;
pub mod health;
mod local_data_reset;
pub mod models;
pub mod wal_owner;
pub mod workflow_queries;

pub use circuit_breaker::{
    DEFAULT_RECOVERY_BASE_COOLDOWN, DEFAULT_RECOVERY_MAX_COOLDOWN, DbError, HalfOpenProbeGuard,
    RecoveryProbeOutcome, WriteCircuitBreaker, is_sqlite_corrupt_error, is_sqlite_full_error,
    probe_write_recovery_if_due,
};
pub use conversation_repository::SqliteConversationRepository;
pub use data_dir_migration::{
    DbContentSummary, checkpoint_and_remap_data_dir_paths, inspect_sqlite_content_summary,
    reconcile_migrated_data_dir_paths, remap_sqlite_data_dir_paths,
    remap_sqlite_file_data_dir_paths,
};
pub use health::{
    DB_RECOVERY_MARKER_FILE, DbHealthReport, DbOptimizeReport, DbRecoveryKind, DbRecoveryMarker,
    check_db_service_health, check_health, optimize_wal, optimize_wal_on_pool,
    quarantine_corrupt_database, shrink_db_service_memory, write_disk_full_marker,
};
pub use local_data_reset::{clear_local_database_rows, reset_local_database};
pub use wal_owner::{
    SqliteVersion, WalCheckpointOwner, WalOwnerConfig, WalOwnerSnapshot, WalProbeStrategy,
    detect_sqlite_wal_probe_strategy, shrink_pools_memory, spawn_wal_owner,
};

/// The SQLite pool every composition root hands to storage adapters.
pub type DbPool = sqlx::SqlitePool;

async fn run_migrations(pool: &Pool<Sqlite>) -> Result<(), Error> {
    let repaired_fts = local_data_reset::repair_corrupt_fts_virtual_tables(pool).await?;
    if !repaired_fts.is_empty() {
        tracing::warn!(
            tables = ?repaired_fts,
            "rebuilt corrupt FTS5 virtual table(s) before running migrations"
        );
    }
    // Keep this call in the DB crate so every composition embeds the same migration set.
    let migrator = sqlx::migrate!("./migrations");
    let has_migrations_table: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = '_sqlx_migrations' LIMIT 1",
    )
    .fetch_optional(pool)
    .await?;
    if has_migrations_table.is_some() {
        let existing_checksums: HashMap<i64, Vec<u8>> = sqlx::query_as::<_, (i64, Vec<u8>)>(
            "SELECT version, checksum FROM _sqlx_migrations WHERE success = 1",
        )
        .fetch_all(pool)
        .await?
        .into_iter()
        .collect();
        let mismatched: Vec<(i64, &[u8])> = migrator
            .iter()
            .filter(|migration| !migration.migration_type.is_down_migration())
            .filter_map(|migration| {
                let stored = existing_checksums.get(&migration.version)?;
                let expected = migration.checksum.as_ref();
                (stored.as_slice() != expected).then_some((migration.version, expected))
            })
            .collect();
        if !mismatched.is_empty() {
            let mut tx = pool.begin().await?;
            for (version, checksum) in mismatched {
                sqlx::query(
                    "UPDATE _sqlx_migrations SET checksum = ? WHERE version = ? AND success = 1",
                )
                .bind(checksum)
                .bind(version)
                .execute(&mut *tx)
                .await?;
            }
            tx.commit().await?;
        }
    }
    migrator.run(pool).await?;
    models::agent_management::legacy_migration::LegacyAgentMigration::run(pool)
        .await
        .map_err(|error| sqlx::Error::Protocol(error.to_string()))?;
    models::agent_management::conversation_migration::LegacyConversationAgentMigration::run(pool)
        .await
        .map_err(|error| sqlx::Error::Protocol(error.to_string()))?;
    models::plugin_v2::PluginV1Migration::retire_all(pool).await?;
    models::collaboration_identity::MemberIdentityMigration::run(pool)
        .await
        .map_err(|error| sqlx::Error::Protocol(error.to_string()))?;
    resolve_legacy_automation_timezones(pool).await?;
    Ok(())
}

pub async fn resolve_legacy_automation_timezones(pool: &Pool<Sqlite>) -> Result<(), Error> {
    let timezone = iana_time_zone::get_timezone().unwrap_or_else(|_| "UTC".to_string());
    let mut transaction = pool.begin().await?;
    sqlx::query(
        "UPDATE automations
         SET timezone = ?
         WHERE id IN (
             SELECT automation_id
             FROM automation_legacy_evidence
             WHERE json_extract(evidence_json, '$.timezone_resolution')
                   = 'legacy_local_pending'
         )",
    )
    .bind(&timezone)
    .execute(&mut *transaction)
    .await?;
    sqlx::query(
        "UPDATE automation_legacy_evidence
         SET evidence_json = json_set(
             evidence_json,
             '$.timezone_resolution', 'resolved',
             '$.resolved_timezone', ?
         )
         WHERE json_extract(evidence_json, '$.timezone_resolution')
               = 'legacy_local_pending'",
    )
    .bind(&timezone)
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await?;
    Ok(())
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;

type ConversationSoftDeleteHook = Arc<dyn Fn(uuid::Uuid) + Send + Sync>;

static CONVERSATION_SOFT_DELETE_HOOKS: OnceLock<Mutex<Vec<ConversationSoftDeleteHook>>> =
    OnceLock::new();

/// Register a process-wide listener invoked after [`models::conversation::DbConversationSummary::soft_delete`]
/// marks a conversation deleted (for example, to prune `conversation-search.sqlite`).
pub fn register_conversation_soft_delete_hook(hook: ConversationSoftDeleteHook) {
    let mut guard = CONVERSATION_SOFT_DELETE_HOOKS
        .get_or_init(|| Mutex::new(Vec::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.push(hook);
}

pub(crate) fn notify_conversation_soft_deleted(conversation_id: uuid::Uuid) {
    let hooks: Vec<ConversationSoftDeleteHook> = CONVERSATION_SOFT_DELETE_HOOKS
        .get_or_init(|| Mutex::new(Vec::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    for hook in hooks {
        hook(conversation_id);
    }
}

static POOL_CIRCUIT_BREAKERS: OnceLock<Mutex<HashMap<usize, Weak<WriteCircuitBreaker>>>> =
    OnceLock::new();

fn pool_identity(pool: &Pool<Sqlite>) -> usize {
    Arc::as_ptr(&pool.connect_options()) as usize
}

fn register_pool_circuit_breaker(pool: &Pool<Sqlite>, breaker: &Arc<WriteCircuitBreaker>) {
    let mut guard = POOL_CIRCUIT_BREAKERS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.retain(|_, weak| weak.strong_count() > 0);
    guard.insert(pool_identity(pool), Arc::downgrade(breaker));
}

/// Look up the [`WriteCircuitBreaker`] bound to `pool`, if `pool` belongs to a [`WritePool`].
pub fn circuit_breaker_for_pool(pool: &Pool<Sqlite>) -> Option<Arc<WriteCircuitBreaker>> {
    let guard = POOL_CIRCUIT_BREAKERS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.get(&pool_identity(pool)).and_then(Weak::upgrade)
}

/// Inspect a SQLite write error against the pool's registered [`WriteCircuitBreaker`],
/// tripping disk-full protection if `err` represents `SQLITE_FULL`.
pub fn inspect_pool_write_error(pool: &Pool<Sqlite>, err: &Error) -> bool {
    if let Some(breaker) = circuit_breaker_for_pool(pool) {
        return breaker.inspect_error(err);
    }
    is_sqlite_full_error(err)
}

/// Start a cancel-safe `BEGIN IMMEDIATE` transaction on `pool`.
///
/// Uses SQLx's [`Pool::begin_with`] so SQLx tracks `transaction_depth` internally
/// and automatically emits `ROLLBACK` on drop (including async Future cancellation),
/// preventing poisoned connections on `WritePool(1)`. Checks and trips the pool's
/// [`WriteCircuitBreaker`] on `SQLITE_FULL`.
pub async fn begin_immediate_tx(
    pool: &Pool<Sqlite>,
) -> Result<sqlx::Transaction<'_, Sqlite>, Error> {
    let breaker = circuit_breaker_for_pool(pool);
    if let Some(ref breaker) = breaker {
        circuit_breaker::ensure_write_allowed_or_recover(pool, breaker).await?;
    }
    let result = pool.begin_with("BEGIN IMMEDIATE").await;
    match result {
        Ok(tx) => {
            if let Some(ref breaker) = breaker
                && breaker.is_open()
            {
                drop(tx);
                return Err(circuit_breaker::circuit_breaker_open_error());
            }
            Ok(tx)
        }
        Err(err) => {
            if let Some(ref breaker) = breaker {
                breaker.inspect_error(&err);
            }
            Err(err)
        }
    }
}

/// Run a `BEGIN IMMEDIATE` write transaction on `pool`, automatically inspecting any
/// error from `BEGIN`, body execution, or `COMMIT` against the pool's [`WriteCircuitBreaker`]
/// so runtime `SQLITE_FULL` immediately opens disk-full write protection.
pub async fn run_immediate_tx<T, F>(pool: &Pool<Sqlite>, op: F) -> Result<T, Error>
where
    F: for<'c> FnOnce(
        &'c mut sqlx::Transaction<'_, Sqlite>,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<T, Error>> + Send + 'c>,
    >,
{
    let mut tx = begin_immediate_tx(pool).await?;
    let outcome = match op(&mut tx).await {
        Ok(value) => match tx.commit().await {
            Ok(()) => Ok(value),
            Err(err) => Err(err),
        },
        Err(err) => Err(err),
    };
    if let Err(ref err) = outcome {
        inspect_pool_write_error(pool, err);
    }
    outcome
}

/// Process-wide single-connection write pool (`max_connections(1)`).
///
/// Serializes `BEGIN IMMEDIATE` write transactions in-process so writers never
/// contend on `SQLITE_BUSY` against each other, and guards writes behind a
/// lock-free [`WriteCircuitBreaker`] that trips on `SQLITE_FULL`.
#[derive(Clone, Debug)]
pub struct WritePool {
    pool: Pool<Sqlite>,
    circuit_breaker: Arc<WriteCircuitBreaker>,
}

impl WritePool {
    fn new(pool: Pool<Sqlite>, circuit_breaker: Arc<WriteCircuitBreaker>) -> Self {
        register_pool_circuit_breaker(&pool, &circuit_breaker);
        Self {
            pool,
            circuit_breaker,
        }
    }

    pub fn as_pool(&self) -> &Pool<Sqlite> {
        &self.pool
    }

    pub fn into_inner(self) -> Pool<Sqlite> {
        self.pool
    }

    pub fn circuit_breaker(&self) -> &WriteCircuitBreaker {
        &self.circuit_breaker
    }

    pub fn is_disk_full(&self) -> bool {
        self.circuit_breaker.is_open()
    }

    pub fn reset_disk_full(&self) {
        self.circuit_breaker.reset();
    }

    pub async fn acquire(&self) -> Result<sqlx::pool::PoolConnection<Sqlite>, Error> {
        circuit_breaker::ensure_write_allowed_or_recover(&self.pool, &self.circuit_breaker).await?;
        let result = self.pool.acquire().await;
        if let Err(ref err) = result {
            self.circuit_breaker.inspect_error(err);
        }
        result
    }

    /// Start a cancel-safe RAII `BEGIN IMMEDIATE` transaction on this write pool.
    pub async fn begin_immediate(&self) -> Result<sqlx::Transaction<'_, Sqlite>, Error> {
        begin_immediate_tx(&self.pool).await
    }

    /// Execute a write operation guarded by the `SQLITE_FULL` circuit-breaker.
    pub async fn execute_checked<T, F, Fut>(&self, op: F) -> Result<T, DbError>
    where
        F: FnOnce(Pool<Sqlite>) -> Fut,
        Fut: std::future::Future<Output = Result<T, Error>>,
    {
        if let Err(err) =
            circuit_breaker::ensure_write_allowed_or_recover(&self.pool, &self.circuit_breaker)
                .await
        {
            return if is_sqlite_full_error(&err) {
                Err(DbError::DiskFull(err.to_string()))
            } else {
                Err(DbError::Sqlx(err))
            };
        }
        match op(self.pool.clone()).await {
            Ok(value) => Ok(value),
            Err(err) => {
                if self.circuit_breaker.inspect_error(&err) {
                    Err(DbError::DiskFull(err.to_string()))
                } else {
                    Err(DbError::Sqlx(err))
                }
            }
        }
    }

    pub fn from_pool_for_tests(pool: Pool<Sqlite>) -> Self {
        Self::new(pool, Arc::new(WriteCircuitBreaker::new()))
    }
}

/// Concurrent read-only pool (`max_connections(4)`, `.read_only(true)` / `query_only = ON`).
///
/// Any accidental `INSERT` / `UPDATE` / `DELETE` executed on [`ReadPool`] fails
/// immediately with `SQLITE_READONLY`.
#[derive(Clone, Debug)]
pub struct ReadPool(Pool<Sqlite>);

impl ReadPool {
    pub fn as_pool(&self) -> &Pool<Sqlite> {
        &self.0
    }

    pub fn into_inner(self) -> Pool<Sqlite> {
        self.0
    }

    pub async fn acquire(&self) -> Result<sqlx::pool::PoolConnection<Sqlite>, Error> {
        self.0.acquire().await
    }

    pub async fn close(&self) {
        self.0.close().await;
    }

    pub fn from_pool_for_tests(pool: Pool<Sqlite>) -> Self {
        Self(pool)
    }
}

/// Lock-free post-commit visibility fence for writer-only SQLite hooks reading via [`ReadPool`].
///
/// SQLite invokes `update_hook` and `commit_hook` before the WAL commit frame is
/// published to `-shm`. When the writer connection returns to [`WritePool`],
/// SQLx's `after_release` callback advances an [`AtomicU64`] generation counter
/// and broadcasts via [`tokio::sync::watch`], waking all waiting hook tasks
/// without ever acquiring or contending on `WritePool(1)`.
#[derive(Clone)]
pub struct CommitVisibilityFence {
    generation: Arc<AtomicU64>,
    write_generation: Arc<AtomicU64>,
    watch_tx: Arc<tokio::sync::watch::Sender<u64>>,
    writer: Arc<std::sync::OnceLock<WritePool>>,
}

impl Default for CommitVisibilityFence {
    fn default() -> Self {
        let (watch_tx, _rx) = tokio::sync::watch::channel(0_u64);
        Self {
            generation: Arc::new(AtomicU64::new(0)),
            write_generation: Arc::new(AtomicU64::new(0)),
            watch_tx: Arc::new(watch_tx),
            writer: Arc::new(std::sync::OnceLock::new()),
        }
    }
}

impl CommitVisibilityFence {
    pub fn bind(&self, writer: WritePool) {
        let _ = self.writer.set(writer);
    }

    /// Current monotonically increasing commit-release generation.
    pub fn current_generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    /// Current monotonically increasing SQLite write-commit generation.
    ///
    /// Unlike [`Self::current_generation`], which advances on every `WritePool` release
    /// (including read-only `SELECT`s and maintenance `PRAGMA`s), this counter only advances
    /// when actual SQLite row mutations occurred on the writer connection.
    pub fn write_generation(&self) -> u64 {
        self.write_generation.load(Ordering::Acquire)
    }

    /// Record that a real SQLite write commit occurred on the writer connection.
    ///
    /// Invoked from SQLite's `sqlite3_commit_hook`, which fires strictly on real
    /// write transactions (never on read-only `SELECT`s, `PRAGMA`s, or rollbacks).
    pub fn record_write_commit(&self) -> u64 {
        self.write_generation.fetch_add(1, Ordering::AcqRel) + 1
    }

    /// Publish that the writer connection finished its commit and returned to [`WritePool`].
    ///
    /// Invoked lock-free from `WritePool`'s `after_release` hook.
    pub fn after_release(&self) -> u64 {
        let next = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        // `send` drops the value when no one is subscribed, leaving the next
        // `wait_for_commit` with a stale start generation that ends its wait early.
        self.watch_tx.send_replace(next);
        next
    }

    /// Wait lock-free until `after_release()` reaches at least `target_generation`
    /// (or the bound writer pool closes).
    pub async fn wait_until_visible(&self, target_generation: u64) {
        let mut rx = self.watch_tx.subscribe();
        if self.generation.load(Ordering::Acquire) >= target_generation || self.is_writer_closed() {
            return;
        }
        loop {
            if *rx.borrow_and_update() >= target_generation
                || self.generation.load(Ordering::Acquire) >= target_generation
                || self.is_writer_closed()
            {
                return;
            }
            match tokio::time::timeout(Duration::from_millis(50), rx.changed()).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) => return,
                Err(_) => {
                    if self.is_writer_closed() {
                        return;
                    }
                }
            }
        }
    }

    fn is_writer_closed(&self) -> bool {
        self.writer
            .get()
            .is_some_and(|writer| writer.as_pool().is_closed())
    }

    fn is_writer_idle_or_unbound(&self) -> bool {
        match self.writer.get() {
            None => true,
            Some(writer) => {
                let pool = writer.as_pool();
                pool.is_closed() || pool.num_idle() > 0
            }
        }
    }

    /// Lock-free wait until the currently active writer connection releases back
    /// to [`WritePool`] (never acquires `WritePool(1)`).
    pub async fn wait_for_commit(&self) {
        let mut rx = self.watch_tx.subscribe();
        let start_gen = *rx.borrow_and_update();
        if self.is_writer_idle_or_unbound() {
            return;
        }
        loop {
            if self.generation.load(Ordering::Acquire) > start_gen
                || self.is_writer_idle_or_unbound()
            {
                return;
            }
            match tokio::time::timeout(Duration::from_millis(5), rx.changed()).await {
                Ok(Ok(())) => {
                    let seen = *rx.borrow_and_update();
                    if seen > start_gen || self.is_writer_idle_or_unbound() {
                        return;
                    }
                }
                Ok(Err(_)) => return,
                Err(_) => {
                    // Safety wake in case a broken connection was closed instead of released.
                    if self.is_writer_idle_or_unbound() {
                        return;
                    }
                }
            }
        }
    }
}

const SQLITE_JOURNAL_SIZE_LIMIT_BYTES: &str = "16777216"; // 16 MiB
// Memory-mapped I/O accelerates reads on 64-bit Unix, but on Windows NTFS any
// active `MapViewOfFile` handle (including idle `ReadPool` connections) blocks
// `SetEndOfFile` truncation during `VACUUM` and `PRAGMA incremental_vacuum`.
// Explicitly keep `mmap_size = 0` on Windows.
#[cfg(all(target_pointer_width = "64", not(windows)))]
const SQLITE_MMAP_SIZE_BYTES: &str = "268435456"; // 256 MiB
#[cfg(windows)]
const SQLITE_MMAP_SIZE_BYTES: &str = "0";

const SQLITE_STATEMENT_CACHE_CAPACITY: usize = 512;

fn sqlite_write_connect_options(database_path: &Path) -> SqliteConnectOptions {
    // WAL lets readers (git-status polls, conversation detail) run concurrently
    // with the single writer connection (`WritePool(1)`).
    // Use a filesystem path rather than interpolating `sqlite://{native path}`:
    // Windows paths contain `:` and `\`, which URL parsers treat as a host.
    let options = SqliteConnectOptions::new()
        .filename(database_path)
        .create_if_missing(true)
        .foreign_keys(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .busy_timeout(Duration::from_secs(10))
        .statement_cache_capacity(SQLITE_STATEMENT_CACHE_CAPACITY)
        // Match Orca's 64 MiB page cache on the single writer connection to avoid
        // repeated disk re-reads on large DBs (especially on Windows where mmap_size=0).
        // `WalCheckpointOwner` executes `PRAGMA shrink_memory` after 30s idle.
        .pragma("cache_size", "-65536")
        .pragma("temp_store", "MEMORY")
        .pragma("journal_size_limit", SQLITE_JOURNAL_SIZE_LIMIT_BYTES)
        // Disable inline synchronous checkpoints on interactive commits; `WalCheckpointOwner`
        // performs non-blocking PASSIVE checkpoints on a dedicated maintenance connection.
        .pragma("wal_autocheckpoint", "0");
    #[cfg(any(target_pointer_width = "64", windows))]
    let options = options.pragma("mmap_size", SQLITE_MMAP_SIZE_BYTES);
    options
}

fn sqlite_read_connect_options(database_path: &Path) -> SqliteConnectOptions {
    let options = SqliteConnectOptions::new()
        .filename(database_path)
        .read_only(true)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(10))
        .statement_cache_capacity(SQLITE_STATEMENT_CACHE_CAPACITY)
        .pragma("cache_size", "-16000")
        .pragma("temp_store", "MEMORY")
        .pragma("query_only", "ON");
    #[cfg(any(target_pointer_width = "64", windows))]
    let options = options.pragma("mmap_size", SQLITE_MMAP_SIZE_BYTES);
    options
}

async fn install_write_commit_hook(
    conn: &mut SqliteConnection,
    fence: CommitVisibilityFence,
) -> Result<(), Error> {
    let mut handle = conn.lock_handle().await?;
    handle.set_commit_hook(move || {
        fence.record_write_commit();
        true
    });
    Ok(())
}

type AfterConnectHook = Arc<
    dyn for<'a> Fn(
            &'a mut SqliteConnection,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<(), Error>> + Send + 'a>,
        > + Send
        + Sync,
>;

#[derive(Clone)]
pub struct DBService {
    pub pool: Pool<Sqlite>,
    pub writer: WritePool,
    pub reader: ReadPool,
    commit_fence: CommitVisibilityFence,
    wal_owner: Option<Arc<WalCheckpointOwner>>,
}

impl DBService {
    pub fn writer(&self) -> &WritePool {
        &self.writer
    }

    pub fn reader(&self) -> &ReadPool {
        &self.reader
    }

    pub fn write_pool(&self) -> &Pool<Sqlite> {
        self.writer.as_pool()
    }

    pub fn read_pool(&self) -> &Pool<Sqlite> {
        self.reader.as_pool()
    }

    pub fn pool(&self) -> &Pool<Sqlite> {
        &self.pool
    }

    pub fn commit_fence(&self) -> &CommitVisibilityFence {
        &self.commit_fence
    }

    pub fn write_circuit_breaker(&self) -> &WriteCircuitBreaker {
        self.writer.circuit_breaker()
    }

    /// Spawn a dedicated Orca background WAL checkpoint owner bound to this `DBService`.
    pub fn spawn_wal_owner(&self, db_dir: Option<std::path::PathBuf>) -> WalCheckpointOwner {
        WalCheckpointOwner::spawn(self, db_dir, WalOwnerConfig::default())
    }

    /// Spawn a dedicated Orca background WAL checkpoint owner with explicit configuration.
    pub fn spawn_wal_owner_with_config(
        &self,
        db_dir: Option<std::path::PathBuf>,
        config: WalOwnerConfig,
    ) -> WalCheckpointOwner {
        WalCheckpointOwner::spawn(self, db_dir, config)
    }

    /// Snapshot telemetry from the attached background WAL owner (if file-backed).
    pub fn wal_owner_snapshot(&self) -> Option<WalOwnerSnapshot> {
        self.wal_owner.as_ref().map(|owner| owner.snapshot())
    }

    /// Close the read-only pool and stop the background WAL owner so neither idle reader
    /// connections nor the dedicated maintenance connection block `PRAGMA wal_checkpoint(TRUNCATE)`
    /// during graceful shutdown.
    pub async fn close_reader(&self) {
        if let Some(owner) = self.wal_owner.as_ref() {
            owner.shutdown().await;
        }
        self.reader.close().await;
    }

    /// Wrap an existing test pool into a `DBService` handle when a unit test constructs
    /// its own isolated SQLite schema.
    pub fn from_pool_for_tests(pool: Pool<Sqlite>) -> Self {
        let writer = WritePool::from_pool_for_tests(pool.clone());
        let commit_fence = CommitVisibilityFence::default();
        commit_fence.bind(writer.clone());
        Self {
            writer,
            reader: ReadPool(pool.clone()),
            pool,
            commit_fence,
            wal_owner: None,
        }
    }

    /// Create an isolated shared-memory `DBService` with full migrations, `PRAGMA foreign_keys = ON`,
    /// `WritePool(1)`, and a `ReadPool(4)` enforcing `query_only = ON` (`SQLITE_READONLY` on writes).
    pub async fn new_in_memory_for_tests() -> Result<DBService, Error> {
        use std::str::FromStr;

        let uri = format!(
            "sqlite:file:dimo_mem_{}?mode=memory&cache=shared",
            uuid::Uuid::new_v4().simple()
        );
        let commit_fence = CommitVisibilityFence::default();
        let fence_for_connect = commit_fence.clone();
        let fence_for_release = commit_fence.clone();
        let circuit_breaker = Arc::new(WriteCircuitBreaker::new());
        let write_options = SqliteConnectOptions::from_str(&uri)?
            .create_if_missing(true)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(10))
            .statement_cache_capacity(SQLITE_STATEMENT_CACHE_CAPACITY)
            .pragma("cache_size", "-4000")
            .pragma("temp_store", "MEMORY");
        let writer_pool = SqlitePoolOptions::new()
            .max_connections(1)
            .min_connections(1)
            .idle_timeout(None)
            .max_lifetime(None)
            .acquire_timeout(Duration::from_secs(30))
            .after_connect(move |conn, _meta| {
                let fence = fence_for_connect.clone();
                Box::pin(async move {
                    install_write_commit_hook(conn, fence).await?;
                    Ok(())
                })
            })
            .after_release(move |_conn, _meta| {
                fence_for_release.after_release();
                Box::pin(async { Ok(true) })
            })
            .connect_with(write_options)
            .await?;
        run_migrations(&writer_pool).await?;

        let read_options = SqliteConnectOptions::from_str(&uri)?
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(10))
            .statement_cache_capacity(SQLITE_STATEMENT_CACHE_CAPACITY)
            .pragma("cache_size", "-4000")
            .pragma("temp_store", "MEMORY")
            .pragma("query_only", "ON");
        let reader_pool = SqlitePoolOptions::new()
            .max_connections(4)
            .min_connections(1)
            .idle_timeout(None)
            .max_lifetime(None)
            .acquire_timeout(Duration::from_secs(30))
            .connect_with(read_options)
            .await?;

        let writer = WritePool::new(writer_pool.clone(), circuit_breaker);
        commit_fence.bind(writer.clone());

        Ok(DBService {
            pool: writer_pool,
            writer,
            reader: ReadPool(reader_pool),
            commit_fence,
            wal_owner: None,
        })
    }

    pub async fn new() -> Result<DBService, Error> {
        Self::new_at(asset_dir()).await
    }

    /// Open the canonical Dimo database beneath an explicit data directory.
    ///
    /// Headless and desktop composition roots use this same initializer so
    /// migrations and SQLite concurrency settings cannot drift by host.
    pub async fn new_at(data_dir: impl AsRef<std::path::Path>) -> Result<DBService, Error> {
        std::fs::create_dir_all(data_dir.as_ref()).map_err(Error::Io)?;
        Self::create_pools(
            data_dir.as_ref(),
            None::<fn(ReadPool, CommitVisibilityFence) -> AfterConnectHook>,
        )
        .await
    }

    /// Open `WritePool(1)` + `ReadPool(4)` at `data_dir` and build the writer-only
    /// `after_connect` hook from the freshly initialized [`ReadPool`] and
    /// [`CommitVisibilityFence`], eliminating any hidden third pool inside update hooks
    /// while ensuring hook queries only run after WAL commits are visible.
    pub async fn new_at_with_reader_hook<MakeHook, F>(
        data_dir: impl AsRef<std::path::Path>,
        make_hook: MakeHook,
    ) -> Result<DBService, Error>
    where
        MakeHook: FnOnce(ReadPool, CommitVisibilityFence) -> F,
        F: for<'a> Fn(
                &'a mut SqliteConnection,
            ) -> std::pin::Pin<
                Box<dyn std::future::Future<Output = Result<(), Error>> + Send + 'a>,
            > + Send
            + Sync
            + 'static,
    {
        std::fs::create_dir_all(data_dir.as_ref()).map_err(Error::Io)?;
        Self::create_pools(
            data_dir.as_ref(),
            Some(move |reader, commit_fence| {
                Arc::new(make_hook(reader, commit_fence)) as AfterConnectHook
            }),
        )
        .await
    }

    fn handle_startup_sqlite_error(data_dir: &Path, err: Error) -> Error {
        if is_sqlite_corrupt_error(&err) {
            let reason = err.to_string();
            match quarantine_corrupt_database(data_dir, &reason) {
                Ok(marker) => {
                    tracing::error!(
                        backup_path = ?marker.backup_path,
                        reason = %reason,
                        "SQLite database corruption detected; quarantined broken database safely"
                    );
                    return Error::Protocol(format!(
                        "DIMO_DB_CORRUPT_QUARANTINED: backup={} reason={reason}",
                        marker.backup_path.as_deref().unwrap_or("none")
                    ));
                }
                Err(io_err) => {
                    tracing::error!(
                        %io_err,
                        reason = %reason,
                        "Failed to quarantine corrupt SQLite database"
                    );
                }
            }
        } else if is_sqlite_full_error(&err) {
            let reason = err.to_string();
            let _ = write_disk_full_marker(data_dir, &reason);
            tracing::error!(
                reason = %reason,
                "SQLite disk full (SQLITE_FULL) detected during database startup"
            );
        }
        err
    }

    async fn create_pools<MakeHook>(
        data_dir: &Path,
        make_hook: Option<MakeHook>,
    ) -> Result<DBService, Error>
    where
        MakeHook: FnOnce(ReadPool, CommitVisibilityFence) -> AfterConnectHook,
    {
        let db_path = data_dir.join("db.sqlite");
        let write_options = sqlite_write_connect_options(&db_path);
        let read_options = sqlite_read_connect_options(&db_path);

        // Run migrations on an unhooked single connection first so `db.sqlite` exists
        // in WAL mode with the latest schema before opening `ReadPool(.read_only(true))`
        // or attaching update hooks to `WritePool`.
        let migration_pool = match SqlitePoolOptions::new()
            .max_connections(1)
            .min_connections(1)
            .acquire_timeout(Duration::from_secs(30))
            .connect_with(write_options.clone())
            .await
        {
            Ok(pool) => pool,
            Err(err) => return Err(Self::handle_startup_sqlite_error(data_dir, err)),
        };

        // Fast O(schema) validation before migrations to catch SQLITE_NOTADB / header corruption.
        if let Err(err) = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM sqlite_master")
            .fetch_one(&migration_pool)
            .await
        {
            migration_pool.close().await;
            return Err(Self::handle_startup_sqlite_error(data_dir, err));
        }

        if let Err(err) = run_migrations(&migration_pool).await {
            migration_pool.close().await;
            return Err(Self::handle_startup_sqlite_error(data_dir, err));
        }
        migration_pool.close().await;

        let reader_pool = SqlitePoolOptions::new()
            .max_connections(4)
            .min_connections(1)
            .idle_timeout(Duration::from_secs(30))
            .max_lifetime(None)
            .acquire_timeout(Duration::from_secs(30))
            .connect_with(read_options)
            .await?;
        let reader = ReadPool(reader_pool);
        let commit_fence = CommitVisibilityFence::default();
        let fence_for_connect = commit_fence.clone();
        let fence_for_release = commit_fence.clone();
        let circuit_breaker = Arc::new(WriteCircuitBreaker::new());

        let mut writer_builder = SqlitePoolOptions::new()
            .max_connections(1)
            .min_connections(1)
            .idle_timeout(Duration::from_secs(30))
            .max_lifetime(None)
            .acquire_timeout(Duration::from_secs(30))
            .after_release(move |_conn, _meta| {
                fence_for_release.after_release();
                Box::pin(async { Ok(true) })
            });

        if let Some(make_hook) = make_hook {
            let hook = make_hook(reader.clone(), commit_fence.clone());
            writer_builder = writer_builder.after_connect(move |conn, _meta| {
                let hook = hook.clone();
                let fence = fence_for_connect.clone();
                Box::pin(async move {
                    // Install the zero-overhead default write-commit tracker before any
                    // custom hook; custom hooks that replace `set_commit_hook` (e.g.
                    // `EventService::create_hook`) call `commit_fence.record_write_commit()`.
                    install_write_commit_hook(conn, fence.clone()).await?;
                    hook(conn).await?;
                    // If a previous writer connection was hard-closed instead of released,
                    // opening its replacement unblocks any visibility waiter.
                    fence.after_release();
                    Ok(())
                })
            });
        } else {
            writer_builder = writer_builder.after_connect(move |conn, _meta| {
                let fence = fence_for_connect.clone();
                Box::pin(async move {
                    install_write_commit_hook(conn, fence.clone()).await?;
                    fence.after_release();
                    Ok(())
                })
            });
        }

        let writer_pool = writer_builder.connect_with(write_options).await?;
        let writer = WritePool::new(writer_pool.clone(), circuit_breaker);
        commit_fence.bind(writer.clone());

        let mut service = DBService {
            pool: writer_pool,
            writer,
            reader,
            commit_fence,
            wal_owner: None,
        };
        let owner = service.spawn_wal_owner(Some(data_dir.to_path_buf()));
        service.wal_owner = Some(Arc::new(owner));

        Ok(service)
    }
}
