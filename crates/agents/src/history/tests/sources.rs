use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use api_types::AgentKind;

#[cfg(unix)]
use super::super::{AgentHistorySource, import_history_source};
use super::super::{
    ImportedAgentMessageRole,
    common::role_from_value,
    configured_history_sources, default_history_sources,
    sources::pi_history_sources_from,
    structured::{claude_project_path_from_file, decode_claude_project_dir},
};

#[test]
fn default_sources_cover_every_registry_agent() {
    for agent_type in [
        AgentKind::ClaudeCode,
        AgentKind::Codex,
        AgentKind::Opencode,
        AgentKind::Antigravity,
        AgentKind::Openclaw,
        AgentKind::Cline,
        AgentKind::Hermes,
        AgentKind::Codebuddy,
        AgentKind::KimiCode,
        AgentKind::Pi,
        AgentKind::Grok,
        AgentKind::Cursor,
        AgentKind::DeepseekHarness,
        AgentKind::Qoder,
        AgentKind::Omp,
    ] {
        assert!(
            !default_history_sources(agent_type).is_empty(),
            "missing history source for {agent_type:?}"
        );
    }
}

#[test]
fn nested_message_role_wins_over_generic_envelope_type() {
    let value = serde_json::json!({
        "type": "message",
        "message": {
            "role": "assistant",
            "content": "nested reply"
        }
    });

    assert_eq!(role_from_value(&value), ImportedAgentMessageRole::Assistant);
}

#[test]
fn pi_settings_absolute_session_dir_wins_over_default_sessions() {
    let temp = tempfile::tempdir().unwrap();
    let agent_dir = temp.path().join("agent");
    let sessions = temp.path().join("absolute-sessions");
    std::fs::create_dir_all(&agent_dir).unwrap();
    std::fs::write(
        agent_dir.join("settings.json"),
        serde_json::json!({ "sessionDir": sessions }).to_string(),
    )
    .unwrap();
    let sources = pi_history_sources_from(
        None,
        Some(agent_dir.into_os_string()),
        Some(temp.path().to_path_buf()),
        AgentKind::Pi,
    );
    assert_eq!(
        sources.first().map(|source| source.path.as_path()),
        Some(sessions.as_path())
    );
}

#[test]
fn pi_settings_relative_session_dir_falls_through_to_default() {
    let temp = tempfile::tempdir().unwrap();
    let agent_dir = temp.path().join("agent");
    std::fs::create_dir_all(&agent_dir).unwrap();
    std::fs::write(
        agent_dir.join("settings.json"),
        br#"{"sessionDir":".pi/sessions"}"#,
    )
    .unwrap();
    let sources = pi_history_sources_from(
        None,
        Some(agent_dir.clone().into_os_string()),
        Some(temp.path().to_path_buf()),
        AgentKind::Pi,
    );
    assert_eq!(
        sources.first().map(|source| source.path.clone()),
        Some(agent_dir.join("sessions"))
    );
}

#[test]
fn saved_history_home_is_scanned_before_process_defaults() {
    let sources = configured_history_sources(
        AgentKind::Pi,
        &HashMap::from([(
            "PI_CODING_AGENT_SESSION_DIR".to_string(),
            "/tmp/pi-custom-sessions".to_string(),
        )]),
    );

    assert_eq!(
        sources.first().map(|source| source.path.as_path()),
        Some(Path::new("/tmp/pi-custom-sessions"))
    );
}

#[test]
fn saved_tilde_history_home_expands_against_the_user_home() {
    let expected = dirs::home_dir().unwrap().join("profiles/pi/sessions");
    let sources = configured_history_sources(
        AgentKind::Pi,
        &HashMap::from([(
            "PI_CODING_AGENT_SESSION_DIR".to_string(),
            "~/profiles/pi/sessions".to_string(),
        )]),
    );

    assert_eq!(
        sources.first().map(|source| source.path.clone()),
        Some(expected)
    );
}

#[test]
fn omp_history_ignores_a_pi_agent_dir() {
    let home = PathBuf::from("/tmp/dimo-home");
    let sources = configured_history_sources(
        AgentKind::Omp,
        &HashMap::from([
            ("HOME".to_string(), home.to_string_lossy().into_owned()),
            (
                "PI_CODING_AGENT_DIR".to_string(),
                home.join(".pi")
                    .join("agent")
                    .to_string_lossy()
                    .into_owned(),
            ),
            (
                "PI_CODING_AGENT_SESSION_DIR".to_string(),
                home.join(".pi")
                    .join("agent")
                    .join("sessions")
                    .to_string_lossy()
                    .into_owned(),
            ),
        ]),
    );
    assert_eq!(
        sources.first().map(|source| source.path.clone()),
        Some(home.join(".omp").join("agent").join("sessions"))
    );
}

