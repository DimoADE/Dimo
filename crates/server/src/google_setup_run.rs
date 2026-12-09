//! Orca-aligned Google Cloud + OAuth guided setup state machine, console deep links,
//! downloaded `client_secret_*.json` importer, and 12-state blocker derivation.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    str::FromStr,
    time::SystemTime,
};

use api_types::bot_v2::{
    GoogleAccountKind, GoogleServiceReadiness, GoogleServiceReadinessState, GoogleSetupActor,
    GoogleSetupAnswerRecord, GoogleSetupBlocker, GoogleSetupBlockerActionKind,
    GoogleSetupBlockerKind, GoogleSetupCardEntry, GoogleSetupCardKind, GoogleSetupMode,
    GoogleSetupRunRecord, GoogleSetupRunState, GoogleSetupStep, GoogleSetupStepEntry,
    GoogleSetupStepStatus,
};
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

/// Maximum allowed size of an imported Google OAuth client JSON file (64 KiB, matching Orca).
pub const MAX_GOOGLE_CLIENT_JSON_BYTES: usize = 65_536;

/// Parsed credentials extracted from a downloaded Google Cloud `client_secret_*.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedGoogleClientKey {
    pub client_id: String,
    pub client_secret: String,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub token_uri: Option<String>,
    /// `"installed"` (Desktop App) or `"web"`.
    pub client_type: String,
}

/// Result of applying a user card answer or Bot control command to a [`GoogleSetupRunRecord`].
#[derive(Debug, Clone, Default)]
pub struct RunMutationOutcome {
    /// Optional concise wake-up message to send to the Bot Coordinator so it acts immediately.
    pub bot_wake_message: Option<String>,
    /// Whether the caller should scan `~/Downloads` for a newly downloaded `client_secret*.json`.
    pub should_scan_downloads: bool,
    /// Whether the caller should trigger live Google API readiness checks.
    pub should_check_readiness: bool,
    /// Whether the linked connector offer should be dismissed.
    pub should_dismiss_offer: bool,
}

/// Returns Google API service IDs required for the selected user-facing services.
/// Contacts (`people.googleapis.com`) is always enabled so the Bot can look up people by name.
pub fn google_api_ids_for_services(services: &[String]) -> Vec<&'static str> {
    let mut apis: Vec<&'static str> = vec!["people.googleapis.com"];
    for service in services {
        match service.trim().to_ascii_lowercase().as_str() {
            "gmail" => {
                if !apis.contains(&"gmail.googleapis.com") {
                    apis.push("gmail.googleapis.com");
                }
            }
            "calendar" => {
                if !apis.contains(&"calendar-json.googleapis.com") {
                    apis.push("calendar-json.googleapis.com");
                }
            }
            "drive" => {
                for id in [
                    "drive.googleapis.com",
                    "docs.googleapis.com",
                    "sheets.googleapis.com",
                ] {
                    if !apis.contains(&id) {
                        apis.push(id);
                    }
                }
            }
            "docs" => {
                if !apis.contains(&"docs.googleapis.com") {
                    apis.push("docs.googleapis.com");
                }
            }
            "sheets" => {
                if !apis.contains(&"sheets.googleapis.com") {
                    apis.push("sheets.googleapis.com");
                }
            }
            _ => {}
        }
    }
    apis
}

/// Maps a single Google service name (`gmail`, `calendar`, `drive`, `docs`, `sheets`, `contacts`)
/// to its Google Cloud API identifier for 1-click `enableflow` links.
pub fn google_api_id_for_service(service: &str) -> Option<&'static str> {
    match service.trim().to_ascii_lowercase().as_str() {
        "gmail" => Some("gmail.googleapis.com"),
        "calendar" => Some("calendar-json.googleapis.com"),
        "drive" => Some("drive.googleapis.com"),
        "docs" => Some("docs.googleapis.com"),
        "sheets" => Some("sheets.googleapis.com"),
        "contacts" => Some("people.googleapis.com"),
        _ => None,
    }
}

/// Builds the exact 1-click Google Cloud Console `enableflow` URL for a list of API IDs.
pub fn build_enable_apis_url(api_ids: &[&str], project_id: Option<&str>) -> String {
    let joined = api_ids.join(",");
    match project_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(project) => format!(
            "https://console.cloud.google.com/apis/enableflow?apiid={joined}&project={project}"
        ),
        None => format!("https://console.cloud.google.com/apis/enableflow?apiid={joined}"),
    }
}

/// Returns the exact Google Cloud Console deep-link URL for a given setup step.
pub fn console_url_for_step(
    step: GoogleSetupStep,
    project_id: Option<&str>,
    services: &[String],
) -> String {
    let project_suffix = project_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|id| format!("?project={id}"))
        .unwrap_or_default();
    match step {
        GoogleSetupStep::Account => "https://console.cloud.google.com/".to_string(),
        GoogleSetupStep::Project => "https://console.cloud.google.com/projectcreate".to_string(),
        GoogleSetupStep::Apis => {
            let api_ids = google_api_ids_for_services(services);
            build_enable_apis_url(&api_ids, project_id)
        }
        GoogleSetupStep::Branding => {
            format!("https://console.cloud.google.com/auth/overview{project_suffix}")
        }
        GoogleSetupStep::Links => {
            format!("https://console.cloud.google.com/auth/branding{project_suffix}")
        }
        GoogleSetupStep::Publish => {
            format!("https://console.cloud.google.com/auth/audience{project_suffix}")
        }
        GoogleSetupStep::Client => {
            format!("https://console.cloud.google.com/auth/clients/create{project_suffix}")
        }
        GoogleSetupStep::Connect => {
            format!("https://console.cloud.google.com/auth/clients{project_suffix}")
        }
    }
}

/// Infers whether a Google email address is a personal Gmail account or a Workspace (work) account.
pub fn infer_account_kind(email: &str) -> GoogleAccountKind {
    let lower = email.trim().to_ascii_lowercase();
    if lower.ends_with("@gmail.com") || lower.ends_with("@googlemail.com") {
        GoogleAccountKind::Personal
    } else {
        GoogleAccountKind::Work
    }
}

