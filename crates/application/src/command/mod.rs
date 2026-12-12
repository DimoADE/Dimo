use std::{str::FromStr, sync::Arc};

use remote_protocol::{
    CommandResponse, ErrorCode, ErrorEnvelope, OperationId, SubscriptionRequest,
    SubscriptionResource,
};
use serde::Deserialize;

use crate::{
    AcceptWorkflowCandidateRequest, ApplicationCore, ArgShape, CancelConversationInputRequest,
    CancelConversationTurn, CancelWorkflowRequest, CompleteWorkflowStepRequest,
    ConversationRepository, CreateChildConversationRequest, CreateConversation,
    CreateConversationWorkspace, DebugWorkflowRequest, DecideWorkflowRequest,
    DismissConversationFeedback, DomainCommand, ForkWorkflowRequest,
    ListConversationFeedbackRequest, ListConversationInputsRequest,
    ListConversationRelationsRequest, ListConversations, ListRecentConversations,
    NoopConversationSubscriptions, PauseWorkflowRequest, PauseWorkflowStepRequest, Principal,
    PublishWorkflowRequest, ReorderConversationInputRequest, RespondConversationPermission,
    RespondConversationQuestion, ResumePausedWorkflowRequest, ResumeWorkflowRequest,
    SalvageConversationFeedback, SetConversationInputEditingRequest, StartConversationTurn,
    StartWorkflowRequest, SteerConversationTurnRequest, SubmitConversationFeedback,
    SubmitConversationInputRequest, SubmitWorkflowStepInputRequest, UpdateConversationInputRequest,
    ValidateWorkflowRequest,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostCommandKind {
    Core,
    Domain,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HostCommandDescriptor {
    pub name: &'static str,
    pub scope: &'static str,
    pub kind: HostCommandKind,
    pub arg_shape: ArgShape,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RegisteredCommand {
    ConversationList,
    ConversationListRecent,
    ConversationCatalog,
    ConversationArchive,
    ConversationSetPinned,
    ConversationDelete,
    ConversationRename,
    ConversationSetStatus,
    ConversationSetSessionMode,
    ConversationSetSessionConfig,
    ConversationWorkspaceCreate,
    ConversationWorkspaceEntries,
    ConversationSlashCommands,
    ConversationCreate,
    ConversationChildCreate,
    ConversationOutput,
    ConversationStartTurn,
    ConversationSteer,
    ConversationSubmitFeedback,
    ConversationListFeedback,
    ConversationSalvageFeedback,
    ConversationDismissFeedback,
    ConversationInputSubmit,
    ConversationInputList,
    ConversationRelationList,
    ConversationInputUpdate,
    ConversationInputReorder,
    ConversationInputCancel,
    ConversationInputSetEditing,
    ConversationRespondPermission,
    ConversationRespondQuestion,
    ConversationCancelTurn,
    ConversationAttach,
    WorkflowPublish,
    WorkflowValidate,
    WorkflowStart,
    WorkflowDebug,
    WorkflowShow,
    WorkflowVersion,
    WorkflowList,
    WorkflowVersions,
    WorkflowRuns,
    WorkflowSteps,
    WorkflowEvents,
    WorkflowCompleteStep,
    WorkflowDecide,
    WorkflowCancel,
    WorkflowResume,
    WorkflowPause,
    WorkflowResumeRun,
    WorkflowAcceptCandidate,
    WorkflowPauseStep,
    WorkflowStepInput,
    WorkflowFork,
    WorkflowDelete,
    Domain(DomainCommand),
}

impl RegisteredCommand {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ConversationList => "conversation_list",
            Self::ConversationListRecent => "conversation_list_recent",
            Self::ConversationCatalog => "conversation_catalog",
            Self::ConversationArchive => "conversation_archive",
            Self::ConversationSetPinned => "conversation_set_pinned",
            Self::ConversationDelete => "conversation_delete",
            Self::ConversationRename => "conversation_rename",
            Self::ConversationSetStatus => "conversation_set_status",
            Self::ConversationSetSessionMode => "conversation_set_session_mode",
            Self::ConversationSetSessionConfig => "conversation_set_session_config_option",
            Self::ConversationWorkspaceCreate => "conversation_workspace_create",
            Self::ConversationWorkspaceEntries => "conversation_workspace_entries",
            Self::ConversationSlashCommands => "conversation_slash_commands",
            Self::ConversationCreate => "conversation_create",
            Self::ConversationChildCreate => "conversation_child_create",
            Self::ConversationOutput => "conversation_output",
            Self::ConversationStartTurn => "conversation_start_turn",
            Self::ConversationSteer => "conversation_steer",
            Self::ConversationSubmitFeedback => "conversation_submit_feedback",
            Self::ConversationListFeedback => "conversation_list_feedback",
            Self::ConversationSalvageFeedback => "conversation_salvage_feedback",
            Self::ConversationDismissFeedback => "conversation_dismiss_feedback",
            Self::ConversationInputSubmit => "conversation_input_submit",
            Self::ConversationInputList => "conversation_input_list",
            Self::ConversationRelationList => "conversation_relation_list",
            Self::ConversationInputUpdate => "conversation_input_update",
            Self::ConversationInputReorder => "conversation_input_reorder",
            Self::ConversationInputCancel => "conversation_input_cancel",
            Self::ConversationInputSetEditing => "conversation_input_set_editing",
            Self::ConversationRespondPermission => "conversation_respond_permission",
            Self::ConversationRespondQuestion => "conversation_respond_question",
            Self::ConversationCancelTurn => "conversation_cancel_turn",
            Self::ConversationAttach => "conversation_attach",
            Self::WorkflowPublish => "workflow_publish",
            Self::WorkflowValidate => "workflow_validate",
            Self::WorkflowStart => "workflow_start",
            Self::WorkflowDebug => "workflow_debug",
            Self::WorkflowShow => "workflow_show",
            Self::WorkflowVersion => "workflow_version",
            Self::WorkflowList => "workflow_list",
            Self::WorkflowVersions => "workflow_versions",
            Self::WorkflowRuns => "workflow_runs",
            Self::WorkflowSteps => "workflow_steps",
            Self::WorkflowEvents => "workflow_events",
            Self::WorkflowCompleteStep => "workflow_complete_step",
            Self::WorkflowDecide => "workflow_decide",
            Self::WorkflowCancel => "workflow_cancel",
            Self::WorkflowResume => "workflow_resume",
            Self::WorkflowPause => "workflow_pause",
            Self::WorkflowResumeRun => "workflow_resume_run",
            Self::WorkflowAcceptCandidate => "workflow_accept_candidate",
            Self::WorkflowPauseStep => "workflow_pause_step",
            Self::WorkflowStepInput => "workflow_step_input",
            Self::WorkflowFork => "workflow_fork",
            Self::WorkflowDelete => "workflow_delete",
            Self::Domain(command) => command.as_str(),
        }
    }

    pub fn host_command_names() -> Vec<&'static str> {
        const CORE: &[RegisteredCommand] = &[
            RegisteredCommand::ConversationList,
            RegisteredCommand::ConversationListRecent,
            RegisteredCommand::ConversationCatalog,
            RegisteredCommand::ConversationArchive,
            RegisteredCommand::ConversationSetPinned,
            RegisteredCommand::ConversationDelete,
            RegisteredCommand::ConversationRename,
            RegisteredCommand::ConversationSetStatus,
            RegisteredCommand::ConversationSetSessionMode,
            RegisteredCommand::ConversationSetSessionConfig,
            RegisteredCommand::ConversationWorkspaceCreate,
            RegisteredCommand::ConversationWorkspaceEntries,
            RegisteredCommand::ConversationSlashCommands,
            RegisteredCommand::ConversationCreate,
            RegisteredCommand::ConversationChildCreate,
            RegisteredCommand::ConversationOutput,
            RegisteredCommand::ConversationStartTurn,
            RegisteredCommand::ConversationSteer,
            RegisteredCommand::ConversationSubmitFeedback,
            RegisteredCommand::ConversationListFeedback,
            RegisteredCommand::ConversationSalvageFeedback,
            RegisteredCommand::ConversationDismissFeedback,
            RegisteredCommand::ConversationInputSubmit,
            RegisteredCommand::ConversationInputList,
            RegisteredCommand::ConversationRelationList,
            RegisteredCommand::ConversationInputUpdate,
            RegisteredCommand::ConversationInputReorder,
            RegisteredCommand::ConversationInputCancel,
            RegisteredCommand::ConversationInputSetEditing,
            RegisteredCommand::ConversationRespondPermission,
            RegisteredCommand::ConversationRespondQuestion,
            RegisteredCommand::ConversationCancelTurn,
            RegisteredCommand::ConversationAttach,
            RegisteredCommand::WorkflowPublish,
            RegisteredCommand::WorkflowValidate,
            RegisteredCommand::WorkflowStart,
            RegisteredCommand::WorkflowDebug,
            RegisteredCommand::WorkflowShow,
            RegisteredCommand::WorkflowVersion,
            RegisteredCommand::WorkflowList,
            RegisteredCommand::WorkflowVersions,
            RegisteredCommand::WorkflowRuns,
            RegisteredCommand::WorkflowSteps,
            RegisteredCommand::WorkflowEvents,
            RegisteredCommand::WorkflowCompleteStep,
            RegisteredCommand::WorkflowDecide,
            RegisteredCommand::WorkflowCancel,
            RegisteredCommand::WorkflowResume,
            RegisteredCommand::WorkflowPause,
            RegisteredCommand::WorkflowResumeRun,
            RegisteredCommand::WorkflowAcceptCandidate,
            RegisteredCommand::WorkflowPauseStep,
            RegisteredCommand::WorkflowStepInput,
            RegisteredCommand::WorkflowFork,
            RegisteredCommand::WorkflowDelete,
        ];
        CORE.iter()
            .map(|command| command.as_str())
            .chain(DomainCommand::ALL.iter().map(|command| command.as_str()))
            .collect()
    }

    pub fn all() -> Vec<Self> {
        Self::host_command_names()
            .into_iter()
            .filter_map(|name| Self::from_str(name).ok())
            .collect()
    }

    pub const fn required_scope(self) -> &'static str {
        match self {
            Self::ConversationList
            | Self::ConversationListRecent
            | Self::ConversationCatalog
            | Self::ConversationOutput
            | Self::ConversationListFeedback
            | Self::ConversationInputList
            | Self::ConversationRelationList => "conversation.read",
            Self::ConversationArchive
            | Self::ConversationSetPinned
            | Self::ConversationDelete
            | Self::ConversationRename
            | Self::ConversationSetStatus
            | Self::ConversationSetSessionMode
            | Self::ConversationSetSessionConfig
            | Self::ConversationWorkspaceCreate
            | Self::ConversationWorkspaceEntries
            | Self::ConversationSlashCommands
            | Self::ConversationCreate
            | Self::ConversationChildCreate
            | Self::ConversationStartTurn
            | Self::ConversationSubmitFeedback
            | Self::ConversationSalvageFeedback
            | Self::ConversationDismissFeedback
            | Self::ConversationInputSubmit
            | Self::ConversationInputUpdate
            | Self::ConversationInputReorder
            | Self::ConversationInputCancel
            | Self::ConversationInputSetEditing => "conversation.write",
            Self::ConversationSteer => "conversation.steer",
            Self::ConversationRespondPermission => "conversation.permission",
            Self::ConversationRespondQuestion => "conversation.question",
            Self::ConversationCancelTurn => "conversation.cancel",
            Self::ConversationAttach => "conversation.attach",
            Self::WorkflowShow
            | Self::WorkflowVersion
            | Self::WorkflowList
            | Self::WorkflowVersions
            | Self::WorkflowRuns
            | Self::WorkflowSteps
            | Self::WorkflowEvents => "workflow.read",
            Self::WorkflowPublish | Self::WorkflowValidate | Self::WorkflowDelete => {
                "workflow.write"
            }
            Self::WorkflowStart
            | Self::WorkflowDebug
            | Self::WorkflowCompleteStep
            | Self::WorkflowCancel
            | Self::WorkflowResume
            | Self::WorkflowPause
            | Self::WorkflowResumeRun
            | Self::WorkflowPauseStep
            | Self::WorkflowStepInput
            | Self::WorkflowFork => "workflow.run",
            Self::WorkflowDecide | Self::WorkflowAcceptCandidate => "workflow.approve",
            Self::Domain(command) => command.required_scope(),
        }
    }

    pub const fn arg_shape(self) -> ArgShape {
        match self {
            Self::ConversationAttach => ArgShape::Request,
            Self::Domain(_) => ArgShape::Compat,
            _ => ArgShape::Compat,
        }
    }

    pub const fn kind(self) -> HostCommandKind {
        match self {
            Self::Domain(_) => HostCommandKind::Domain,
            _ => HostCommandKind::Core,
        }
    }

    pub fn descriptor(self) -> HostCommandDescriptor {
        HostCommandDescriptor {
            name: self.as_str(),
            scope: self.required_scope(),
            kind: self.kind(),
            arg_shape: self.arg_shape(),
        }
    }

    pub fn descriptors() -> Vec<HostCommandDescriptor> {
        Self::all().into_iter().map(Self::descriptor).collect()
    }
}

