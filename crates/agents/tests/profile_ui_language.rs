use agents::{AgentId, BuiltInProfileCatalog};
use workspace_utils::ui_locale;

// Keep the process-wide locale switch isolated from other test binaries.
#[test]
fn existing_profile_follows_language_switches_without_changing_the_login_command() {
    let catalog = BuiltInProfileCatalog::bundled();
    let codex = catalog.profile(&AgentId::parse("codex").unwrap()).unwrap();
    let login = codex
        .management_actions
        .iter()
        .find(|action| action.id == "login")
        .unwrap();

    for (language, label) in [
        ("en", "Sign in with ChatGPT"),
        ("zh-CN", "登录 ChatGPT"),
        ("en", "Sign in with ChatGPT"),
    ] {
        ui_locale::refresh(Some(language));
        assert_eq!(login.label.to_string(), label);
        assert_eq!(&*login.label, label);
        assert_eq!(login.programs[0].args, &["login", "--device-auth"]);
    }
}