/// Normalizes Google service choices into canonical order (`gmail`, `calendar`, `drive`).
pub fn normalize_google_services(raw: &[String]) -> Vec<String> {
    let mut set = BTreeSet::new();
    for item in raw {
        match item.trim().to_ascii_lowercase().as_str() {
            "gmail" => {
                set.insert("gmail");
            }
            "calendar" => {
                set.insert("calendar");
            }
            "drive" | "docs" | "sheets" => {
                set.insert("drive");
            }
            _ => {}
        }
    }
    let mut ordered = Vec::new();
    for canonical in ["gmail", "calendar", "drive"] {
        if set.contains(canonical) {
            ordered.push(canonical.to_string());
        }
    }
    if ordered.is_empty() {
        ordered.push("gmail".to_string());
    }
    ordered
}

/// Parses and validates a Google Cloud OAuth `client_secret_*.json` payload (`installed` or `web`).
pub fn parse_google_client_json(raw: &str) -> Result<ParsedGoogleClientKey, String> {
    if raw.len() > MAX_GOOGLE_CLIENT_JSON_BYTES {
        return Err("This file is too large to be a Google OAuth client JSON file (limit 64 KB).".to_string());
    }
    let parsed: Value = serde_json::from_str(raw.trim())
        .map_err(|_| "Could not parse JSON. Please select a valid Google OAuth client_secret_*.json file.".to_string())?;
    let obj = parsed
        .as_object()
        .ok_or_else(|| "Google OAuth key file must contain a JSON object.".to_string())?;

    let (client_type, inner) = if let Some(installed) = obj.get("installed").and_then(Value::as_object) {
        ("installed", installed)
    } else if let Some(web) = obj.get("web").and_then(Value::as_object) {
        ("web", web)
    } else if obj.get("client_id").is_some() {
        ("installed", obj)
    } else {
        return Err(
            "JSON file does not contain an `installed` (Desktop App) or `web` OAuth client section."
                .to_string(),
        );
    };

    let client_id = inner
        .get("client_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Missing `client_id` in Google OAuth JSON file.".to_string())?
        .to_string();
    let client_secret = inner
        .get("client_secret")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Missing `client_secret` in Google OAuth JSON file.".to_string())?
        .to_string();
    let project_id = inner
        .get("project_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let token_uri = inner
        .get("token_uri")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    Ok(ParsedGoogleClientKey {
        client_id,
        client_secret,
        project_id,
        token_uri,
        client_type: client_type.to_string(),
    })
}

/// Resolves the current user's Downloads directory in a cross-platform way.
pub fn user_downloads_dir() -> Option<PathBuf> {
    if let Some(dir) = dirs::download_dir()
        && dir.is_dir()
    {
        return Some(dir);
    }
    if let Some(home) = dirs::home_dir() {
        let fallback = home.join("Downloads");
        if fallback.is_dir() {
            return Some(fallback);
        }
    }
    None
}

/// Scans `downloads_dir` for the most recently downloaded valid Google OAuth `client_secret*.json`
/// created/modified after `since` (with a small clock skew tolerance).
pub fn find_downloaded_google_client_key(
    downloads_dir: &Path,
    since: Option<DateTime<Utc>>,
    preferred_project_id: Option<&str>,
) -> Option<(PathBuf, ParsedGoogleClientKey)> {
    let entries = std::fs::read_dir(downloads_dir).ok()?;
    let cutoff = since.map(|ts| ts - ChronoDuration::minutes(5));
    let mut candidates: Vec<(bool, bool, SystemTime, PathBuf, ParsedGoogleClientKey)> = Vec::new();

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        if !ext.eq_ignore_ascii_case("json") {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.len() as usize > MAX_GOOGLE_CLIENT_JSON_BYTES || meta.len() == 0 {
            continue;
        }
        let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        if let Some(cutoff_dt) = cutoff {
            let modified_dt: DateTime<Utc> = modified.into();
            if modified_dt < cutoff_dt {
                continue;
            }
        }
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(parsed) = parse_google_client_json(&raw) else {
            continue;
        };

        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let matches_project = preferred_project_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_some_and(|wanted| parsed.project_id.as_deref() == Some(wanted));
        let looks_like_client_secret = file_name.starts_with("client_secret");
        candidates.push((matches_project, looks_like_client_secret, modified, path, parsed));
    }

    candidates.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| b.2.cmp(&a.2))
    });
    candidates
        .into_iter()
        .next()
        .map(|(_, _, _, path, parsed)| (path, parsed))
}