impl FromStr for RegisteredCommand {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "conversation_list" => Ok(Self::ConversationList),
            "conversation_list_recent" => Ok(Self::ConversationListRecent),
            "conversation_catalog" => Ok(Self::ConversationCatalog),
            "conversation_archive" => Ok(Self::ConversationArchive),
            "conversation_set_pinned" => Ok(Self::ConversationSetPinned),
            "conversation_delete" => Ok(Self::ConversationDelete),
            "conversation_rename" => Ok(Self::ConversationRename),
            "conversation_set_status" => Ok(Self::ConversationSetStatus),
            "conversation_set_session_mode" => Ok(Self::ConversationSetSessionMode),
            "conversation_set_session_config_option" => Ok(Self::ConversationSetSessionConfig),
            "conversation_workspace_create" => Ok(Self::ConversationWorkspaceCreate),
            "conversation_workspace_entries" => Ok(Self::ConversationWorkspaceEntries),
            "conversation_slash_commands" => Ok(Self::ConversationSlashCommands),
            "conversation_create" => Ok(Self::ConversationCreate),
            "conversation_child_create" => Ok(Self::ConversationChildCreate),
            "conversation_output" => Ok(Self::ConversationOutput),
            "conversation_start_turn" => Ok(Self::ConversationStartTurn),
            "conversation_steer" => Ok(Self::ConversationSteer),
            "conversation_submit_feedback" => Ok(Self::ConversationSubmitFeedback),
            "conversation_list_feedback" => Ok(Self::ConversationListFeedback),
            "conversation_salvage_feedback" => Ok(Self::ConversationSalvageFeedback),
            "conversation_dismiss_feedback" => Ok(Self::ConversationDismissFeedback),
            "conversation_input_submit" => Ok(Self::ConversationInputSubmit),
            "conversation_input_list" => Ok(Self::ConversationInputList),
            "conversation_relation_list" => Ok(Self::ConversationRelationList),
            "conversation_input_update" => Ok(Self::ConversationInputUpdate),
            "conversation_input_reorder" => Ok(Self::ConversationInputReorder),
            "conversation_input_cancel" => Ok(Self::ConversationInputCancel),
            "conversation_input_set_editing" => Ok(Self::ConversationInputSetEditing),
            "conversation_respond_permission" => Ok(Self::ConversationRespondPermission),
            "conversation_respond_question" => Ok(Self::ConversationRespondQuestion),
            "conversation_cancel_turn" => Ok(Self::ConversationCancelTurn),
            "conversation_attach" => Ok(Self::ConversationAttach),
            "workflow_publish" => Ok(Self::WorkflowPublish),
            "workflow_validate" => Ok(Self::WorkflowValidate),
            "workflow_start" => Ok(Self::WorkflowStart),
            "workflow_debug" => Ok(Self::WorkflowDebug),
            "workflow_show" => Ok(Self::WorkflowShow),
            "workflow_version" => Ok(Self::WorkflowVersion),
            "workflow_list" => Ok(Self::WorkflowList),
            "workflow_versions" => Ok(Self::WorkflowVersions),
            "workflow_runs" => Ok(Self::WorkflowRuns),
            "workflow_steps" => Ok(Self::WorkflowSteps),
            "workflow_events" => Ok(Self::WorkflowEvents),
            "workflow_complete_step" => Ok(Self::WorkflowCompleteStep),
            "workflow_decide" => Ok(Self::WorkflowDecide),
            "workflow_cancel" => Ok(Self::WorkflowCancel),
            "workflow_resume" => Ok(Self::WorkflowResume),
            "workflow_pause" => Ok(Self::WorkflowPause),
            "workflow_resume_run" => Ok(Self::WorkflowResumeRun),
            "workflow_accept_candidate" => Ok(Self::WorkflowAcceptCandidate),
            "workflow_pause_step" => Ok(Self::WorkflowPauseStep),
            "workflow_step_input" => Ok(Self::WorkflowStepInput),
            "workflow_fork" => Ok(Self::WorkflowFork),
            "workflow_delete" => Ok(Self::WorkflowDelete),
            "plugin.command.invoke" => Ok(Self::Domain(DomainCommand::PluginCommandInvoke)),
            "cancel_prompt_enhancement" => Ok(Self::Domain(DomainCommand::CancelEnhancePrompt)),
            _ => DomainCommand::from_str(value).map(Self::Domain),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConversationListArgs {
    workspace_id: uuid::Uuid,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConversationListRecentArgs {
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    since_days: Option<i64>,
    #[serde(default)]
    project_id: Option<uuid::Uuid>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConversationCreateArgs {
    workspace_id: uuid::Uuid,
    agent_id: String,
    title: Option<String>,
    initial_prompt: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConversationArchiveArgs {
    conversation_id: uuid::Uuid,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConversationSetPinnedArgs {
    conversation_id: uuid::Uuid,
    pinned: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConversationRenameArgs {
    conversation_id: uuid::Uuid,
    title: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConversationSetStatusArgs {
    conversation_id: uuid::Uuid,
    status: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConversationSetSessionModeArgs {
    conversation_id: uuid::Uuid,
    mode_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConversationSetSessionConfigArgs {
    conversation_id: uuid::Uuid,
    key: String,
    value: serde_json::Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConversationWorkspaceCreateArgs {
    project_id: uuid::Uuid,
    name: String,
    branch: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConversationWorkspaceEntriesArgs {
    workspace_id: uuid::Uuid,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConversationSlashCommandsArgs {
    agent_id: String,
    #[serde(default)]
    workspace_id: Option<uuid::Uuid>,
    #[serde(default)]
    conversation_id: Option<uuid::Uuid>,
}

#[derive(Deserialize)]
struct ConversationChildCreateArgs {
    request: CreateChildConversationRequest,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConversationOutputArgs {
    conversation_id: uuid::Uuid,
}

#[derive(Deserialize)]
struct ConversationStartTurnArgs {
    request: StartConversationTurn,
}

#[derive(Deserialize)]
struct ConversationSteerArgs {
    request: SteerConversationTurnRequest,
}

#[derive(Deserialize)]
struct ConversationSubmitFeedbackArgs {
    request: SubmitConversationFeedback,
}

#[derive(Deserialize)]
struct ConversationListFeedbackArgs {
    request: ListConversationFeedbackRequest,
}

#[derive(Deserialize)]
struct ConversationSalvageFeedbackArgs {
    request: SalvageConversationFeedback,
}

#[derive(Deserialize)]
struct ConversationDismissFeedbackArgs {
    request: DismissConversationFeedback,
}

#[derive(Deserialize)]
struct ConversationInputSubmitArgs {
    request: SubmitConversationInputRequest,
}

#[derive(Deserialize)]
struct ConversationInputListArgs {
    request: ListConversationInputsRequest,
}

#[derive(Deserialize)]
struct ConversationRelationListArgs {
    request: ListConversationRelationsRequest,
}

#[derive(Deserialize)]
struct ConversationInputUpdateArgs {
    request: UpdateConversationInputRequest,
}

#[derive(Deserialize)]
struct ConversationInputReorderArgs {
    request: ReorderConversationInputRequest,
}

#[derive(Deserialize)]
struct ConversationInputCancelArgs {
    request: CancelConversationInputRequest,
}

#[derive(Deserialize)]
struct ConversationInputSetEditingArgs {
    request: SetConversationInputEditingRequest,
}

#[derive(Deserialize)]
struct ConversationRespondPermissionArgs {
    request: RespondConversationPermission,
}

#[derive(Deserialize)]
struct ConversationRespondQuestionArgs {
    request: RespondConversationQuestion,
}

#[derive(Deserialize)]
struct ConversationCancelTurnArgs {
    request: CancelConversationTurn,
}

#[derive(Deserialize)]
struct WorkflowPublishArgs {
    request: PublishWorkflowRequest,
}
#[derive(Deserialize)]
struct WorkflowValidateArgs {
    request: ValidateWorkflowRequest,
}
#[derive(Deserialize)]
struct WorkflowStartArgs {
    request: StartWorkflowRequest,
}
#[derive(Deserialize)]
struct WorkflowDebugArgs {
    request: DebugWorkflowRequest,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkflowRunArgs {
    run_id: uuid::Uuid,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkflowVersionArgs {
    version_id: uuid::Uuid,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkflowListArgs {
    #[serde(default = "default_workflow_list_limit")]
    limit: u32,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkflowVersionsArgs {
    definition_id: uuid::Uuid,
    #[serde(default = "default_workflow_list_limit")]
    limit: u32,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkflowDeleteArgs {
    definition_id: uuid::Uuid,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkflowEventsArgs {
    run_id: uuid::Uuid,
    #[serde(default)]
    after_sequence: i64,
    #[serde(default = "default_event_limit")]
    limit: i64,
}
#[derive(Deserialize)]
struct WorkflowCompleteStepArgs {
    request: CompleteWorkflowStepRequest,
}
#[derive(Deserialize)]
struct WorkflowDecideArgs {
    request: DecideWorkflowRequest,
}
#[derive(Deserialize)]
struct WorkflowCancelArgs {
    request: CancelWorkflowRequest,
}
#[derive(Deserialize)]
struct WorkflowResumeArgs {
    request: ResumeWorkflowRequest,
}
#[derive(Deserialize)]
struct WorkflowPauseArgs {
    request: PauseWorkflowRequest,
}
#[derive(Deserialize)]
struct WorkflowResumeRunArgs {
    request: ResumePausedWorkflowRequest,
}
#[derive(Deserialize)]
struct WorkflowAcceptCandidateArgs {
    request: AcceptWorkflowCandidateRequest,
}
#[derive(Deserialize)]
struct WorkflowPauseStepArgs {
    request: PauseWorkflowStepRequest,
}
#[derive(Deserialize)]
struct WorkflowStepInputArgs {
    request: SubmitWorkflowStepInputRequest,
}
#[derive(Deserialize)]
struct WorkflowForkArgs {
    request: ForkWorkflowRequest,
}

const fn default_event_limit() -> i64 {
    200
}

const fn default_workflow_list_limit() -> u32 {
    100
}

mod registry;
pub use registry::CommandRegistry;

#[cfg(test)]
mod tests;
