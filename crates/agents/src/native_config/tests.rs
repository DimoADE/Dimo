use super::*;

#[test]
fn omp_config_path_ignores_pi_agent_dir() {
    let home = Path::new("/tmp/dimo-home");
    let environment = BTreeMap::from([(
        "PI_CODING_AGENT_DIR".to_string(),
        home.join(".pi")
            .join("agent")
            .to_string_lossy()
            .into_owned(),
    )]);
    assert_eq!(
        omp_config_path(home, &environment),
        home.join(".omp").join("agent").join("config.yml")
    );
}
