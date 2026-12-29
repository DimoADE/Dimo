use super::*;

pub fn derive_blocker(run: &GoogleSetupRunRecord) -> Option<GoogleSetupBlocker> {
    if run.state == GoogleSetupRunState::Done {
        return None;
    }

    if run.state == GoogleSetupRunState::Cancelled {
        return Some(GoogleSetupBlocker {
            kind: GoogleSetupBlockerKind::Stopped,
            step: current_active_step(run),
            detail: run.last_error.clone(),
            signed_in_email: run.connected_email.clone(),
            wanted_email: run.account.clone(),
            missing_services: Vec::new(),
            disabled_apis: Vec::new(),
            enable_url: None,
            client_id: run.client_id.clone(),
            actions: vec![
                GoogleSetupBlockerActionKind::Resume,
                GoogleSetupBlockerActionKind::StartOver,
            ],
        });
    }

    if run.state == GoogleSetupRunState::Failed {
        return Some(GoogleSetupBlocker {
            kind: GoogleSetupBlockerKind::Paused,
            step: current_active_step(run),
            detail: run.last_error.clone(),
            signed_in_email: run.connected_email.clone(),
            wanted_email: run.account.clone(),
            missing_services: Vec::new(),
            disabled_apis: Vec::new(),
            enable_url: None,
            client_id: run.client_id.clone(),
            actions: vec![
                GoogleSetupBlockerActionKind::Resume,
                GoogleSetupBlockerActionKind::StartOver,
            ],
        });
    }

    // Check key-gone error (invalid_client / deleted_client)
    if let Some(err) = run.last_error.as_deref() {
        let lower = err.to_ascii_lowercase();
        if lower.contains("invalid_client")
            || lower.contains("deleted_client")
            || lower.contains("oauth client was not found")
        {
            return Some(GoogleSetupBlocker {
                kind: GoogleSetupBlockerKind::KeyGone,
                step: Some(GoogleSetupStep::Connect),
                detail: Some(err.to_string()),
                signed_in_email: run.connected_email.clone(),
                wanted_email: run.account.clone(),
                missing_services: Vec::new(),
                disabled_apis: Vec::new(),
                enable_url: None,
                client_id: run.client_id.clone(),
                actions: vec![
                    GoogleSetupBlockerActionKind::RedoClient,
                    GoogleSetupBlockerActionKind::ImportKey,
                ],
            });
        }
    }

    let client_done = step_entry(run, GoogleSetupStep::Client)
        .is_some_and(|s| s.status == GoogleSetupStepStatus::Done);
    let connect_active = step_entry(run, GoogleSetupStep::Connect)
        .is_some_and(|s| !matches!(s.status, GoogleSetupStepStatus::Pending));

    if !run.has_client_key && (client_done || connect_active || run.key_missed) {
        return Some(GoogleSetupBlocker {
            kind: GoogleSetupBlockerKind::NoKey,
            step: Some(if client_done || connect_active {
                GoogleSetupStep::Connect
            } else {
                GoogleSetupStep::Client
            }),
            detail: None,
            signed_in_email: run.connected_email.clone(),
            wanted_email: run.account.clone(),
            missing_services: Vec::new(),
            disabled_apis: Vec::new(),
            enable_url: None,
            client_id: run.client_id.clone(),
            actions: vec![
                GoogleSetupBlockerActionKind::RedoClient,
                GoogleSetupBlockerActionKind::ImportKey,
            ],
        });
    }

    if let (Some(wanted_proj), Some(client_proj)) = (
        run.project_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty()),
        run.client_project_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty()),
    ) && !wanted_proj.eq_ignore_ascii_case(client_proj)
    {
        return Some(GoogleSetupBlocker {
            kind: GoogleSetupBlockerKind::KeyOtherProject,
            step: Some(GoogleSetupStep::Connect),
            detail: Some(format!(
                "Key belongs to project `{client_proj}`, expected `{wanted_proj}`."
            )),
            signed_in_email: run.connected_email.clone(),
            wanted_email: run.account.clone(),
            missing_services: Vec::new(),
            disabled_apis: Vec::new(),
            enable_url: None,
            client_id: run.client_id.clone(),
            actions: vec![
                GoogleSetupBlockerActionKind::RedoClient,
                GoogleSetupBlockerActionKind::ImportKey,
            ],
        });
    }

    if let (Some(wanted), Some(signed_in)) = (
        run.account
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty()),
        run.connected_email
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty()),
    ) && !wanted.eq_ignore_ascii_case(signed_in)
    {
        return Some(GoogleSetupBlocker {
            kind: GoogleSetupBlockerKind::OtherAccount,
            step: Some(GoogleSetupStep::Connect),
            detail: None,
            signed_in_email: Some(signed_in.to_string()),
            wanted_email: Some(wanted.to_string()),
            missing_services: Vec::new(),
            disabled_apis: Vec::new(),
            enable_url: None,
            client_id: run.client_id.clone(),
            actions: vec![
                GoogleSetupBlockerActionKind::KeepAccount,
                GoogleSetupBlockerActionKind::SignInWanted,
            ],
        });
    }

    // Evaluate live readiness probes across selected services (+ contacts).
    let relevant: Vec<&GoogleServiceReadiness> = run
        .readiness
        .iter()
        .filter(|r| is_service_selected_for_readiness(&run.services, &r.service))
        .collect();

    if relevant
        .iter()
        .any(|r| r.state == GoogleServiceReadinessState::SignedOut)
    {
        return Some(GoogleSetupBlocker {
            kind: GoogleSetupBlockerKind::SignedOut,
            step: Some(GoogleSetupStep::Connect),
            detail: relevant
                .iter()
                .find(|r| r.state == GoogleServiceReadinessState::SignedOut)
                .and_then(|r| r.detail.clone()),
            signed_in_email: run.connected_email.clone(),
            wanted_email: run.account.clone(),
            missing_services: Vec::new(),
            disabled_apis: Vec::new(),
            enable_url: None,
            client_id: run.client_id.clone(),
            actions: vec![GoogleSetupBlockerActionKind::SignInAgain],
        });
    }

    if relevant
        .iter()
        .any(|r| r.state == GoogleServiceReadinessState::AdminBlocked)
    {
        return Some(GoogleSetupBlocker {
            kind: GoogleSetupBlockerKind::AdminBlocked,
            step: Some(GoogleSetupStep::Connect),
            detail: relevant
                .iter()
                .find(|r| r.state == GoogleServiceReadinessState::AdminBlocked)
                .and_then(|r| r.detail.clone()),
            signed_in_email: run.connected_email.clone(),
            wanted_email: run.account.clone(),
            missing_services: Vec::new(),
            disabled_apis: Vec::new(),
            enable_url: None,
            client_id: run.client_id.clone(),
            actions: vec![
                GoogleSetupBlockerActionKind::CopyAdmin,
                GoogleSetupBlockerActionKind::Recheck,
            ],
        });
    }

    let api_off: Vec<&GoogleServiceReadiness> = relevant
        .iter()
        .copied()
        .filter(|r| r.state == GoogleServiceReadinessState::NotEnabled)
        .collect();
    if !api_off.is_empty() {
        let mut api_ids: Vec<&'static str> = Vec::new();
        let mut disabled_services: Vec<String> = Vec::new();
        for item in &api_off {
            disabled_services.push(item.service.clone());
            if let Some(id) = google_api_id_for_service(&item.service)
                && !api_ids.contains(&id)
            {
                api_ids.push(id);
            }
        }
        let enable_url = if !api_ids.is_empty() {
            Some(build_enable_apis_url(
                &api_ids,
                run.client_project_id
                    .as_deref()
                    .or(run.project_id.as_deref()),
            ))
        } else {
            api_off.iter().find_map(|r| r.enable_url.clone())
        };
        return Some(GoogleSetupBlocker {
            kind: GoogleSetupBlockerKind::ApiOff,
            step: Some(GoogleSetupStep::Connect),
            detail: api_off.first().and_then(|r| r.detail.clone()),
            signed_in_email: run.connected_email.clone(),
            wanted_email: run.account.clone(),
            missing_services: Vec::new(),
            disabled_apis: disabled_services,
            enable_url,
            client_id: run.client_id.clone(),
            actions: vec![
                GoogleSetupBlockerActionKind::OpenApi,
                GoogleSetupBlockerActionKind::Recheck,
            ],
        });
    }

    let missing_perm: Vec<String> = relevant
        .iter()
        .filter(|r| r.state == GoogleServiceReadinessState::NeedsPermission)
        .map(|r| r.service.clone())
        .collect();
    if !missing_perm.is_empty() {
        let has_any_ready = relevant.iter().any(|r| {
            r.state == GoogleServiceReadinessState::Ready
                && matches!(r.service.as_str(), "gmail" | "calendar" | "drive")
        });
        let mut actions = vec![GoogleSetupBlockerActionKind::AllowServices];
        if has_any_ready {
            actions.push(GoogleSetupBlockerActionKind::ContinueWithout);
        }
        return Some(GoogleSetupBlocker {
            kind: GoogleSetupBlockerKind::NeedsPermission,
            step: Some(GoogleSetupStep::Connect),
            detail: relevant
                .iter()
                .find(|r| r.state == GoogleServiceReadinessState::NeedsPermission)
                .and_then(|r| r.detail.clone()),
            signed_in_email: run.connected_email.clone(),
            wanted_email: run.account.clone(),
            missing_services: missing_perm,
            disabled_apis: Vec::new(),
            enable_url: None,
            client_id: run.client_id.clone(),
            actions,
        });
    }

    if let Some(failed) = relevant
        .iter()
        .find(|r| r.state == GoogleServiceReadinessState::CheckFailed)
    {
        return Some(GoogleSetupBlocker {
            kind: GoogleSetupBlockerKind::CheckFailed,
            step: Some(GoogleSetupStep::Connect),
            detail: failed.detail.clone(),
            signed_in_email: run.connected_email.clone(),
            wanted_email: run.account.clone(),
            missing_services: Vec::new(),
            disabled_apis: Vec::new(),
            enable_url: None,
            client_id: run.client_id.clone(),
            actions: vec![GoogleSetupBlockerActionKind::Recheck],
        });
    }

    if let Some(step) = run.person_step.or_else(|| {
        run.steps
            .iter()
            .find(|s| s.status == GoogleSetupStepStatus::NeedsUser)
            .map(|s| s.step)
    }) {
        return Some(GoogleSetupBlocker {
            kind: GoogleSetupBlockerKind::NeedsUser,
            step: Some(step),
            detail: step_entry(run, step).and_then(|s| s.note.clone()),
            signed_in_email: run.connected_email.clone(),
            wanted_email: run.account.clone(),
            missing_services: Vec::new(),
            disabled_apis: Vec::new(),
            enable_url: None,
            client_id: run.client_id.clone(),
            actions: Vec::new(),
        });
    }

    None
}

fn is_service_selected_for_readiness(selected: &[String], service: &str) -> bool {
    match service {
        "contacts" => true,
        "gmail" => selected.iter().any(|s| s == "gmail"),
        "calendar" => selected.iter().any(|s| s == "calendar"),
        "drive" | "docs" | "sheets" => selected.iter().any(|s| s == "drive"),
        _ => false,
    }
}
