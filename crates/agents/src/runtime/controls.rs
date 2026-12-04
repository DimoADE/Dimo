use uuid::Uuid;

use super::{AgentRuntime, ProbeNativeProviderControlsInput};
use crate::{
    AgentAutoApproveMode, AgentError, AgentResult, AgentSessionControlsSnapshot, AgentSessionId,
    state::AgentConnectionStatus,
};

impl AgentRuntime {
    /// Lightweight provider-level capability probe for dedicated native engines.
    ///
    /// Returns `Ok(Some(snapshot))` when the agent routes to a native engine that
    /// supports provider-level model probing without creating a temporary workspace
    /// directory or binding an ACP session. Returns `Ok(None)` for ACP-only agents,
    /// in-memory test runtimes (`driver_enabled == false`), or when ACP fallback is
    /// permitted after a pre-handshake native error.
    pub async fn probe_native_provider_controls(
        &self,
        input: ProbeNativeProviderControlsInput,
    ) -> AgentResult<Option<AgentSessionControlsSnapshot>> {
        if !self.driver_enabled {
            return Ok(None);
        }
        if input.launch_lock.agent_id != input.agent_id {
            return Err(AgentError::Runtime(
                "Installation lock does not match agent id".to_string(),
            ));
        }
        if !input.launch_lock.absolute_acp_program.is_absolute() {
            return Err(AgentError::Runtime(
                "Installation lock does not contain an absolute ACP program".to_string(),
            ));
        }

        let mode_env = input
            .env
            .get("DIMO_ENGINE_MODE")
            .cloned()
            .or_else(|| std::env::var("DIMO_ENGINE_MODE").ok());

        let Some(driver) = crate::engine::EngineRegistry::bundled().resolve_driver_for_agent(
            input.agent_id.as_str(),
            crate::engine::EngineRuntimePreference::NativeFirst,
            mode_env.as_deref(),
        ) else {
            return Ok(None);
        };

        let (launch_env, scrubbed_env_keys, _runtime_temp) =
            crate::manager::prepare_native_engine_launch_env(
                &input.agent_id,
                &input.launch_lock,
                &input.env,
                driver.as_ref(),
            )?;

        let auth = driver.resolve_auth(&launch_env);
        let provider_instance_id = launch_env
            .get("DIMO_PROVIDER_INSTANCE_ID")
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        let isolate_profile = launch_env
            .get("DIMO_ISOLATE_PROVIDER_PROFILE")
            .is_some_and(|value| value.trim() == "1");
        let working_dir = workspace_utils::path::get_dimo_temp_dir();
        let _ = std::fs::create_dir_all(&working_dir);

        let spec = crate::engine::EngineStartSpec {
            workspace_id: Uuid::nil(),
            working_dir,
            provider_instance_id,
            isolate_profile,
            auth,
            model: launch_env.get("DIMO_DEFAULT_MODEL").cloned(),
            config_overrides: serde_json::json!({}),
            env: launch_env,
            scrubbed_env_keys,
            additional_directories: Vec::new(),
            mcp_servers: serde_json::json!({}),
        };

        match driver.probe_models_for_provider(&spec).await {
            Ok(Some(models)) => {
                let snapshot = crate::engine::build_native_controls_snapshot(
                    driver.as_ref(),
                    &models,
                    &spec.env,
                    input.auto_approve_mode == AgentAutoApproveMode::Yolo,
                );
                Ok(Some(snapshot))
            }
            Ok(None) => Ok(None),
            Err(error) => Err(AgentError::Runtime(error.to_string())),
        }
    }

    /// Return the controls retained for a live session. Resume/prepare paths
    /// populate this snapshot from the concrete ACP session, allowing a caller
    /// to hydrate UI state without sending a prompt.
    pub async fn session_controls_snapshot(
        &self,
        session_id: AgentSessionId,
    ) -> AgentResult<AgentSessionControlsSnapshot> {
        let (connection_id, controls, live) = {
            let state = self.state.read().await;
            let session = state
                .sessions
                .get(&session_id)
                .ok_or_else(|| AgentError::SessionNotFound(session_id.to_string()))?;
            let live = state
                .connections
                .get(&session.snapshot.connection_id)
                .is_some_and(|connection| {
                    matches!(
                        connection.snapshot.status,
                        AgentConnectionStatus::Ready
                            | AgentConnectionStatus::Connecting
                            | AgentConnectionStatus::Recovering
                    )
                });
            (
                session.snapshot.connection_id,
                session.controls.clone(),
                live,
            )
        };
        if !live || !self.connection_manager.has_connection(connection_id).await {
            return Err(AgentError::ConnectionNotFound(connection_id.to_string()));
        }
        Ok(controls)
    }

