use super::*;

#[cfg(test)]
mod tests {
    use agents::conversation::ConversationUsage;
    use chrono::Utc;

    use super::*;

    fn usage(
        input: u64,
        output: u64,
        cache_write: u64,
        cache_read: u64,
        context_used: Option<u64>,
    ) -> ConversationUsage {
        ConversationUsage {
            input_tokens: input,
            output_tokens: output,
            cache_creation_input_tokens: cache_write,
            cache_read_input_tokens: cache_read,
            context_used,
            context_window_max: Some(200_000),
            ..ConversationUsage::default()
        }
    }

    #[test]
    fn occupancy_only_update_leaves_tokens_missing() {
        let next = merge_usage_snapshot(
            None,
            Uuid::nil(),
            4,
            &usage(0, 0, 0, 0, Some(12_000)),
            Utc::now(),
        );

        assert_eq!(next.protocol_input_tokens, None);
        assert_eq!(next.protocol_total_tokens, None);
        assert_eq!(next.context_used, Some(12_000));
        assert_eq!(next.context_window_max, Some(200_000));
    }

    #[test]
    fn snapshot_spend_overlays_a_smaller_transcript_total() {
        let snapshot = ConversationUsageSnapshotRecord {
            conversation_id: Uuid::nil(),
            last_sequence: 8,
            protocol_input_tokens: Some(20),
            protocol_output_tokens: Some(10),
            protocol_cache_write_tokens: Some(0),
            protocol_cache_read_tokens: Some(70),
            protocol_total_tokens: Some(100),
            context_used: Some(50_000),
            context_window_max: Some(200_000),
            protocol_cost_amount: None,
            protocol_cost_currency: None,
            model: Some("grok-4.6".into()),
            last_usage_at: None,
        };
        let transcript = SessionStats {
            total_tokens: Some(10),
            total_duration_ms: 25,
            context_window_used_tokens: Some(9_000),
            context_window_max_tokens: Some(128_000),
            context_window_usage_percent: Some(7.0),
            ..SessionStats::default()
        };
        let overlaid = session_stats_with_usage_snapshot(Some(transcript.clone()), Some(&snapshot))
            .expect("stats");
        assert_eq!(overlaid.total_tokens, Some(100));
        assert_eq!(overlaid.total_duration_ms, 25);
        assert_eq!(overlaid.context_window_used_tokens, Some(9_000));
        let usage = overlaid.total_usage.expect("buckets");
        assert_eq!(usage.input_tokens, 20);
        assert_eq!(usage.cache_read_input_tokens, 70);
        assert_eq!(usage.context_used, None);

        let larger = SessionStats {
            total_tokens: Some(150),
            total_duration_ms: 25,
            ..SessionStats::default()
        };
        assert_eq!(
            session_stats_with_usage_snapshot(Some(larger.clone()), Some(&snapshot))
                .expect("kept")
                .total_tokens,
            Some(150)
        );
        assert!(session_stats_with_usage_snapshot(Some(transcript), None).is_some());
    }

    #[test]
    fn token_totals_never_include_context_used() {
        let next = merge_usage_snapshot(
            None,
            Uuid::nil(),
            8,
            &usage(10, 6, 2, 4, Some(99_000)),
            Utc::now(),
        );

        assert_eq!(next.protocol_total_tokens, Some(22));
        assert_eq!(next.context_used, Some(99_000));
        assert_ne!(next.protocol_total_tokens, next.context_used);
    }