/// Creates a brand-new `GoogleSetupRunRecord` starting at Card 1 (`path`) — or, when the Host
/// already has a saved Google OAuth client and `new_app` is `false`, starts directly at `services`
/// (with `account`..`client` marked `skipped`/`done`) so the user doesn't recreate a Google Cloud app.
pub fn new_google_setup_run(
    bot_id: &str,
    offer_id: Option<String>,
    existing_client: Option<&ParsedGoogleClientKey>,
    new_app: bool,
    initial_services: Option<&[String]>,
) -> GoogleSetupRunRecord {
    let now = Utc::now().to_rfc3339();
    let run_id = Uuid::new_v4().to_string();

    let use_existing_client = !new_app && existing_client.is_some();
    let mut steps: Vec<GoogleSetupStepEntry> = GoogleSetupStep::ALL
        .into_iter()
        .map(|step| GoogleSetupStepEntry {
            step,
            status: GoogleSetupStepStatus::Pending,
            by: None,
            at: None,
            note: None,
        })
        .collect();

    let mut run = GoogleSetupRunRecord {
        id: run_id.clone(),
        bot_id: bot_id.to_string(),
        offer_id,
        state: GoogleSetupRunState::Running,
        mode: GoogleSetupMode::Unchosen,
        person_step: None,
        steps: Vec::new(),
        account: None,
        accounts: Vec::new(),
        kind: None,
        services: initial_services
            .map(normalize_google_services)
            .unwrap_or_default(),
        project_id: existing_client.and_then(|c| c.project_id.clone()),
        browser_page_id: None,
        has_client_key: use_existing_client,
        client_id: if use_existing_client {
            existing_client.map(|c| c.client_id.clone())
        } else {
            None
        },
        client_project_id: if use_existing_client {
            existing_client.and_then(|c| c.project_id.clone())
        } else {
            None
        },
        key_missed: false,
        connected_email: None,
        readiness: Vec::new(),
        answers: BTreeMap::new(),
        cards: Vec::new(),
        last_error: None,
        revision: 1,
        created_at: now.clone(),
        updated_at: now.clone(),
        origin: None,
    };

    if use_existing_client {
        for entry in &mut steps {
            match entry.step {
                GoogleSetupStep::Connect => {
                    entry.status = GoogleSetupStepStatus::Active;
                }
                GoogleSetupStep::Client => {
                    entry.status = GoogleSetupStepStatus::Done;
                    entry.by = Some(GoogleSetupActor::Owner);
                    entry.at = Some(now.clone());
                }
                _ => {
                    entry.status = GoogleSetupStepStatus::Skipped;
                }
            }
        }
        run.steps = steps;
        if run.services.is_empty() {
            emit_card(&mut run, GoogleSetupCardKind::Services, None, &now);
        } else {
            run.answers.insert(
                "services".to_string(),
                GoogleSetupAnswerRecord {
                    values: run.services.clone(),
                    at: now.clone(),
                },
            );
            emit_card(&mut run, GoogleSetupCardKind::Connect, None, &now);
        }
    } else {
        run.steps = steps;
        emit_card(&mut run, GoogleSetupCardKind::Path, None, &now);
    }

    run
}

pub fn step_entry(run: &GoogleSetupRunRecord, step: GoogleSetupStep) -> Option<&GoogleSetupStepEntry> {
    run.steps.iter().find(|s| s.step == step)
}

pub fn step_entry_mut(
    run: &mut GoogleSetupRunRecord,
    step: GoogleSetupStep,
) -> Option<&mut GoogleSetupStepEntry> {
    run.steps.iter_mut().find(|s| s.step == step)
}

pub fn current_active_step(run: &GoogleSetupRunRecord) -> Option<GoogleSetupStep> {
    if let Some(person) = run.person_step {
        return Some(person);
    }
    run.steps
        .iter()
        .find(|s| {
            matches!(
                s.status,
                GoogleSetupStepStatus::Active
                    | GoogleSetupStepStatus::NeedsUser
                    | GoogleSetupStepStatus::Failed
            )
        })
        .map(|s| s.step)
}

pub fn first_pending_step(run: &GoogleSetupRunRecord) -> Option<GoogleSetupStep> {
    run.steps
        .iter()
        .find(|s| s.status == GoogleSetupStepStatus::Pending)
        .map(|s| s.step)
}

pub fn is_choice_changeable(run: &GoogleSetupRunRecord) -> bool {
    run.state == GoogleSetupRunState::Running
        && step_entry(run, GoogleSetupStep::Project)
            .is_some_and(|s| s.status == GoogleSetupStepStatus::Pending)
}

pub fn emit_card(
    run: &mut GoogleSetupRunRecord,
    kind: GoogleSetupCardKind,
    step: Option<GoogleSetupStep>,
    now: &str,
) {
    // Avoid emitting an identical consecutive card of the same kind+step.
    if let Some(last) = run.cards.last()
        && last.kind == kind
        && last.step == step
    {
        return;
    }
    let next_copy = run
        .cards
        .iter()
        .filter(|c| c.kind == kind && c.step == step)
        .map(|c| c.copy)
        .max()
        .unwrap_or(0)
        + 1;
    let card_id = match step {
        Some(s) => format!("{}:{}:{}:{next_copy}", run.id, card_kind_slug(kind), s.as_str()),
        None => format!("{}:{}:{next_copy}", run.id, card_kind_slug(kind)),
    };
    run.cards.push(GoogleSetupCardEntry {
        card_id,
        run_id: run.id.clone(),
        kind,
        step,
        copy: next_copy,
        created_at: now.to_string(),
    });
}

fn card_kind_slug(kind: GoogleSetupCardKind) -> &'static str {
    match kind {
        GoogleSetupCardKind::Path => "path",
        GoogleSetupCardKind::Account => "account",
        GoogleSetupCardKind::Services => "services",
        GoogleSetupCardKind::Progress => "progress",
        GoogleSetupCardKind::Step => "step",
        GoogleSetupCardKind::Connect => "connect",
        GoogleSetupCardKind::Connected => "connected",
    }
}

pub fn bump_revision(run: &mut GoogleSetupRunRecord, now: &str) {
    run.revision = run.revision.saturating_add(1);
    run.updated_at = now.to_string();
}

/// Applies `account` and/or `kind` updates to the run, auto-skipping `links` & `publish` for Work accounts.
pub fn apply_account_kind(run: &mut GoogleSetupRunRecord, kind: GoogleAccountKind, now: &str) {
    run.kind = Some(kind);
    for step in [GoogleSetupStep::Links, GoogleSetupStep::Publish] {
        if let Some(entry) = step_entry_mut(run, step) {
            match kind {
                GoogleAccountKind::Work => {
                    if entry.status != GoogleSetupStepStatus::Done {
                        entry.status = GoogleSetupStepStatus::Skipped;
                        entry.at = Some(now.to_string());
                    }
                }
                GoogleAccountKind::Personal => {
                    if entry.status == GoogleSetupStepStatus::Skipped {
                        entry.status = GoogleSetupStepStatus::Pending;
                        entry.at = None;
                    }
                }
            }
        }
    }
}

