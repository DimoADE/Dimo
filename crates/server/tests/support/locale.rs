/// Both the host data directory and UiLocale are process-wide. Re-run just
/// this test with a private home before bootstrapping a host.
pub fn in_isolated_home(test: &str, system_locale: &str) -> bool {
    const CHILD: &str = "DIMO_LOCALE_TEST_CHILD";
    if std::env::var(CHILD).as_deref() == Ok(test) {
        return true;
    }

    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env(CHILD, test)
        .env("HOME", root)
        .env("USERPROFILE", root)
        .env("XDG_CONFIG_HOME", root.join(".config"))
        .env("XDG_DATA_HOME", root.join(".local/share"))
        .env("XDG_CACHE_HOME", root.join(".cache"))
        .env("XDG_STATE_HOME", root.join(".local/state"))
        .env("DIMO_TEAM_SPACES_ROOT", root.join("team-spaces"))
        .env("DIMO_DATA_DIR", root.join("default"))
        .env_remove("LC_ALL")
        .env_remove("LC_MESSAGES")
        .env_remove("LANG")
        .env("DIMO_SYSTEM_LOCALE", system_locale)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    false
}