    #[test]
    fn per_prompt_token_updates_accumulate_and_keep_model() {
        let first = merge_usage_snapshot(
            None,
            Uuid::nil(),
            1,
            &ConversationUsage {
                input_tokens: 29_214,
                output_tokens: 1_652,
                cache_creation_input_tokens: 0,
                cache_read_input_tokens: 56_960,
                context_used: Some(12_000),
                context_window_max: Some(500_000),
                model: Some("grok-4.6".into()),
                ..ConversationUsage::default()
            },
            Utc::now(),
        );
        let next = merge_usage_snapshot(
            Some(first),
            Uuid::nil(),
            2,
            &ConversationUsage {
                input_tokens: 30_777,
                output_tokens: 6_224,
                cache_creation_input_tokens: 0,
                cache_read_input_tokens: 167_680,
                context_used: Some(40_000),
                context_window_max: Some(500_000),
                model: Some("grok-4.6".into()),
                ..ConversationUsage::default()
            },
            Utc::now(),
        );

        assert_eq!(next.protocol_input_tokens, Some(59_991));
        assert_eq!(next.protocol_output_tokens, Some(7_876));
        assert_eq!(next.protocol_cache_read_tokens, Some(224_640));
        assert_eq!(next.protocol_total_tokens, Some(292_507));
        assert_eq!(next.model.as_deref(), Some("grok-4.6"));
        assert_eq!(next.context_used, Some(40_000));
    }

    #[test]
    fn occupancy_only_update_records_model_without_inventing_tokens() {
        let next = merge_usage_snapshot(
            None,
            Uuid::nil(),
            3,
            &ConversationUsage {
                context_used: Some(18_658),
                context_window_max: Some(500_000),
                model: Some("grok-4.6".into()),
                ..ConversationUsage::default()
            },
            Utc::now(),
        );

        assert_eq!(next.protocol_total_tokens, None);
        assert_eq!(next.model.as_deref(), Some("grok-4.6"));
        assert_eq!(next.context_used, Some(18_658));
    }

    #[test]
    fn later_occupancy_keeps_previously_provided_tokens() {
        let first =
            merge_usage_snapshot(None, Uuid::nil(), 1, &usage(20, 10, 0, 0, None), Utc::now());
        let next = merge_usage_snapshot(
            Some(first),
            Uuid::nil(),
            2,
            &usage(0, 0, 0, 0, Some(8_000)),
            Utc::now(),
        );

        assert_eq!(next.protocol_input_tokens, Some(20));
        assert_eq!(next.protocol_output_tokens, Some(10));
        assert_eq!(next.protocol_total_tokens, Some(30));
        assert_eq!(next.context_used, Some(8_000));
    }

    #[test]
    fn attributed_rows_keep_missing_tokens_and_workspace_identity() {
        let row = ConversationUsageAttributionRow {
            session_id: Uuid::nil(),
            workspace_id: Uuid::from_u128(2),
            project_id: Uuid::from_u128(3),
            container_ref: Some("/repo/.worktrees/feature".to_string()),
            agent_id: Some("kimi".to_string()),
            model: None,
            external_session_id: Some("acp-1".to_string()),
            session_name: Some("Ask".to_string()),
            session_created_at: Utc::now(),
            session_updated_at: Utc::now(),
            protocol_input_tokens: None,
            protocol_output_tokens: None,
            protocol_cache_write_tokens: None,
            protocol_cache_read_tokens: None,
            protocol_total_tokens: None,
            context_used: Some(12_000),
            context_window_max: Some(200_000),
            protocol_cost_amount: None,
            protocol_cost_currency: None,
            snapshot_model: None,
            last_usage_at: None,
        };

        let sessions = attributed_sessions_from_rows(vec![row], 0);
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].workspace_id, Uuid::from_u128(2).to_string());
        assert_eq!(sessions[0].tokens.protocol, None);
        assert_eq!(sessions[0].context_used, Some(12_000));
        assert_eq!(sessions[0].cost, None);
        assert_eq!(sessions[0].model, None);
    }

    #[test]
    fn attributed_rows_prefer_snapshot_model_over_session_model() {
        let row = ConversationUsageAttributionRow {
            session_id: Uuid::nil(),
            workspace_id: Uuid::from_u128(2),
            project_id: Uuid::from_u128(3),
            container_ref: Some("/repo".to_string()),
            agent_id: Some("grok".to_string()),
            model: Some("stale".to_string()),
            external_session_id: Some("acp-1".to_string()),
            session_name: Some("Ask".to_string()),
            session_created_at: Utc::now(),
            session_updated_at: Utc::now(),
            protocol_input_tokens: Some(10),
            protocol_output_tokens: Some(4),
            protocol_cache_write_tokens: Some(0),
            protocol_cache_read_tokens: Some(2),
            protocol_total_tokens: Some(16),
            context_used: Some(12_000),
            context_window_max: Some(500_000),
            protocol_cost_amount: None,
            protocol_cost_currency: None,
            snapshot_model: Some("grok-4.6".to_string()),
            last_usage_at: None,
        };

        let sessions = attributed_sessions_from_rows(vec![row], 0);
        assert_eq!(sessions[0].model.as_deref(), Some("grok-4.6"));
        assert_eq!(sessions[0].agent_id.as_deref(), Some("grok"));
    }
}