/// Marks a newly imported Google OAuth client key onto the active run and advances to `connect`
/// (or `services` if services haven't been chosen yet).
pub fn apply_imported_client_key(
    run: &mut GoogleSetupRunRecord,
    key: &ParsedGoogleClientKey,
    from_path_shortcut: bool,
) -> RunMutationOutcome {
    let now = Utc::now().to_rfc3339();
    run.has_client_key = true;
    run.client_id = Some(key.client_id.clone());
    run.client_project_id = key.project_id.clone();
    if run.project_id.is_none() {
        run.project_id = key.project_id.clone();
    }
    run.key_missed = false;
    run.last_error = None;
    if run.state != GoogleSetupRunState::Done {
        run.state = GoogleSetupRunState::Running;
    }

    if from_path_shortcut {
        run.answers.insert(
            "path".to_string(),
            GoogleSetupAnswerRecord {
                values: vec!["import".to_string()],
                at: now.clone(),
            },
        );
        for step in [
            GoogleSetupStep::Account,
            GoogleSetupStep::Project,
            GoogleSetupStep::Apis,
            GoogleSetupStep::Branding,
            GoogleSetupStep::Links,
            GoogleSetupStep::Publish,
        ] {
            if let Some(entry) = step_entry_mut(run, step)
                && entry.status != GoogleSetupStepStatus::Done
            {
                entry.status = GoogleSetupStepStatus::Skipped;
            }
        }
    }

    if let Some(client_step) = step_entry_mut(run, GoogleSetupStep::Client) {
        client_step.status = GoogleSetupStepStatus::Done;
        client_step.by = Some(GoogleSetupActor::Owner);
        client_step.at = Some(now.clone());
        client_step.note = None;
    }
    if run.person_step == Some(GoogleSetupStep::Client) {
        run.person_step = None;
    }

    let bot_wake_message = if run.services.is_empty() {
        emit_card(run, GoogleSetupCardKind::Services, None, &now);
        Some(
            "[Google Setup] Owner imported a Google OAuth key file into Host Vault. Waiting for them to pick services on the card."
                .to_string(),
        )
    } else {
        if let Some(connect_step) = step_entry_mut(run, GoogleSetupStep::Connect) {
            connect_step.status = GoogleSetupStepStatus::Active;
            connect_step.note = None;
        }
        emit_card(run, GoogleSetupCardKind::Connect, None, &now);
        Some(
            "[Google Setup] Google OAuth client key is saved in Host Vault. The Sign-in (Step 3 of 3) card is now displayed so the owner can sign in to Google."
                .to_string(),
        )
    };

    bump_revision(run, &now);
    RunMutationOutcome {
        bot_wake_message,
        ..Default::default()
    }
}

