use std::{future::Future, path::Path};

pub use api_types::{ExecutorAction, ExecutorActionType};

use crate::{
    actions::script::ScriptRequestExt,
    env::ExecutionEnv,
    executors::{ExecutorError, SpawnedChild},
};
pub mod script;

pub(crate) fn effective_working_dir(
    current_dir: &Path,
    working_dir: Option<&str>,
) -> std::path::PathBuf {
    match working_dir {
        Some(rel_path) => current_dir.join(rel_path),
        None => current_dir.to_path_buf(),
    }
}

pub trait ExecutorActionExt {
    fn spawn(
        &self,
        current_dir: &Path,
        env: &ExecutionEnv,
    ) -> impl Future<Output = Result<SpawnedChild, ExecutorError>> + Send;
}

impl ExecutorActionExt for ExecutorAction {
    async fn spawn(
        &self,
        current_dir: &Path,
        env: &ExecutionEnv,
    ) -> Result<SpawnedChild, ExecutorError> {
        match self.typ() {
            ExecutorActionType::ScriptRequest(request) => request.spawn(current_dir, env).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::effective_working_dir;

    #[test]
    fn effective_working_dir_uses_current_dir_without_override() {
        assert_eq!(
            effective_working_dir(Path::new("/workspace"), None),
            PathBuf::from("/workspace")
        );
    }

    #[test]
    fn effective_working_dir_resolves_relative_override_below_current_dir() {
        assert_eq!(
            effective_working_dir(Path::new("/workspace"), Some("app")),
            PathBuf::from("/workspace").join("app")
        );
    }

    #[test]
    fn effective_working_dir_preserves_nested_relative_components() {
        assert_eq!(
            effective_working_dir(Path::new("/workspace"), Some("apps/web")),
            PathBuf::from("/workspace").join("apps").join("web")
        );
    }
}