    pub async fn retained_session_controls(
        &self,
        session_id: AgentSessionId,
    ) -> Option<AgentSessionControlsSnapshot> {
        self.state
            .read()
            .await
            .sessions
            .get(&session_id)
            .map(|session| session.controls.clone())
    }

    pub async fn session_auto_approve_mode(
        &self,
        session_id: AgentSessionId,
    ) -> Option<AgentAutoApproveMode> {
        let state = self.state.read().await;
        let conn_id = state.sessions.get(&session_id)?.snapshot.connection_id;
        state
            .connections
            .get(&conn_id)
            .map(|conn| conn.launch.auto_approve_mode)
    }

    /// Immediately switch the live session's mode. Mode is a Config Option
    /// category; the connection adapter chooses `session/set_mode` or
    /// `session/set_config_option`. Errors when the session has no live
    /// connection or a turn is in flight — callers then keep the choice as a
    /// next-turn override.
    pub async fn set_session_mode(
        &self,
        session_id: AgentSessionId,
        mode_id: impl Into<String>,
    ) -> AgentResult<AgentSessionControlsSnapshot> {
        let connection_id = {
            let state = self.state.read().await;
            state
                .sessions
                .get(&session_id)
                .map(|session| session.snapshot.connection_id)
        };
        let Some(connection_id) = connection_id else {
            return Err(AgentError::SessionNotFound(session_id.to_string()));
        };
        let controls = self
            .connection_manager
            .set_session_mode(connection_id, session_id, mode_id)
            .await?;
        if let Some(session) = self.state.write().await.sessions.get_mut(&session_id) {
            session.controls = controls.clone();
        }
        Ok(controls)
    }

    /// Immediately change one agent-advertised session config option
    /// (`session/set_config_option`, e.g. model or permission mode). Same
    /// resolution and in-flight-turn caveats as [`Self::set_session_mode`].
    pub async fn set_session_config_option(
        &self,
        session_id: AgentSessionId,
        key: impl Into<String>,
        value: serde_json::Value,
    ) -> AgentResult<AgentSessionControlsSnapshot> {
        let connection_id = {
            let state = self.state.read().await;
            state
                .sessions
                .get(&session_id)
                .map(|session| session.snapshot.connection_id)
        };
        let Some(connection_id) = connection_id else {
            return Err(AgentError::SessionNotFound(session_id.to_string()));
        };
        let controls = self
            .connection_manager
            .set_session_config_option(connection_id, session_id, key, value)
            .await?;
        if let Some(session) = self.state.write().await.sessions.get_mut(&session_id) {
            session.controls = controls.clone();
        }
        Ok(controls)
    }

    pub async fn goal_control(
        &self,
        session_id: AgentSessionId,
        action: impl Into<String>,
    ) -> AgentResult<crate::GoalControlReceipt> {
        let connection_id = {
            let state = self.state.read().await;
            state
                .sessions
                .get(&session_id)
                .map(|session| session.snapshot.connection_id)
        };
        let Some(connection_id) = connection_id else {
            return Err(AgentError::SessionNotFound(session_id.to_string()));
        };
        self.connection_manager
            .goal_control(connection_id, session_id, action)
            .await
    }

    pub async fn stop_async_task(
        &self,
        session_id: AgentSessionId,
        task_id: impl Into<String>,
    ) -> AgentResult<bool> {
        let connection_id = {
            let state = self.state.read().await;
            state
                .sessions
                .get(&session_id)
                .map(|session| session.snapshot.connection_id)
        };
        let Some(connection_id) = connection_id else {
            return Err(AgentError::SessionNotFound(session_id.to_string()));
        };
        self.connection_manager
            .stop_async_task(connection_id, session_id, task_id)
            .await
    }
}
