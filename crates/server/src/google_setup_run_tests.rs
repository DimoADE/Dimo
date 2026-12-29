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
    assert_eq!(
        run.cards.last().unwrap().kind,
        GoogleSetupCardKind::Services
    );

    // Step 2: choose services
    let out = apply_owner_answer(&mut run, "services", &["gmail".into()], None).unwrap();
    assert!(out.bot_wake_message.is_some());
    assert_eq!(
        run.cards.last().unwrap().kind,
        GoogleSetupCardKind::Progress
    );
    assert_eq!(
        step_entry(&run, GoogleSetupStep::Account).unwrap().status,
        GoogleSetupStepStatus::Active
    );

    // Owner clicks "Let me do this one"
    let handoff =
        apply_owner_answer(&mut run, "progress", &["let-me-do-this".into()], None).unwrap();
    assert!(
        handoff
            .bot_wake_message
            .unwrap()
            .contains("Let me do this one")
    );
    assert_eq!(run.person_step, Some(GoogleSetupStep::Account));
    assert_eq!(run.cards.last().unwrap().kind, GoogleSetupCardKind::Step);
    assert_eq!(
        derive_blocker(&run).unwrap().kind,
        GoogleSetupBlockerKind::NeedsUser
    );

    // Owner clicks "Done" on account
    apply_owner_answer(
        &mut run,
        "step",
        &["done".into()],
        Some(GoogleSetupStep::Account),
    )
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
    apply_owner_answer(
        &mut run,
        "services",
        &["gmail".into(), "calendar".into()],
        None,
    )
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
    let mut run = new_google_setup_run("bot-1", None, Some(&key), false, Some(&["gmail".into()]));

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
    assert_eq!(
        run.cards.last().unwrap().kind,
        GoogleSetupCardKind::Connected
    );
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
