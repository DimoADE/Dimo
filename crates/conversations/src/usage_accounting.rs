//! Incremental protocol-usage read model (ADR-0075).
//!
//! Folded from `conversation_events.event_kind = "usage_updated"` so the
//! dashboard never replays the full event log. Token fields stay missing when
//! the Agent did not provide a breakdown. `context_used` is occupancy and is
//! never written into token totals.

use std::{
    collections::{HashMap, HashSet},
    sync::{
        Mutex as StdMutex, OnceLock,
        atomic::{AtomicBool, AtomicI64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use agents::conversation::{ConversationEvent, ConversationUsage, SessionStats, TurnUsage};
use db::models::{
    conversation::DbConversationSummary,
    conversation_usage::{
        ConversationUsageAttributionRow, ConversationUsageSnapshotRecord, StaleUsageEventRow,
    },
    vendor_usage::{
        VendorUsageFileRecord, VendorUsageFileUpdate, VendorUsageSessionRecord,
        apply_vendor_usage_scan,
    },
};
use services::services::usage::{
    ProjectUsageProviderStatus, ProjectUsageSessionSummary, ProjectUsageSourcedTokens,
    ProjectUsageStatistics, ProjectUsageTokenCounts, VENDOR_USAGE_SCAN_GENERATION, VendorLogRoots,
    VendorLogUsage, align_vendor_usage, build_project_usage_statistics, scan_changed_vendor_logs,
};
use sqlx::{SqliteConnection, SqlitePool};
use uuid::Uuid;

/// Minimum interval between automatic background vendor transcript rescans.
pub const VENDOR_SYNC_COOLDOWN_MS: i64 = 30_000;

static VENDOR_SYNC: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static LAST_VENDOR_SYNC_MS: AtomicI64 = AtomicI64::new(0);
static VENDOR_SYNC_IN_FLIGHT: AtomicBool = AtomicBool::new(false);
static LAST_PROVIDER_STATUS: OnceLock<StdMutex<Vec<ProjectUsageProviderStatus>>> = OnceLock::new();
const MAX_CHECKED_MISSING_MODEL_SESSIONS: usize = 1024;

static CHECKED_MISSING_MODEL_SESSIONS: OnceLock<StdMutex<HashMap<Uuid, (i64, u64)>>> =
    OnceLock::new();
static CHECKED_MISSING_MODEL_TICK: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(1);

fn last_provider_status_cache() -> &'static StdMutex<Vec<ProjectUsageProviderStatus>> {
    LAST_PROVIDER_STATUS.get_or_init(|| StdMutex::new(Vec::new()))
}

fn checked_missing_model_sessions() -> &'static StdMutex<HashMap<Uuid, (i64, u64)>> {
    CHECKED_MISSING_MODEL_SESSIONS.get_or_init(|| StdMutex::new(HashMap::new()))
}

fn insert_checked_missing_model_session(
    checked: &mut HashMap<Uuid, (i64, u64)>,
    id: Uuid,
    max_seq: i64,
) {
    if !checked.contains_key(&id) && checked.len() >= MAX_CHECKED_MISSING_MODEL_SESSIONS {
        while checked.len() >= MAX_CHECKED_MISSING_MODEL_SESSIONS {
            let Some(oldest_id) = checked
                .iter()
                .min_by_key(|(_, (_, tick))| *tick)
                .map(|(k, _)| *k)
            else {
                break;
            };
            checked.remove(&oldest_id);
        }
    }
    let tick = CHECKED_MISSING_MODEL_TICK.fetch_add(1, Ordering::Relaxed);
    checked.insert(id, (max_seq, tick));
}

struct VendorSyncInFlightGuard;

impl Drop for VendorSyncInFlightGuard {
    fn drop(&mut self) {
        VENDOR_SYNC_IN_FLIGHT.store(false, Ordering::Release);
    }
}

pub async fn apply_usage_updated(
    conn: &mut SqliteConnection,
    conversation_id: Uuid,
    turn_id: Option<Uuid>,
    sequence: i64,
    usage: &ConversationUsage,
    occurred_at: chrono::DateTime<chrono::Utc>,
) -> Result<(), sqlx::Error> {
    let existing = ConversationUsageSnapshotRecord::find(&mut *conn, conversation_id).await?;
    if existing
        .as_ref()
        .is_some_and(|row| sequence <= row.last_sequence)
    {
        return Ok(());
    }

    let prev_turn_usage = if let Some(tid) = turn_id
        && has_provided_tokens(usage)
    {
        latest_prior_turn_token_usage(&mut *conn, conversation_id, tid, sequence).await?
    } else {
        None
    };

    let next = merge_usage_snapshot_with_prev(
        existing,
        conversation_id,
        sequence,
        usage,
        prev_turn_usage.as_ref(),
        occurred_at,
    );
    ConversationUsageSnapshotRecord::upsert(conn, &next).await
}

async fn latest_prior_turn_token_usage(
    conn: &mut SqliteConnection,
    conversation_id: Uuid,
    turn_id: Uuid,
    before_sequence: i64,
) -> Result<Option<ConversationUsage>, sqlx::Error> {
    use futures::TryStreamExt;
    let mut rows = sqlx::query_scalar::<_, String>(
        r#"SELECT normalized_json
           FROM conversation_events
           WHERE conversation_id = ?
             AND turn_id = ?
             AND event_kind = 'usage_updated'
             AND sequence < ?
           ORDER BY sequence DESC"#,
    )
    .bind(conversation_id)
    .bind(turn_id)
    .bind(before_sequence)
    .fetch(&mut *conn);

    while let Some(json) = rows.try_next().await? {
        if let Some(usage) = usage_from_normalized_json(&json)
            && has_provided_tokens(&usage)
        {
            return Ok(Some(usage));
        }
    }
    Ok(None)
}

fn has_provided_tokens(usage: &ConversationUsage) -> bool {
    usage.input_tokens > 0
        || usage.output_tokens > 0
        || usage.cache_creation_input_tokens > 0
        || usage.cache_read_input_tokens > 0
}

pub async fn catch_up_usage_snapshots(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let pending = StaleUsageEventRow::list_pending(pool).await?;
    let unchecked_missing_models = list_unchecked_missing_model_sessions(pool).await?;
    if pending.is_empty() && unchecked_missing_models.is_empty() {
        return Ok(());
    }

    let mut conn = pool.acquire().await?;
    for row in pending {
        let Some(usage) = usage_from_normalized_json(&row.normalized_json) else {
            continue;
        };
        apply_usage_updated(
            &mut conn,
            row.conversation_id,
            row.turn_id,
            row.sequence,
            &usage,
            row.created_at,
        )
        .await?;
        DbConversationSummary::update_cached_model_on_connection(
            &mut conn,
            row.conversation_id,
            usage.model.as_deref(),
        )
        .await?;
    }
    if !unchecked_missing_models.is_empty() {
        backfill_missing_session_models(&mut conn, &unchecked_missing_models).await?;
    }
    Ok(())
}

#[derive(sqlx::FromRow)]
struct SessionModelBackfillRow {
    conversation_id: Uuid,
    normalized_json: String,
}

async fn list_unchecked_missing_model_sessions(
    pool: &SqlitePool,
) -> Result<Vec<(Uuid, i64)>, sqlx::Error> {
    let missing: Vec<(Uuid, i64)> = sqlx::query_as(
        r#"SELECT s.id,
                  COALESCE(
                      (SELECT MAX(e.sequence)
                       FROM conversation_events e
                       WHERE e.conversation_id = s.id),
                      0
                  ) AS max_sequence
           FROM sessions s
           WHERE s.deleted_at IS NULL
             AND (s.model IS NULL OR trim(s.model) = '')"#,
    )
    .fetch_all(pool)
    .await?;

    if missing.is_empty() {
        return Ok(Vec::new());
    }

    let checked = checked_missing_model_sessions()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    Ok(missing
        .into_iter()
        .filter(|(id, max_seq)| checked.get(id).map(|(seq, _)| *seq) != Some(*max_seq))
        .collect())
}

/// Historical sessions often have occupancy-only `usage_updated` events and a
/// NULL `sessions.model`. The model id usually arrived on
/// `session_config_options_updated`; fold the latest one so the dashboard
/// does not group those sessions as `unprovided`.
async fn backfill_missing_session_models(
    conn: &mut SqliteConnection,
    candidates: &[(Uuid, i64)],
) -> Result<(), sqlx::Error> {
    if candidates.is_empty() {
        return Ok(());
    }

    let rows = sqlx::query_as::<_, SessionModelBackfillRow>(
        r#"SELECT e.conversation_id, e.normalized_json
           FROM sessions s
           INNER JOIN conversation_events e
               ON e.conversation_id = s.id
              AND e.event_kind = 'session_config_options_updated'
           WHERE s.deleted_at IS NULL
             AND (s.model IS NULL OR trim(s.model) = '')
           ORDER BY e.conversation_id, e.sequence DESC"#,
    )
    .fetch_all(&mut *conn)
    .await?;

    let mut filled = HashSet::new();
    for row in rows {
        if !filled.insert(row.conversation_id) {
            continue;
        }
        let Some(model) = model_from_normalized_json(&row.normalized_json) else {
            filled.remove(&row.conversation_id);
            continue;
        };
        DbConversationSummary::update_cached_model_on_connection(
            conn,
            row.conversation_id,
            Some(&model),
        )
        .await?;
    }

    let mut checked = checked_missing_model_sessions()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    for &(id, max_seq) in candidates {
        if filled.contains(&id) {
            checked.remove(&id);
        } else {
            insert_checked_missing_model_session(&mut checked, id, max_seq);
        }
    }
    Ok(())
}

fn model_from_normalized_json(normalized_json: &str) -> Option<String> {
    let event: ConversationEvent = serde_json::from_str(normalized_json).ok()?;
    match event {
        ConversationEvent::UsageUpdated { usage } => usage
            .model
            .as_deref()
            .map(str::trim)
            .filter(|model| !model.is_empty())
            .map(ToOwned::to_owned),
        ConversationEvent::SessionConfigOptionsUpdated { options } => {
            agents::model_id_from_config_options(&options)
        }
        _ => None,
    }
}

fn usage_from_normalized_json(normalized_json: &str) -> Option<ConversationUsage> {
    let event: ConversationEvent = serde_json::from_str(normalized_json).ok()?;
    match event {
        ConversationEvent::UsageUpdated { usage } => Some(usage),
        _ => None,
    }
}

#[cfg(test)]
fn merge_usage_snapshot(
    existing: Option<ConversationUsageSnapshotRecord>,
    conversation_id: Uuid,
    sequence: i64,
    usage: &ConversationUsage,
    occurred_at: chrono::DateTime<chrono::Utc>,
) -> ConversationUsageSnapshotRecord {
    merge_usage_snapshot_with_prev(
        existing,
        conversation_id,
        sequence,
        usage,
        None,
        occurred_at,
    )
}

fn merge_usage_snapshot_with_prev(
    existing: Option<ConversationUsageSnapshotRecord>,
    conversation_id: Uuid,
    sequence: i64,
    usage: &ConversationUsage,
    prev_turn_usage: Option<&ConversationUsage>,
    occurred_at: chrono::DateTime<chrono::Utc>,
) -> ConversationUsageSnapshotRecord {
    let tokens_provided = has_provided_tokens(usage);

    let (input, output, cache_write, cache_read, total) = if tokens_provided {
        let prev_input = prev_turn_usage
            .and_then(|u| i64::try_from(u.input_tokens).ok())
            .unwrap_or(0);
        let prev_output = prev_turn_usage
            .and_then(|u| i64::try_from(u.output_tokens).ok())
            .unwrap_or(0);
        let prev_cache_write = prev_turn_usage
            .and_then(|u| i64::try_from(u.cache_creation_input_tokens).ok())
            .unwrap_or(0);
        let prev_cache_read = prev_turn_usage
            .and_then(|u| i64::try_from(u.cache_read_input_tokens).ok())
            .unwrap_or(0);

        let delta_input = i64::try_from(usage.input_tokens)
            .unwrap_or(i64::MAX)
            .saturating_sub(prev_input);
        let delta_output = i64::try_from(usage.output_tokens)
            .unwrap_or(i64::MAX)
            .saturating_sub(prev_output);
        let delta_cache_write = i64::try_from(usage.cache_creation_input_tokens)
            .unwrap_or(i64::MAX)
            .saturating_sub(prev_cache_write);
        let delta_cache_read = i64::try_from(usage.cache_read_input_tokens)
            .unwrap_or(i64::MAX)
            .saturating_sub(prev_cache_read);

        let input = existing
            .as_ref()
            .and_then(|row| row.protocol_input_tokens)
            .unwrap_or(0)
            .saturating_add(delta_input)
            .max(0);
        let output = existing
            .as_ref()
            .and_then(|row| row.protocol_output_tokens)
            .unwrap_or(0)
            .saturating_add(delta_output)
            .max(0);
        let cache_write = existing
            .as_ref()
            .and_then(|row| row.protocol_cache_write_tokens)
            .unwrap_or(0)
            .saturating_add(delta_cache_write)
            .max(0);
        let cache_read = existing
            .as_ref()
            .and_then(|row| row.protocol_cache_read_tokens)
            .unwrap_or(0)
            .saturating_add(delta_cache_read)
            .max(0);
        (
            Some(input),
            Some(output),
            Some(cache_write),
            Some(cache_read),
            Some(
                input
                    .saturating_add(output)
                    .saturating_add(cache_write)
                    .saturating_add(cache_read),
            ),
        )
    } else {
        (
            existing.as_ref().and_then(|row| row.protocol_input_tokens),
            existing.as_ref().and_then(|row| row.protocol_output_tokens),
            existing
                .as_ref()
                .and_then(|row| row.protocol_cache_write_tokens),
            existing
                .as_ref()
                .and_then(|row| row.protocol_cache_read_tokens),
            existing.as_ref().and_then(|row| row.protocol_total_tokens),
        )
    };

    ConversationUsageSnapshotRecord {
        conversation_id,
        last_sequence: sequence,
        protocol_input_tokens: input,
        protocol_output_tokens: output,
        protocol_cache_write_tokens: cache_write,
        protocol_cache_read_tokens: cache_read,
        protocol_total_tokens: total,
        context_used: usage
            .context_used
            .filter(|used| *used > 0)
            .and_then(|used| i64::try_from(used).ok())
            .or_else(|| existing.as_ref().and_then(|row| row.context_used)),
        context_window_max: usage
            .context_window_max
            .filter(|limit| *limit > 0)
            .and_then(|limit| i64::try_from(limit).ok())
            .or_else(|| existing.as_ref().and_then(|row| row.context_window_max)),
        protocol_cost_amount: usage
            .cost_amount
            .or_else(|| existing.as_ref().and_then(|row| row.protocol_cost_amount)),
        protocol_cost_currency: usage.cost_currency.clone().or_else(|| {
            existing
                .as_ref()
                .and_then(|row| row.protocol_cost_currency.clone())
        }),
        model: usage
            .model
            .as_deref()
            .map(str::trim)
            .filter(|model| !model.is_empty())
            .map(ToOwned::to_owned)
            .or_else(|| existing.as_ref().and_then(|row| row.model.clone())),
        last_usage_at: Some(occurred_at.to_rfc3339()),
    }
}

/// Prefer the usage snapshot when it reports more protocol spend than the
/// transcript rollup. Occupancy on the snapshot is not copied into the token
/// total. Transcript duration and context-window fields stay as they are.
pub fn session_stats_with_usage_snapshot(
    transcript: Option<SessionStats>,
    snapshot: Option<&ConversationUsageSnapshotRecord>,
) -> Option<SessionStats> {
    let Some(snapshot) = snapshot else {
        return transcript;
    };
    let input = nonneg_i64(snapshot.protocol_input_tokens);
    let output = nonneg_i64(snapshot.protocol_output_tokens);
    let cache_write = nonneg_i64(snapshot.protocol_cache_write_tokens);
    let cache_read = nonneg_i64(snapshot.protocol_cache_read_tokens);
    let snapshot_total = input
        .saturating_add(output)
        .saturating_add(cache_write)
        .saturating_add(cache_read);
    if snapshot_total == 0 {
        return transcript;
    }
    let transcript_total = transcript
        .as_ref()
        .and_then(|stats| stats.total_tokens)
        .unwrap_or(0);
    if transcript_total >= snapshot_total {
        return transcript;
    }
    let mut stats = transcript.unwrap_or_default();
    stats.total_usage = Some(TurnUsage {
        input_tokens: input,
        output_tokens: output,
        cache_creation_input_tokens: cache_write,
        cache_read_input_tokens: cache_read,
        ..TurnUsage::default()
    });
    stats.total_tokens = Some(snapshot_total);
    Some(stats)
}

fn nonneg_i64(value: Option<i64>) -> u64 {
    value
        .and_then(|number| u64::try_from(number).ok())
        .unwrap_or(0)
}

fn datetime_to_ms(value: chrono::DateTime<chrono::Utc>) -> i64 {
    value.timestamp_millis()
}

pub fn attributed_sessions_from_rows(
    rows: Vec<ConversationUsageAttributionRow>,
    cutoff_time: i64,
) -> Vec<ProjectUsageSessionSummary> {
    rows.into_iter()
        .filter(|row| cutoff_time <= 0 || datetime_to_ms(row.session_updated_at) >= cutoff_time)
        .map(|row| {
            let protocol = match (
                row.protocol_input_tokens,
                row.protocol_output_tokens,
                row.protocol_cache_write_tokens,
                row.protocol_cache_read_tokens,
                row.protocol_total_tokens,
            ) {
                (None, None, None, None, None) => None,
                (input, output, cache_write, cache_read, total) => Some(ProjectUsageTokenCounts {
                    input_tokens: input,
                    output_tokens: output,
                    cache_write_tokens: cache_write,
                    cache_read_tokens: cache_read,
                    total_tokens: total,
                }),
            };
            let timestamp = row
                .last_usage_at
                .as_deref()
                .and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
                .map(|value| value.timestamp_millis())
                .unwrap_or_else(|| datetime_to_ms(row.session_updated_at));
            ProjectUsageSessionSummary {
                session_id: row.session_id.to_string(),
                workspace_id: row.workspace_id.to_string(),
                folder: row.container_ref,
                agent_id: row.agent_id,
                timestamp,
                model: row.snapshot_model.or(row.model),
                tokens: ProjectUsageSourcedTokens {
                    protocol,
                    vendor_log: None,
                    sources_disagree: false,
                },
                context_used: row.context_used,
                context_window_max: row.context_window_max,
                cost: row.protocol_cost_amount,
                summary: row.session_name,
                external_session_id: row.external_session_id,
                turns: None,
            }
        })
        .collect()
}

pub async fn assemble_project_usage_statistics(
    pool: &SqlitePool,
    scope: String,
    project_id: String,
    project_name: String,
    project_uuid: Option<Uuid>,
    cutoff_time: i64,
    now_ms: i64,
) -> Result<ProjectUsageStatistics, sqlx::Error> {
    let (provider_status, _) =
        tokio::try_join!(sync_vendor_usage_logs(pool), catch_up_usage_snapshots(pool),)?;
    assemble_statistics_from_db(
        pool,
        scope,
        project_id,
        project_name,
        project_uuid,
        cutoff_time,
        now_ms,
        provider_status,
    )
    .await
}

/// Serve usage statistics immediately from SQLite when cached vendor rows exist
/// (or a scan already ran in this process), returning `needs_background_sync` so
/// the caller can refresh vendor logs asynchronously without blocking the UI.
///
/// Cold databases with no cached vendor files and no prior scan in this process
/// fall back to synchronous assembly so the first-ever load is complete.
pub async fn assemble_project_usage_statistics_cached(
    pool: &SqlitePool,
    scope: String,
    project_id: String,
    project_name: String,
    project_uuid: Option<Uuid>,
    cutoff_time: i64,
    now_ms: i64,
) -> Result<(ProjectUsageStatistics, bool), sqlx::Error> {
    let has_cached_vendor_files = VendorUsageFileRecord::has_any(pool).await?;
    let last_sync_ms = LAST_VENDOR_SYNC_MS.load(Ordering::Acquire);

    if !has_cached_vendor_files && last_sync_ms == 0 {
        let stats = assemble_project_usage_statistics(
            pool,
            scope,
            project_id,
            project_name,
            project_uuid,
            cutoff_time,
            now_ms,
        )
        .await?;
        return Ok((stats, false));
    }

    catch_up_usage_snapshots(pool).await?;
    let provider_status = cached_provider_status(pool).await?;
    let stats = assemble_statistics_from_db(
        pool,
        scope,
        project_id,
        project_name,
        project_uuid,
        cutoff_time,
        now_ms,
        provider_status,
    )
    .await?;

    let stale = last_sync_ms == 0 || now_ms.saturating_sub(last_sync_ms) >= VENDOR_SYNC_COOLDOWN_MS;
    let needs_background_sync = stale && !VENDOR_SYNC_IN_FLIGHT.load(Ordering::Acquire);
    Ok((stats, needs_background_sync))
}

#[allow(clippy::too_many_arguments)]
async fn assemble_statistics_from_db(
    pool: &SqlitePool,
    scope: String,
    project_id: String,
    project_name: String,
    project_uuid: Option<Uuid>,
    cutoff_time: i64,
    now_ms: i64,
    provider_status: Vec<ProjectUsageProviderStatus>,
) -> Result<ProjectUsageStatistics, sqlx::Error> {
    let (vendor_logs, rows) = tokio::try_join!(
        load_vendor_usage_logs(pool, cutoff_time),
        ConversationUsageSnapshotRecord::list_attributed(pool, project_uuid, cutoff_time),
    )?;
    let mut sessions = attributed_sessions_from_rows(rows, cutoff_time);
    let unattributed_vendor_sessions = align_vendor_usage(&mut sessions, &vendor_logs);
    sessions.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
    Ok(build_project_usage_statistics(
        scope,
        project_id,
        project_name,
        sessions,
        provider_status,
        unattributed_vendor_sessions,
        now_ms,
    ))
}

async fn cached_provider_status(
    pool: &SqlitePool,
) -> Result<Vec<ProjectUsageProviderStatus>, sqlx::Error> {
    {
        let cached = last_provider_status_cache()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !cached.is_empty() {
            return Ok(cached.clone());
        }
    }

    let counts = VendorUsageSessionRecord::count_by_provider(pool).await?;
    Ok(counts
        .into_iter()
        .map(|(provider, sessions_scanned)| ProjectUsageProviderStatus {
            provider,
            success: true,
            error: None,
            sessions_scanned,
        })
        .collect())
}

fn record_vendor_sync_completion(provider_status: &[ProjectUsageProviderStatus]) {
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;
    LAST_VENDOR_SYNC_MS.store(now_ms, Ordering::Release);
    let mut cached = last_provider_status_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *cached = provider_status.to_vec();
}

pub async fn sync_vendor_usage_logs(
    pool: &SqlitePool,
) -> Result<Vec<ProjectUsageProviderStatus>, sqlx::Error> {
    VENDOR_SYNC_IN_FLIGHT.store(true, Ordering::Release);
    let _in_flight = VendorSyncInFlightGuard;
    let (provider_status, _) =
        sync_vendor_usage_logs_with_roots_changed(pool, VendorLogRoots::local()).await?;
    record_vendor_sync_completion(&provider_status);
    Ok(provider_status)
}

/// Run a deduplicated background vendor log sync. Returns `Ok(true)` if any
/// vendor usage rows changed in SQLite, or `Ok(false)` when another sync is
/// already running or no files changed.
pub async fn sync_vendor_usage_logs_if_changed(pool: &SqlitePool) -> Result<bool, sqlx::Error> {
    if VENDOR_SYNC_IN_FLIGHT
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Ok(false);
    }
    let _in_flight = VendorSyncInFlightGuard;
    let (provider_status, changed) =
        sync_vendor_usage_logs_with_roots_changed(pool, VendorLogRoots::local()).await?;
    record_vendor_sync_completion(&provider_status);
    Ok(changed)
}

