use std::{future::Future, path::Path};

pub use api_types::{ScriptContext, ScriptRequest, ScriptRequestLanguage};
use tokio::process::Command;
use workspace_utils::{process::group_spawn_no_window, shell::get_shell_command};

use crate::{
    actions::effective_working_dir,
    env::ExecutionEnv,
    executors::{ExecutorError, SpawnedChild},
};

pub trait ScriptRequestExt {
    fn spawn(
        &self,
        current_dir: &Path,
        env: &ExecutionEnv,
    ) -> impl Future<Output = Result<SpawnedChild, ExecutorError>> + Send;
}

impl ScriptRequestExt for ScriptRequest {
    async fn spawn(
        &self,
        current_dir: &Path,
        env: &ExecutionEnv,
    ) -> Result<SpawnedChild, ExecutorError> {
        let effective_dir = effective_working_dir(current_dir, self.working_dir.as_deref());

        let (shell_cmd, shell_arg) = get_shell_command();
        let mut command = Command::new(shell_cmd);
        workspace_utils::process::configure_tokio_command_no_window(&mut command);
        command
            .kill_on_drop(true)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .arg(shell_arg)
            .arg(&self.script)
            .current_dir(&effective_dir);

        // Apply environment variables
        env.apply_to_command(&mut command);

        let child = group_spawn_no_window(&mut command)?;

        Ok(child.into())
    }
}