#[test]
fn configured_codeg_history_roots_keep_each_cli_directory_contract() {
    let antigravity = configured_history_sources(
        AgentKind::Antigravity,
        &HashMap::from([(
            "GEMINI_HOME".to_string(),
            "/profiles/google/.gemini".to_string(),
        )]),
    );
    assert_eq!(
        antigravity[0].path,
        PathBuf::from("/profiles/google/.gemini/antigravity-acp/conversations")
    );

    let cline = configured_history_sources(
        AgentKind::Cline,
        &HashMap::from([("CLINE_DIR".to_string(), "/profiles/cline".to_string())]),
    );
    assert_eq!(cline[0].path, PathBuf::from("/profiles/cline/tasks"));

    let codebuddy = configured_history_sources(
        AgentKind::Codebuddy,
        &HashMap::from([(
            "CODEBUDDY_CONFIG_DIR".to_string(),
            "/profiles/codebuddy".to_string(),
        )]),
    );
    assert_eq!(
        codebuddy[0].path,
        PathBuf::from("/profiles/codebuddy/projects")
    );

    let qoder = configured_history_sources(
        AgentKind::Qoder,
        &HashMap::from([(
            "QODER_CONFIG_DIR".to_string(),
            "/profiles/qoder".to_string(),
        )]),
    );
    assert_eq!(qoder[0].path, PathBuf::from("/profiles/qoder/projects"));
}

#[cfg(unix)]
#[test]
fn generic_history_scan_does_not_follow_directory_symlinks() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().unwrap();
    std::fs::write(
        temp.path().join("session.json"),
        r#"{"session_id":"safe","role":"user","content":"hello"}"#,
    )
    .unwrap();
    symlink(temp.path(), temp.path().join("loop")).unwrap();
    let sessions = import_history_source(&AgentHistorySource {
        agent_type: AgentKind::ClaudeCode,
        path: temp.path().to_path_buf(),
    })
    .unwrap();

    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].external_session_id, "safe");
}

#[test]
fn decode_claude_project_dir_windows_encoding() {
    // "C--Users-18190-Documents-projects-Dimo" → "C:\Users\18190\Documents\projects\Dimo"
    let decoded = decode_claude_project_dir("C--Users-18190-Documents-projects-Dimo");
    assert_eq!(
        decoded,
        PathBuf::from(r"C:\Users\18190\Documents\projects\Dimo")
    );
}

#[test]
fn decode_claude_project_dir_simple_home() {
    // "C--Users-18190" → "C:\Users\18190"
    let decoded = decode_claude_project_dir("C--Users-18190");
    assert_eq!(decoded, PathBuf::from(r"C:\Users\18190"));
}

#[test]
fn decode_claude_project_dir_unix_encoding() {
    // "-home-user-projects-Dimo" → "/home/user/projects/Dimo"
    let decoded = decode_claude_project_dir("-home-user-projects-Dimo");
    assert_eq!(decoded.to_string_lossy(), "/home/user/projects/Dimo");
}

#[test]
fn claude_project_path_from_file_extracts_project_dir() {
    let file = Path::new("/home/user/.claude/projects/-home-user-projects-Dimo/session.jsonl");
    let path = claude_project_path_from_file(file, AgentKind::ClaudeCode)
        .expect("should extract project path");
    assert_eq!(path.to_string_lossy(), "/home/user/projects/Dimo");
}

#[cfg(windows)]
#[test]
fn claude_project_path_from_file_extracts_windows_project_dir() {
    let file = Path::new(
        r"C:\Users\18190\.claude\projects\C--Users-18190-Documents-projects-Dimo\session.jsonl",
    );
    let path = claude_project_path_from_file(file, AgentKind::ClaudeCode)
        .expect("should extract project path");
    assert_eq!(
        path,
        PathBuf::from(r"C:\Users\18190\Documents\projects\Dimo")
    );
}

#[test]
fn claude_project_path_from_file_ignores_non_project_agents() {
    let file = Path::new(r"C:\Users\18190\.claude\projects\C--Users-18190\session.jsonl");
    assert!(claude_project_path_from_file(file, AgentKind::Codex).is_none());
}