/// Applies an owner card answer (`path`, `services`, `account`, `step`, `progress`, `connect`).
pub fn apply_owner_answer(
    run: &mut GoogleSetupRunRecord,
    card: &str,
    values: &[String],
    explicit_step: Option<GoogleSetupStep>,
) -> Result<RunMutationOutcome, String> {
    let now = Utc::now().to_rfc3339();
    let card_norm = card.trim().to_ascii_lowercase();
    let mut outcome = RunMutationOutcome::default();

    match card_norm.as_str() {
        "path" => {
            let first = values
                .first()
                .map(|s| s.trim().to_ascii_lowercase())
                .ok_or_else(|| "path answer requires a value".to_string())?;
            if first == "not-now" {
                run.answers.insert(
                    "path".to_string(),
                    GoogleSetupAnswerRecord {
                        values: vec!["not-now".to_string()],
                        at: now.clone(),
                    },
                );
                run.state = GoogleSetupRunState::Cancelled;
                run.last_error = None;
                outcome.should_dismiss_offer = true;
                outcome.bot_wake_message = Some(
                    "[Google Setup] Owner chose \"Not now\" and dismissed Google setup.".to_string(),
                );
                bump_revision(run, &now);
                return Ok(outcome);
            }
            if first == "import" {
                run.answers.insert(
                    "path".to_string(),
                    GoogleSetupAnswerRecord {
                        values: vec!["import".to_string()],
                        at: now.clone(),
                    },
                );
                if run.services.is_empty() {
                    emit_card(run, GoogleSetupCardKind::Services, None, &now);
                } else {
                    emit_card(run, GoogleSetupCardKind::Connect, None, &now);
                }
                bump_revision(run, &now);
                return Ok(outcome);
            }

            let mode = GoogleSetupMode::from_str(&first)?;
            run.mode = mode;
            run.state = GoogleSetupRunState::Running;
            run.last_error = None;
            run.answers.insert(
                "path".to_string(),
                GoogleSetupAnswerRecord {
                    values: vec![mode.as_str().to_string()],
                    at: now.clone(),
                },
            );

            if !run.answers.contains_key("services") {
                emit_card(run, GoogleSetupCardKind::Services, None, &now);
            } else {
                // Owner changed mode after services were already chosen (while project is still pending).
                let next_step = current_active_step(run)
                    .or_else(|| first_pending_step(run))
                    .unwrap_or(GoogleSetupStep::Account);
                if matches!(mode, GoogleSetupMode::GuideBrowser | GoogleSetupMode::GuideHere) {
                    emit_card(run, GoogleSetupCardKind::Step, Some(next_step), &now);
                }
                outcome.bot_wake_message = Some(format!(
                    "[Google Setup] Owner changed setup mode to \"{}\" (services: {}). Continue from step `{}` using `google_setup_control`.",
                    mode.as_str(),
                    run.services.join(", "),
                    next_step.as_str()
                ));
            }
            bump_revision(run, &now);
            Ok(outcome)
        }
        "services" => {
            if values.is_empty() {
                return Err("Please select at least one Google service.".to_string());
            }
            let services = normalize_google_services(values);
            run.services = services.clone();
            run.state = GoogleSetupRunState::Running;
            run.answers.insert(
                "services".to_string(),
                GoogleSetupAnswerRecord {
                    values: services.clone(),
                    at: now.clone(),
                },
            );

            if run.has_client_key
                && step_entry(run, GoogleSetupStep::Client)
                    .is_some_and(|s| s.status == GoogleSetupStepStatus::Done)
            {
                if let Some(connect) = step_entry_mut(run, GoogleSetupStep::Connect) {
                    connect.status = GoogleSetupStepStatus::Active;
                }
                emit_card(run, GoogleSetupCardKind::Connect, None, &now);
                outcome.bot_wake_message = Some(format!(
                    "[Google Setup] Owner chose services: {}. Client key is already saved; Sign-in card is shown.",
                    services.join(", ")
                ));
            } else {
                let target_step = current_active_step(run)
                    .or_else(|| first_pending_step(run))
                    .unwrap_or(GoogleSetupStep::Account);
                let mode = run.mode;
                if let Some(entry) = step_entry_mut(run, target_step)
                    && entry.status == GoogleSetupStepStatus::Pending
                {
                    entry.status = if matches!(
                        mode,
                        GoogleSetupMode::GuideBrowser | GoogleSetupMode::GuideHere
                    ) {
                        GoogleSetupStepStatus::NeedsUser
                    } else {
                        GoogleSetupStepStatus::Active
                    };
                }
                emit_card(run, GoogleSetupCardKind::Progress, None, &now);
                if matches!(
                    run.mode,
                    GoogleSetupMode::GuideBrowser | GoogleSetupMode::GuideHere
                ) {
                    emit_card(run, GoogleSetupCardKind::Step, Some(target_step), &now);
                }
                let next_url =
                    console_url_for_step(target_step, run.project_id.as_deref(), &run.services);
                outcome.bot_wake_message = Some(format!(
                    "[Google Setup] Owner chose mode=\"{}\" and services=[{}]. Run ID: {}. Step `{}` is now active (URL: {}). Use `google_setup_control` to drive each step and follow the Google Setup playbook (never tick the User Data Policy checkbox yourself; never read/snapshot the OAuth client secret dialog).",
                    run.mode.as_str(),
                    services.join(", "),
                    run.id,
                    target_step.as_str(),
                    next_url
                ));
            }
            bump_revision(run, &now);
            Ok(outcome)
        }
        "account" => {
            let choice = values
                .first()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "account answer requires an email or 'other'".to_string())?;
            run.answers.insert(
                "account".to_string(),
                GoogleSetupAnswerRecord {
                    values: vec![choice.clone()],
                    at: now.clone(),
                },
            );
            if choice.eq_ignore_ascii_case("other") {
                run.account = None;
                if let Some(acct) = step_entry_mut(run, GoogleSetupStep::Account) {
                    acct.status = GoogleSetupStepStatus::NeedsUser;
                    acct.note = Some("Sign in with another Google account.".to_string());
                }
                emit_card(run, GoogleSetupCardKind::Step, Some(GoogleSetupStep::Account), &now);
                outcome.bot_wake_message = Some(
                    "[Google Setup] Owner wants to use another Google account. Help them sign in on Google Cloud Console, then update account via `google_setup_control(action='set')`."
                        .to_string(),
                );
            } else {
                let kind = run
                    .accounts
                    .iter()
                    .find(|a| a.email.eq_ignore_ascii_case(&choice))
                    .and_then(|a| a.kind)
                    .unwrap_or_else(|| infer_account_kind(&choice));
                run.account = Some(choice.clone());
                apply_account_kind(run, kind, &now);
                if let Some(acct) = step_entry_mut(run, GoogleSetupStep::Account) {
                    acct.status = GoogleSetupStepStatus::Done;
                    acct.by = Some(GoogleSetupActor::Owner);
                    acct.at = Some(now.clone());
                    acct.note = None;
                }
                advance_to_next_step(run, &now);
                let next = current_active_step(run)
                    .map(|s| s.as_str())
                    .unwrap_or("project");
                outcome.bot_wake_message = Some(format!(
                    "[Google Setup] Owner chose Google account `{choice}` ({}). Proceed to step `{next}` using `google_setup_control`.",
                    match kind {
                        GoogleAccountKind::Personal => "personal",
                        GoogleAccountKind::Work => "work — links & publish auto-skipped",
                    }
                ));
            }
            bump_revision(run, &now);
            Ok(outcome)
        }
        "step" => {
            let action = values
                .first()
                .map(|s| s.trim().to_ascii_lowercase())
                .ok_or_else(|| "step answer requires 'done' or 'take-over'".to_string())?;
            let step = explicit_step
                .or_else(|| current_active_step(run))
                .or_else(|| first_pending_step(run))
                .ok_or_else(|| "no active step to answer".to_string())?;
            run.answers.insert(
                format!("step:{}", step.as_str()),
                GoogleSetupAnswerRecord {
                    values: vec![action.clone()],
                    at: now.clone(),
                },
            );

            match action.as_str() {
                "done" => {
                    if step == GoogleSetupStep::Client && !run.has_client_key {
                        // Caller will scan ~/Downloads and either import or surface key_missed.
                        outcome.should_scan_downloads = true;
                        run.person_step = None;
                        bump_revision(run, &now);
                        return Ok(outcome);
                    }
                    if let Some(entry) = step_entry_mut(run, step) {
                        entry.status = GoogleSetupStepStatus::Done;
                        entry.by = Some(GoogleSetupActor::Owner);
                        entry.at = Some(now.clone());
                        entry.note = None;
                    }
                    run.person_step = None;
                    advance_to_next_step(run, &now);
                    let next = current_active_step(run);
                    if next == Some(GoogleSetupStep::Connect) {
                        emit_card(run, GoogleSetupCardKind::Connect, None, &now);
                    }
                    outcome.bot_wake_message = Some(match next {
                        Some(next_step) => format!(
                            "[Google Setup] Owner marked step `{}` Done. Next step is `{}` (URL: {}). Continue with `google_setup_control`.",
                            step.as_str(),
                            next_step.as_str(),
                            console_url_for_step(next_step, run.project_id.as_deref(), &run.services)
                        ),
                        None => format!(
                            "[Google Setup] Owner marked step `{}` Done.",
                            step.as_str()
                        ),
                    });
                }
                "take-over" => {
                    if step == GoogleSetupStep::Branding {
                        return Err(
                            "The Google User Data Policy checkbox must be confirmed by you; the assistant cannot tick it on your behalf."
                                .to_string(),
                        );
                    }
                    run.person_step = None;
                    run.mode = GoogleSetupMode::DoItForMe;
                    if let Some(entry) = step_entry_mut(run, step) {
                        entry.status = GoogleSetupStepStatus::Active;
                        entry.note = None;
                    }
                    outcome.bot_wake_message = Some(format!(
                        "[Google Setup] Owner clicked \"Take over from here\" on step `{}`. Mode is now `do-it-for-me`; take over in the built-in browser and update progress via `google_setup_control`.",
                        step.as_str()
                    ));
                }
                other => {
                    return Err(format!("unsupported step answer action `{other}`"));
                }
            }
            bump_revision(run, &now);
            Ok(outcome)
        }
        "progress" => {
            let action = values
                .first()
                .map(|s| s.trim().to_ascii_lowercase())
                .ok_or_else(|| "progress action is required".to_string())?;
            match action.as_str() {
                "let-me-do-this" => {
                    let step = explicit_step
                        .or_else(|| current_active_step(run))
                        .or_else(|| first_pending_step(run))
                        .ok_or_else(|| "no active step to take over".to_string())?;
                    run.person_step = Some(step);
                    if let Some(entry) = step_entry_mut(run, step) {
                        entry.status = GoogleSetupStepStatus::NeedsUser;
                    }
                    emit_card(run, GoogleSetupCardKind::Step, Some(step), &now);
                    outcome.bot_wake_message = Some(format!(
                        "[Google Setup] Owner clicked \"Let me do this one\" on step `{}`. Stop clicking in the browser and wait until they finish or hand it back.",
                        step.as_str()
                    ));
                }
                "switch-account" => {
                    run.account = None;
                    run.person_step = Some(GoogleSetupStep::Account);
                    if let Some(acct) = step_entry_mut(run, GoogleSetupStep::Account) {
                        acct.status = GoogleSetupStepStatus::NeedsUser;
                        acct.by = None;
                        acct.note = Some("Choose or sign in with the Google account you want to use.".to_string());
                    }
                    if run.accounts.len() >= 2 {
                        emit_card(run, GoogleSetupCardKind::Account, None, &now);
                    } else {
                        emit_card(run, GoogleSetupCardKind::Step, Some(GoogleSetupStep::Account), &now);
                    }
                    outcome.bot_wake_message = Some(
                        "[Google Setup] Owner wants to switch Google account. Wait for them to choose or sign in to the desired account."
                            .to_string(),
                    );
                }
                "resume" => {
                    run.state = GoogleSetupRunState::Running;
                    run.last_error = None;
                    let step = current_active_step(run)
                        .or_else(|| first_pending_step(run))
                        .unwrap_or(GoogleSetupStep::Account);
                    let mode = run.mode;
                    if let Some(entry) = step_entry_mut(run, step)
                        && matches!(entry.status, GoogleSetupStepStatus::Pending | GoogleSetupStepStatus::Failed)
                    {
                        entry.status = if matches!(
                            mode,
                            GoogleSetupMode::GuideBrowser | GoogleSetupMode::GuideHere
                        ) {
                            GoogleSetupStepStatus::NeedsUser
                        } else {
                            GoogleSetupStepStatus::Active
                        };
                    }
                    emit_card(run, GoogleSetupCardKind::Progress, None, &now);
                    outcome.bot_wake_message = Some(format!(
                        "[Google Setup] Owner resumed Google setup. Current step is `{}` (mode={}). Continue via `google_setup_control`.",
                        step.as_str(),
                        run.mode.as_str()
                    ));
                }
                "redo-client" => {
                    run.state = GoogleSetupRunState::Running;
                    run.has_client_key = false;
                    run.client_id = None;
                    run.client_project_id = None;
                    run.key_missed = false;
                    run.last_error = None;
                    run.readiness.clear();
                    let mode = run.mode;
                    if let Some(client) = step_entry_mut(run, GoogleSetupStep::Client) {
                        client.status = if matches!(
                            mode,
                            GoogleSetupMode::GuideBrowser | GoogleSetupMode::GuideHere
                        ) {
                            GoogleSetupStepStatus::NeedsUser
                        } else {
                            GoogleSetupStepStatus::Active
                        };
                        client.by = None;
                        client.note = Some("Create a new Desktop App OAuth client and download its JSON key.".to_string());
                    }
                    if let Some(connect) = step_entry_mut(run, GoogleSetupStep::Connect) {
                        connect.status = GoogleSetupStepStatus::Pending;
                        connect.by = None;
                        connect.note = None;
                    }
                    emit_card(run, GoogleSetupCardKind::Progress, None, &now);
                    if matches!(
                        run.mode,
                        GoogleSetupMode::GuideBrowser | GoogleSetupMode::GuideHere
                    ) {
                        emit_card(run, GoogleSetupCardKind::Step, Some(GoogleSetupStep::Client), &now);
                    }
                    outcome.bot_wake_message = Some(format!(
                        "[Google Setup] Owner chose \"Make a new key\". Redo step `client` (URL: {}) and import the new JSON key.",
                        console_url_for_step(GoogleSetupStep::Client, run.project_id.as_deref(), &run.services)
                    ));
                }
                other => {
                    return Err(format!("unsupported progress action `{other}`"));
                }
            }
            bump_revision(run, &now);
            Ok(outcome)
        }
        "connect" => {
            let action = values
                .first()
                .map(|s| s.trim().to_ascii_lowercase())
                .ok_or_else(|| "connect action is required".to_string())?;
            match action.as_str() {
                "keep-account" => {
                    if let Some(email) = run.connected_email.clone() {
                        let kind = infer_account_kind(&email);
                        run.account = Some(email);
                        apply_account_kind(run, kind, &now);
                    }
                    outcome.should_check_readiness = true;
                }
                "continue-without" => {
                    let ready_services: Vec<String> = run
                        .readiness
                        .iter()
                        .filter(|r| {
                            r.state == GoogleServiceReadinessState::Ready
                                && matches!(r.service.as_str(), "gmail" | "calendar" | "drive")
                        })
                        .map(|r| r.service.clone())
                        .collect();
                    if !ready_services.is_empty() {
                        run.services = normalize_google_services(&ready_services);
                    }
                    outcome.should_check_readiness = true;
                }
                "recheck" => {
                    outcome.should_check_readiness = true;
                }
                other => {
                    return Err(format!("unsupported connect action `{other}`"));
                }
            }
            bump_revision(run, &now);
            Ok(outcome)
        }
        other => Err(format!("unknown google setup card `{other}`")),
    }
}