#[cfg(test)]
mod vendor_sync_tests {
    use std::str::FromStr;

    use db::models::vendor_usage::{VendorUsageFileRecord, VendorUsageSessionRecord};
    use sqlx::{
        SqlitePool,
        sqlite::{SqliteConnectOptions, SqlitePoolOptions},
    };

    use super::*;

    async fn pool() -> SqlitePool {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .unwrap()
            .foreign_keys(false);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .unwrap();
        sqlx::migrate!("../db/migrations").run(&pool).await.unwrap();
        sqlx::query("PRAGMA foreign_keys = OFF")
            .execute(&pool)
            .await
            .unwrap();
        pool
    }

    #[tokio::test]
    async fn vendor_sync_persists_sessions_and_skips_unchanged_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let sessions_dir = dir.path().join("sessions");
        std::fs::create_dir_all(&sessions_dir).expect("sessions dir");
        let path = sessions_dir.join("rollout.jsonl");
        std::fs::write(
            &path,
            r#"{"timestamp":"2026-08-31T14:23:27Z","type":"session_meta","payload":{"session_id":"persist-1"}}
{"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":10,"cached_input_tokens":0,"output_tokens":5}}}}
"#,
        )
        .expect("write");

        let pool = pool().await;
        let roots = VendorLogRoots {
            codex_sessions: Some(sessions_dir),
            ..VendorLogRoots::default()
        };
        let first = sync_vendor_usage_logs_with_roots(&pool, roots.clone())
            .await
            .expect("sync");
        let stored = VendorUsageSessionRecord::list_all(&pool)
            .await
            .expect("list");
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].external_session_id, "persist-1");
        assert_eq!(stored[0].total_tokens, Some(15));
        assert_eq!(
            first
                .iter()
                .find(|status| status.provider == "codex")
                .map(|status| status.sessions_scanned),
            Some(1)
        );

        let second = sync_vendor_usage_logs_with_roots(&pool, roots)
            .await
            .expect("second sync");
        assert_eq!(
            VendorUsageSessionRecord::list_all(&pool)
                .await
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            second
                .iter()
                .find(|status| status.provider == "codex")
                .map(|status| status.sessions_scanned),
            Some(1)
        );
    }

    #[tokio::test]
    async fn vendor_sync_does_not_force_reread_stale_grok_rows() {
        let dir = tempfile::tempdir().expect("tempdir");
        let session_dir = dir
            .path()
            .join("sessions")
            .join("%2Fproj")
            .join("019f96d5-aaaa-bbbb-cccc-ddddeeee0001");
        std::fs::create_dir_all(&session_dir).expect("session dir");
        std::fs::write(
            session_dir.join("summary.json"),
            r#"{"current_model_id":"grok-4.6","generated_title":"Fix usage"}"#,
        )
        .expect("summary");
        std::fs::write(
            session_dir.join("updates.jsonl"),
            concat!(
                r#"{"method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"turn_completed","usage":{"inputTokens":10,"outputTokens":2}}},"timestamp":1783584019}"#,
                "\n"
            ),
        )
        .expect("updates");

        let pool = pool().await;
        let roots = VendorLogRoots {
            grok_sessions: Some(dir.path().join("sessions")),
            ..VendorLogRoots::default()
        };
        sync_vendor_usage_logs_with_roots(&pool, roots.clone())
            .await
            .expect("first sync");
        let first = VendorUsageFileRecord::list(&pool).await.expect("files");
        assert_eq!(first.len(), 1);
        let first_scanned_at = first[0].scanned_at_ms;

        sqlx::query(
            r#"UPDATE vendor_usage_sessions
               SET cost = NULL,
                   total_tokens = NULL,
                   external_session_id = 'grok-session-id-longer-than-thirty-six-chars'"#,
        )
        .execute(&pool)
        .await
        .expect("stale grok row");

        sync_vendor_usage_logs_with_roots(&pool, roots)
            .await
            .expect("second sync");
        let second = VendorUsageFileRecord::list(&pool).await.expect("files");
        assert_eq!(second[0].scanned_at_ms, first_scanned_at);
        let stored = VendorUsageSessionRecord::list_all(&pool)
            .await
            .expect("sessions");
        assert_eq!(
            stored[0].external_session_id,
            "grok-session-id-longer-than-thirty-six-chars"
        );
        assert!(stored[0].cost.is_none());
        assert!(stored[0].total_tokens.is_none());
    }

    async fn insert_session(pool: &SqlitePool, id: Uuid) {
        sqlx::query(
            r#"INSERT INTO sessions (id, workspace_id, status)
               VALUES (?, ?, 'todo')"#,
        )
        .bind(id)
        .bind(Uuid::new_v4())
        .execute(pool)
        .await
        .expect("session");
    }

    async fn insert_event(
        pool: &SqlitePool,
        conversation_id: Uuid,
        sequence: i64,
        event: ConversationEvent,
    ) {
        let kind = match &event {
            ConversationEvent::UsageUpdated { .. } => "usage_updated",
            ConversationEvent::SessionConfigOptionsUpdated { .. } => {
                "session_config_options_updated"
            }
            _ => "raw_diagnostic_recorded",
        };
        let json = serde_json::to_string(&event).expect("json");
        sqlx::query(
            r#"INSERT INTO conversation_events (
                   id, conversation_id, sequence, source, event_kind, event_version, normalized_json
               ) VALUES (?, ?, ?, 'acp', ?, 1, ?)"#,
        )
        .bind(Uuid::new_v4())
        .bind(conversation_id)
        .bind(sequence)
        .bind(kind)
        .bind(json)
        .execute(pool)
        .await
        .expect("event");
    }

    #[tokio::test]
    async fn catch_up_folds_pending_usage_and_caches_model() {
        let pool = pool().await;
        let conversation_id = Uuid::from_u128(42);
        insert_session(&pool, conversation_id).await;
        insert_event(
            &pool,
            conversation_id,
            1,
            ConversationEvent::UsageUpdated {
                usage: ConversationUsage {
                    input_tokens: 29_214,
                    output_tokens: 1_652,
                    cache_creation_input_tokens: 0,
                    cache_read_input_tokens: 56_960,
                    context_used: Some(18_658),
                    context_window_max: Some(500_000),
                    model: Some("grok-4.6".into()),
                    ..ConversationUsage::default()
                },
            },
        )
        .await;

        catch_up_usage_snapshots(&pool).await.expect("catch up");

        let snapshot = ConversationUsageSnapshotRecord::find(&pool, conversation_id)
            .await
            .expect("find")
            .expect("snapshot");
        assert_eq!(snapshot.protocol_input_tokens, Some(29_214));
        assert_eq!(snapshot.protocol_total_tokens, Some(87_826));
        assert_eq!(snapshot.model.as_deref(), Some("grok-4.6"));

        let session = DbConversationSummary::find_by_id(&pool, conversation_id)
            .await
            .expect("session")
            .expect("exists");
        assert_eq!(session.model.as_deref(), Some("grok-4.6"));
    }

    #[tokio::test]
    async fn catch_up_backfills_session_model_from_config_options() {
        let pool = pool().await;
        let conversation_id = Uuid::from_u128(43);
        insert_session(&pool, conversation_id).await;
        insert_event(
            &pool,
            conversation_id,
            1,
            ConversationEvent::SessionConfigOptionsUpdated {
                options: vec![agents::AgentSessionConfigOption {
                    key: "model".into(),
                    label: "Model".into(),
                    description: None,
                    category: Some("model".into()),
                    value: Some(serde_json::json!("grok-4.6")),
                    choices: Vec::new(),
                    dependency: None,
                }],
            },
        )
        .await;

        catch_up_usage_snapshots(&pool).await.expect("catch up");

        let session = DbConversationSummary::find_by_id(&pool, conversation_id)
            .await
            .expect("session")
            .expect("exists");
        assert_eq!(session.model.as_deref(), Some("grok-4.6"));
    }

    #[tokio::test]
    async fn multiple_cumulative_usage_events_in_same_turn_do_not_multiply_tokens() {
        let pool = pool().await;
        let conversation_id = Uuid::from_u128(44);
        let turn1 = Uuid::from_u128(101);
        let turn2 = Uuid::from_u128(102);
        insert_session(&pool, conversation_id).await;

        let insert_turn_usage = |seq: i64, turn_id: Uuid, input: u64, output: u64| {
            let pool = pool.clone();
            async move {
                let event = ConversationEvent::UsageUpdated {
                    usage: ConversationUsage {
                        input_tokens: input,
                        output_tokens: output,
                        cache_creation_input_tokens: 0,
                        cache_read_input_tokens: 0,
                        context_used: Some(input + output),
                        context_window_max: Some(200_000),
                        model: Some("claude-sonnet-4-6".into()),
                        ..ConversationUsage::default()
                    },
                };
                let json = serde_json::to_string(&event).expect("json");
                sqlx::query(
                    r#"INSERT INTO conversation_events (
                           id, conversation_id, turn_id, sequence, source, event_kind, event_version, normalized_json
                       ) VALUES (?, ?, ?, ?, 'acp', 'usage_updated', 1, ?)"#,
                )
                .bind(Uuid::new_v4())
                .bind(conversation_id)
                .bind(turn_id)
                .bind(seq)
                .bind(json)
                .execute(&pool)
                .await
                .expect("insert turn usage event");
            }
        };

        // Turn 1 emits three cumulative streaming usage samples (100/10 -> 100/25 -> 100/40).
        insert_turn_usage(1, turn1, 100, 10).await;
        insert_turn_usage(2, turn1, 100, 25).await;
        insert_turn_usage(3, turn1, 100, 40).await;
        // Turn 2 emits two cumulative streaming usage samples (150/20 -> 150/50).
        insert_turn_usage(4, turn2, 150, 20).await;
        insert_turn_usage(5, turn2, 150, 50).await;

        catch_up_usage_snapshots(&pool).await.expect("catch up");

        let snapshot = ConversationUsageSnapshotRecord::find(&pool, conversation_id)
            .await
            .expect("find")
            .expect("snapshot");
        assert_eq!(snapshot.protocol_input_tokens, Some(250));
        assert_eq!(snapshot.protocol_output_tokens, Some(90));
        assert_eq!(snapshot.protocol_total_tokens, Some(340));
    }

    #[tokio::test]
    async fn cached_assembly_serves_warm_db_immediately_and_signals_background_sync() {
        let dir = tempfile::tempdir().expect("tempdir");
        let sessions_dir = dir.path().join("sessions");
        std::fs::create_dir_all(&sessions_dir).expect("sessions dir");
        std::fs::write(
            sessions_dir.join("rollout.jsonl"),
            r#"{"timestamp":"2026-08-31T14:23:27Z","type":"session_meta","payload":{"session_id":"cached-1"}}
{"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":20,"cached_input_tokens":0,"output_tokens":10}}}}
"#,
        )
        .expect("write");

        let pool = pool().await;
        let roots = VendorLogRoots {
            codex_sessions: Some(sessions_dir),
            ..VendorLogRoots::default()
        };
        let (_, changed_first) = sync_vendor_usage_logs_with_roots_changed(&pool, roots.clone())
            .await
            .expect("first sync");
        assert!(changed_first);
        let (_, changed_second) = sync_vendor_usage_logs_with_roots_changed(&pool, roots)
            .await
            .expect("second sync");
        assert!(!changed_second);

        // Simulate a cold process with a warm SQLite database (no sync in this process yet).
        LAST_VENDOR_SYNC_MS.store(0, Ordering::Release);
        {
            let mut cached = last_provider_status_cache()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            cached.clear();
        }

        let now_ms = 2_000_000_000_000_i64;
        let (stats, needs_bg) = assemble_project_usage_statistics_cached(
            &pool,
            "global".to_string(),
            "global".to_string(),
            "全局".to_string(),
            None,
            0,
            now_ms,
        )
        .await
        .expect("cached assembly");

        assert!(
            needs_bg,
            "warm DB with stale sync should request background refresh"
        );
        assert_eq!(stats.unattributed_vendor_sessions, 1);
        assert!(
            stats
                .provider_status
                .iter()
                .any(|s| s.provider == "codex" && s.sessions_scanned == 1)
        );

        // Within cooldown window, no background refresh should be requested.
        LAST_VENDOR_SYNC_MS.store(now_ms - 1_000, Ordering::Release);
        let (_, needs_bg_within_cooldown) = assemble_project_usage_statistics_cached(
            &pool,
            "global".to_string(),
            "global".to_string(),
            "全局".to_string(),
            None,
            0,
            now_ms,
        )
        .await
        .expect("cached assembly within cooldown");
        assert!(!needs_bg_within_cooldown);
    }

    #[tokio::test]
    async fn catch_up_skips_unchanged_unbackfillable_session_until_new_event_arrives() {
        let pool = pool().await;
        let conversation_id = Uuid::new_v4();
        insert_session(&pool, conversation_id).await;

        catch_up_usage_snapshots(&pool)
            .await
            .expect("first catch up");
        assert!(
            list_unchecked_missing_model_sessions(&pool)
                .await
                .expect("list")
                .is_empty(),
            "unbackfillable session at seq 0 should be cached"
        );

        // Once a new event with a model config arrives, max_sequence changes and it is re-checked.
        insert_event(
            &pool,
            conversation_id,
            1,
            ConversationEvent::SessionConfigOptionsUpdated {
                options: vec![agents::AgentSessionConfigOption {
                    key: "model".into(),
                    label: "Model".into(),
                    description: None,
                    category: Some("model".into()),
                    value: Some(serde_json::json!("claude-sonnet-4-6")),
                    choices: Vec::new(),
                    dependency: None,
                }],
            },
        )
        .await;

        catch_up_usage_snapshots(&pool)
            .await
            .expect("second catch up");
        let session = DbConversationSummary::find_by_id(&pool, conversation_id)
            .await
            .expect("session")
            .expect("exists");
        assert_eq!(session.model.as_deref(), Some("claude-sonnet-4-6"));
    }

    #[test]
    fn checked_missing_model_sessions_evicts_oldest_when_exceeding_cap() {
        let mut map = HashMap::new();
        let first = Uuid::new_v4();
        insert_checked_missing_model_session(&mut map, first, 1);
        for i in 0..(MAX_CHECKED_MISSING_MODEL_SESSIONS + 32) {
            insert_checked_missing_model_session(&mut map, Uuid::new_v4(), i as i64);
        }
        assert_eq!(map.len(), MAX_CHECKED_MISSING_MODEL_SESSIONS);
        assert!(
            !map.contains_key(&first),
            "oldest entry must be evicted once cap is exceeded"
        );
    }
}