pub async fn sync_vendor_usage_logs_with_roots(
    pool: &SqlitePool,
    roots: VendorLogRoots,
) -> Result<Vec<ProjectUsageProviderStatus>, sqlx::Error> {
    let (provider_status, _) = sync_vendor_usage_logs_with_roots_changed(pool, roots).await?;
    Ok(provider_status)
}

async fn sync_vendor_usage_logs_with_roots_changed(
    pool: &SqlitePool,
    roots: VendorLogRoots,
) -> Result<(Vec<ProjectUsageProviderStatus>, bool), sqlx::Error> {
    let _guard = VENDOR_SYNC.lock().await;
    let known = VendorUsageFileRecord::list(pool).await?;
    let known_map: HashMap<String, (i64, i64)> = known
        .into_iter()
        .filter(|row| row.generation == VENDOR_USAGE_SCAN_GENERATION)
        .map(|row| (row.path, (row.mtime_ms, row.size)))
        .collect();
    let scan = tokio::task::spawn_blocking(move || scan_changed_vendor_logs(&roots, &known_map))
        .await
        .map_err(|error| sqlx::Error::Protocol(error.to_string()))?;
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;
    let updates: Vec<VendorUsageFileUpdate> = scan
        .updates
        .into_iter()
        .map(|update| VendorUsageFileUpdate {
            path: update.path,
            provider: update.provider,
            mtime_ms: update.mtime_ms,
            size: update.size,
            generation: VENDOR_USAGE_SCAN_GENERATION,
            session: update.session.map(|session| VendorUsageSessionRecord {
                provider: session.provider,
                external_session_id: session.external_session_id,
                source_path: String::new(),
                timestamp: session.timestamp,
                model: (!session.model.is_empty()).then_some(session.model),
                input_tokens: session.tokens.input_tokens,
                output_tokens: session.tokens.output_tokens,
                cache_write_tokens: session.tokens.cache_write_tokens,
                cache_read_tokens: session.tokens.cache_read_tokens,
                total_tokens: session.tokens.total_tokens,
                cost: session.cost,
                summary: session.summary,
                scanned_at_ms: now_ms,
                turns: session.turns,
            }),
        })
        .collect();
    let changed = apply_vendor_usage_scan(
        pool,
        &updates,
        &scan.live_paths,
        &scan.successful_providers,
        now_ms,
    )
    .await?;

    let counts: HashMap<String, i64> = VendorUsageSessionRecord::count_by_provider(pool)
        .await?
        .into_iter()
        .collect();
    let mut provider_status = scan.provider_status;
    for status in &mut provider_status {
        if status.success {
            status.sessions_scanned = counts.get(&status.provider).copied().unwrap_or(0);
        }
    }
    Ok((provider_status, changed))
}

async fn load_vendor_usage_logs(
    pool: &SqlitePool,
    cutoff_time: i64,
) -> Result<Vec<VendorLogUsage>, sqlx::Error> {
    Ok(VendorUsageSessionRecord::list_since(pool, cutoff_time)
        .await?
        .into_iter()
        .map(|row| VendorLogUsage {
            external_session_id: row.external_session_id,
            timestamp: row.timestamp,
            model: row.model.unwrap_or_default(),
            tokens: ProjectUsageTokenCounts {
                input_tokens: row.input_tokens,
                output_tokens: row.output_tokens,
                cache_write_tokens: row.cache_write_tokens,
                cache_read_tokens: row.cache_read_tokens,
                total_tokens: row.total_tokens,
            },
            cost: row.cost,
            summary: row.summary,
            provider: row.provider,
            turns: row.turns,
        })
        .collect())
}

#[cfg(test)]
#[path = "usage_accounting_tests.rs"]
mod usage_accounting_tests;
