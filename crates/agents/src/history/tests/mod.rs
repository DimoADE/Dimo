use std::path::PathBuf;

mod providers_and_stores;
mod sources;
mod text_parsers;

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join("history")
        .join(name)
}