/// Advances the run to the next `Pending` step after the current step finishes.
pub fn advance_to_next_step(run: &mut GoogleSetupRunRecord, now: &str) {
    if let Some(next_step) = first_pending_step(run) {
        let mode = run.mode;
        if let Some(entry) = step_entry_mut(run, next_step) {
            entry.status = if next_step == GoogleSetupStep::Connect {
                GoogleSetupStepStatus::Active
            } else if matches!(
                mode,
                GoogleSetupMode::GuideBrowser | GoogleSetupMode::GuideHere
            ) {
                GoogleSetupStepStatus::NeedsUser
            } else {
                GoogleSetupStepStatus::Active
            };
        }
        if next_step == GoogleSetupStep::Connect {
            emit_card(run, GoogleSetupCardKind::Connect, None, now);
        } else if matches!(
            run.mode,
            GoogleSetupMode::GuideBrowser | GoogleSetupMode::GuideHere
        ) {
            emit_card(run, GoogleSetupCardKind::Step, Some(next_step), now);
        }
    }
}

/// Applies OAuth completion + live Google API readiness results to the active run.
/// Marks the run `Done` and emits the `connected` card iff all selected services pass readiness
/// and account matches (or no expected account mismatch).
pub fn apply_readiness_outcome(
    run: &mut GoogleSetupRunRecord,
    signed_in_email: Option<String>,
    readiness: Vec<GoogleServiceReadiness>,
    key_gone_error: Option<String>,
) -> RunMutationOutcome {
    let now = Utc::now().to_rfc3339();
    if let Some(email) = signed_in_email.filter(|e| !e.trim().is_empty()) {
        run.connected_email = Some(email.clone());
        if run.account.is_none() {
            let kind = infer_account_kind(&email);
            run.account = Some(email);
            apply_account_kind(run, kind, &now);
        }
    }
    run.readiness = readiness;
    if let Some(err) = key_gone_error {
        run.last_error = Some(err);
    } else {
        run.last_error = None;
    }

    let blocker = derive_blocker(run);
    let mut outcome = RunMutationOutcome::default();

    if blocker.is_none() && run.connected_email.is_some() {
        if let Some(connect) = step_entry_mut(run, GoogleSetupStep::Connect) {
            connect.status = GoogleSetupStepStatus::Done;
            connect.by = Some(GoogleSetupActor::Owner);
            connect.at = Some(now.clone());
            connect.note = None;
        }
        run.state = GoogleSetupRunState::Done;
        run.person_step = None;
        emit_card(run, GoogleSetupCardKind::Connected, None, &now);
        outcome.should_dismiss_offer = true;
        outcome.bot_wake_message = Some(format!(
            "[Google Setup] Google is now connected as `{}` with ready services: {}. You can now use the Google tools and complete the user's original request.",
            run.connected_email.as_deref().unwrap_or("unknown"),
            run.services.join(", ")
        ));
    } else {
        if let Some(connect) = step_entry_mut(run, GoogleSetupStep::Connect) {
            connect.status = GoogleSetupStepStatus::NeedsUser;
        }
        emit_card(run, GoogleSetupCardKind::Connect, None, &now);
    }

    bump_revision(run, &now);
    outcome
}

/// Derives the single highest-priority Orca-aligned blocker (out of all 12 kinds) for a run,
/// or `None` when the run has no blocker requiring owner recovery.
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
        run.project_id.as_deref().map(str::trim).filter(|s| !s.is_empty()),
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
        run.account.as_deref().map(str::trim).filter(|s| !s.is_empty()),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_run_without_client_starts_at_path_and_progresses_through_all_8_steps() {
        let mut run = new_google_setup_run("bot-1", Some("offer-1".into()), None, false, None);
        assert_eq!(run.cards.len(), 1);
        assert_eq!(run.cards[0].kind, GoogleSetupCardKind::Path);
        assert!(is_choice_changeable(&run));

        // Step 1: choose mode
        apply_owner_answer(&mut run, "path", &["do-it-for-me".into()], None).unwrap();
        assert_eq!(run.mode, GoogleSetupMode::DoItForMe);
        assert_eq!(run.cards.last().unwrap().kind, GoogleSetupCardKind::Services);

        // Step 2: choose services
        let out = apply_owner_answer(&mut run, "services", &["gmail".into()], None).unwrap();
        assert!(out.bot_wake_message.is_some());
        assert_eq!(run.cards.last().unwrap().kind, GoogleSetupCardKind::Progress);
        assert_eq!(
            step_entry(&run, GoogleSetupStep::Account).unwrap().status,
            GoogleSetupStepStatus::Active
        );

        // Owner clicks "Let me do this one"
        let handoff =
            apply_owner_answer(&mut run, "progress", &["let-me-do-this".into()], None).unwrap();
        assert!(handoff.bot_wake_message.unwrap().contains("Let me do this one"));
        assert_eq!(run.person_step, Some(GoogleSetupStep::Account));
        assert_eq!(run.cards.last().unwrap().kind, GoogleSetupCardKind::Step);
        assert_eq!(
            derive_blocker(&run).unwrap().kind,
            GoogleSetupBlockerKind::NeedsUser
        );

        // Owner clicks "Done" on account
        apply_owner_answer(&mut run, "step", &["done".into()], Some(GoogleSetupStep::Account))
            .unwrap();
        assert_eq!(
            step_entry(&run, GoogleSetupStep::Account).unwrap().status,
            GoogleSetupStepStatus::Done
        );
        assert_eq!(
            step_entry(&run, GoogleSetupStep::Project).unwrap().status,
            GoogleSetupStepStatus::Active
        );
        assert!(!is_choice_changeable(&run));
    }

    #[test]
    fn work_account_auto_skips_links_and_publish() {
        let mut run = new_google_setup_run("bot-1", None, None, false, None);
        apply_owner_answer(&mut run, "path", &["do-it-for-me".into()], None).unwrap();
        apply_owner_answer(&mut run, "services", &["gmail".into(), "calendar".into()], None)
            .unwrap();
        apply_owner_answer(&mut run, "account", &["alice@acme.com".into()], None).unwrap();

        assert_eq!(run.kind, Some(GoogleAccountKind::Work));
        assert_eq!(
            step_entry(&run, GoogleSetupStep::Links).unwrap().status,
            GoogleSetupStepStatus::Skipped
        );
        assert_eq!(
            step_entry(&run, GoogleSetupStep::Publish).unwrap().status,
            GoogleSetupStepStatus::Skipped
        );
    }

    #[test]
    fn branding_step_rejects_bot_take_over_safety_rule() {
        let mut run = new_google_setup_run("bot-1", None, None, false, None);
        let err = apply_owner_answer(
            &mut run,
            "step",
            &["take-over".into()],
            Some(GoogleSetupStep::Branding),
        )
        .unwrap_err();
        assert!(err.contains("User Data Policy"));
    }

    #[test]
    fn derives_all_connect_phase_blockers_with_orca_actions() {
        let key = ParsedGoogleClientKey {
            client_id: "123.apps.googleusercontent.com".into(),
            client_secret: "secret".into(),
            project_id: Some("proj-a".into()),
            token_uri: None,
            client_type: "installed".into(),
        };
        let mut run =
            new_google_setup_run("bot-1", None, Some(&key), false, Some(&["gmail".into()]));

        // 1. Key other project
        run.project_id = Some("proj-b".into());
        assert_eq!(
            derive_blocker(&run).unwrap().kind,
            GoogleSetupBlockerKind::KeyOtherProject
        );
        run.project_id = Some("proj-a".into());

        // 2. Other account
        run.account = Some("wanted@gmail.com".into());
        run.connected_email = Some("other@gmail.com".into());
        let b = derive_blocker(&run).unwrap();
        assert_eq!(b.kind, GoogleSetupBlockerKind::OtherAccount);
        assert_eq!(
            b.actions,
            vec![
                GoogleSetupBlockerActionKind::KeepAccount,
                GoogleSetupBlockerActionKind::SignInWanted
            ]
        );
        run.account = Some("other@gmail.com".into());

        // 3. ApiOff with 1-click enable URL
        run.readiness = vec![GoogleServiceReadiness {
            service: "gmail".into(),
            state: GoogleServiceReadinessState::NotEnabled,
            detail: Some("Gmail API disabled".into()),
            enable_url: None,
        }];
        let b = derive_blocker(&run).unwrap();
        assert_eq!(b.kind, GoogleSetupBlockerKind::ApiOff);
        assert!(
            b.enable_url
                .unwrap()
                .contains("apiid=gmail.googleapis.com&project=proj-a")
        );

        // 4. NeedsPermission
        run.readiness = vec![GoogleServiceReadiness {
            service: "gmail".into(),
            state: GoogleServiceReadinessState::NeedsPermission,
            detail: None,
            enable_url: None,
        }];
        let b = derive_blocker(&run).unwrap();
        assert_eq!(b.kind, GoogleSetupBlockerKind::NeedsPermission);
        assert_eq!(b.missing_services, vec!["gmail".to_string()]);

        // 5. AdminBlocked
        run.readiness = vec![GoogleServiceReadiness {
            service: "gmail".into(),
            state: GoogleServiceReadinessState::AdminBlocked,
            detail: None,
            enable_url: None,
        }];
        assert_eq!(
            derive_blocker(&run).unwrap().kind,
            GoogleSetupBlockerKind::AdminBlocked
        );

        // 6. SignedOut
        run.readiness = vec![GoogleServiceReadiness {
            service: "gmail".into(),
            state: GoogleServiceReadinessState::SignedOut,
            detail: None,
            enable_url: None,
        }];
        assert_eq!(
            derive_blocker(&run).unwrap().kind,
            GoogleSetupBlockerKind::SignedOut
        );

        // 7. All ready -> marks run Done and emits Connected card
        let out = apply_readiness_outcome(
            &mut run,
            Some("other@gmail.com".into()),
            vec![
                GoogleServiceReadiness {
                    service: "gmail".into(),
                    state: GoogleServiceReadinessState::Ready,
                    detail: None,
                    enable_url: None,
                },
                GoogleServiceReadiness {
                    service: "contacts".into(),
                    state: GoogleServiceReadinessState::Ready,
                    detail: None,
                    enable_url: None,
                },
            ],
            None,
        );
        assert!(out.should_dismiss_offer);
        assert_eq!(run.state, GoogleSetupRunState::Done);
        assert_eq!(run.cards.last().unwrap().kind, GoogleSetupCardKind::Connected);
        assert!(derive_blocker(&run).is_none());
    }

    #[test]
    fn parses_desktop_and_web_google_client_json() {
        let desktop = r#"{"installed":{"client_id":"cid.apps.googleusercontent.com","project_id":"demo-proj","client_secret":"sec","token_uri":"https://oauth2.googleapis.com/token"}}"#;
        let parsed = parse_google_client_json(desktop).unwrap();
        assert_eq!(parsed.client_type, "installed");
        assert_eq!(parsed.project_id.as_deref(), Some("demo-proj"));
        assert_eq!(parsed.client_id, "cid.apps.googleusercontent.com");
        assert_eq!(parsed.client_secret, "sec");
    }
}
