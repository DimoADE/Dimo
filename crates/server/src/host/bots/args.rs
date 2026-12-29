use super::*;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BotListArgs {
    #[serde(default)]
    pub(super) status: Option<BotStatus>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BotIdArgs {
    #[serde(alias = "bot_id")]
    pub(super) bot_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BotScopedQueryArgs {
    #[serde(alias = "bot_id")]
    pub(super) bot_id: String,
    #[serde(default, alias = "group_id")]
    pub(super) group_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BotDeleteArgs {
    #[serde(alias = "bot_id")]
    pub(super) bot_id: String,
    #[serde(default, alias = "delete_home_dir")]
    pub(super) delete_home_dir: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct HomeListFilesArgs {
    #[serde(alias = "bot_id")]
    pub(super) bot_id: String,
    #[serde(default)]
    pub(super) subdir: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct HomeReadFileArgs {
    #[serde(alias = "bot_id")]
    pub(super) bot_id: String,
    #[serde(alias = "relative_path")]
    pub(super) relative_path: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct HomeWriteFileArgs {
    #[serde(alias = "bot_id")]
    pub(super) bot_id: String,
    #[serde(alias = "relative_path")]
    pub(super) relative_path: String,
    pub(super) content: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ExportBundleArgs {
    #[serde(alias = "bot_id")]
    pub(super) bot_id: String,
    #[serde(default, alias = "dest_zip_path")]
    pub(super) dest_zip_path: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ImportBundleArgs {
    #[serde(alias = "archive_path")]
    pub(super) archive_path: String,
    #[serde(default, alias = "override_slug")]
    pub(super) override_slug: Option<String>,
    #[serde(default, alias = "override_name")]
    pub(super) override_name: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ItemsListArgs {
    #[serde(alias = "bot_id")]
    pub(super) bot_id: String,
    #[serde(default, alias = "group_id")]
    pub(super) group_id: Option<String>,
    #[serde(default)]
    pub(super) status: Option<BotItemStatus>,
    #[serde(default)]
    pub(super) limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WorkerRunIdArgs {
    #[serde(alias = "worker_run_id")]
    pub(super) worker_run_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WorkerSteerArgs {
    #[serde(alias = "worker_run_id")]
    pub(super) worker_run_id: String,
    pub(super) instruction: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WorkerCancelArgs {
    #[serde(alias = "worker_run_id")]
    pub(super) worker_run_id: String,
    #[serde(default)]
    pub(super) reason: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WorkerTransferArgs {
    #[serde(alias = "worker_run_id")]
    pub(super) worker_run_id: String,
    #[serde(alias = "target_bot_id")]
    pub(super) target_bot_id: String,
    #[serde(default)]
    pub(super) note: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SessionHandToBotArgs {
    #[serde(alias = "conversation_id")]
    pub(super) conversation_id: String,
    #[serde(alias = "target_bot_id")]
    pub(super) target_bot_id: String,
    #[serde(default)]
    pub(super) title: Option<String>,
    #[serde(default)]
    pub(super) note: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct MemoryTidyRunArgs {
    #[serde(alias = "bot_id")]
    pub(super) bot_id: String,
    #[serde(default, alias = "dry_run")]
    pub(super) dry_run: Option<bool>,
    #[serde(default, alias = "model_override")]
    pub(super) model_override: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct MemoryTidyHistoryArgs {
    #[serde(alias = "bot_id")]
    pub(super) bot_id: String,
    #[serde(default)]
    pub(super) limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct MemoryTidyUndoArgs {
    #[serde(alias = "bot_id")]
    pub(super) bot_id: String,
    #[serde(alias = "run_id")]
    pub(super) run_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AutomationUpdateArgs {
    #[serde(alias = "bot_id")]
    pub(super) bot_id: String,
    #[serde(alias = "automation_id")]
    pub(super) automation_id: String,
    #[serde(default)]
    pub(super) enabled: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub(super) schedule: Option<Option<String>>,
    #[serde(
        default,
        alias = "model_id",
        deserialize_with = "deserialize_double_option"
    )]
    pub(super) model_id: Option<Option<String>>,
    #[serde(default, alias = "config_json")]
    pub(super) config_json: Option<Value>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BotChatSendArgs {
    #[serde(alias = "bot_id")]
    pub(super) bot_id: String,
    #[serde(default)]
    pub(super) content: String,
    #[serde(default)]
    pub(super) images: Vec<String>,
    #[serde(default, alias = "file_refs")]
    pub(super) file_refs: Vec<ConversationFileRef>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BotChatSwitchSessionArgs {
    #[serde(alias = "bot_id")]
    pub(super) bot_id: String,
    #[serde(alias = "conversation_id")]
    pub(super) conversation_id: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ConnectorAccountsListArgs {
    #[serde(default)]
    pub(super) provider: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ConnectorBindingsListArgs {
    #[serde(alias = "owner_kind")]
    pub(super) owner_kind: ConnectorOwnerKind,
    #[serde(alias = "owner_id")]
    pub(super) owner_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ConnectorBindingDeleteArgs {
    #[serde(alias = "owner_kind")]
    pub(super) owner_kind: ConnectorOwnerKind,
    #[serde(alias = "owner_id")]
    pub(super) owner_id: String,
    #[serde(alias = "binding_id")]
    pub(super) binding_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ConnectorOAuthStatusArgs {
    #[serde(alias = "session_id")]
    pub(super) session_id: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GroupListArgs {
    #[serde(default)]
    pub(super) status: Option<BotStatus>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GroupIdArgs {
    #[serde(alias = "group_id")]
    pub(super) group_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GroupDeleteArgs {
    #[serde(alias = "group_id")]
    pub(super) group_id: String,
    #[serde(default, alias = "delete_home_dir")]
    pub(super) delete_home_dir: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GroupItemsListArgs {
    #[serde(alias = "group_id")]
    pub(super) group_id: String,
    #[serde(default)]
    pub(super) status: Option<BotItemStatus>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GroupChatListArgs {
    #[serde(alias = "group_id")]
    pub(super) group_id: String,
    #[serde(default)]
    pub(super) limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GroupChatSendArgs {
    #[serde(alias = "group_id")]
    pub(super) group_id: String,
    #[serde(default)]
    pub(super) content: String,
    #[serde(default, alias = "sender_name")]
    pub(super) sender_name: Option<String>,
    #[serde(default)]
    pub(super) images: Vec<String>,
    #[serde(default, alias = "file_refs")]
    pub(super) file_refs: Vec<ConversationFileRef>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GroupChatSwitchSessionArgs {
    #[serde(alias = "group_id")]
    pub(super) group_id: String,
    #[serde(
        alias = "session_id",
        alias = "conversationId",
        alias = "conversation_id"
    )]
    pub(super) session_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GroupCharterWriteArgs {
    #[serde(alias = "group_id")]
    pub(super) group_id: String,
    pub(super) content: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ConnectorOfferDecideArgs {
    #[serde(alias = "bot_id")]
    pub(super) bot_id: String,
    #[serde(alias = "offer_id")]
    pub(super) offer_id: String,
    #[serde(default)]
    pub(super) decision: Option<String>,
    #[serde(default, alias = "binding_id")]
    pub(super) binding_id: Option<String>,
    #[serde(default, alias = "connector_kind")]
    pub(super) connector_kind: Option<ConnectorBindingKind>,
    #[serde(default, alias = "account_id")]
    pub(super) account_id: Option<String>,
    #[serde(default, alias = "endpoint_url", alias = "endpoint")]
    pub(super) endpoint_url: Option<String>,
    #[serde(default, alias = "config_json")]
    pub(super) config_json: Option<Value>,
    #[serde(default, alias = "allowed_tools")]
    pub(super) allowed_tools: Option<Vec<String>>,
    #[serde(default, alias = "inheritable_by_workers")]
    pub(super) inheritable_by_workers: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GroupHomeListArgs {
    #[serde(alias = "group_id")]
    pub(super) group_id: String,
    #[serde(default, alias = "subdir")]
    pub(super) prefix: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GroupHomeReadArgs {
    #[serde(alias = "group_id")]
    pub(super) group_id: String,
    #[serde(alias = "relativePath", alias = "relative_path")]
    pub(super) path: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GroupHomeWriteArgs {
    #[serde(alias = "group_id")]
    pub(super) group_id: String,
    #[serde(alias = "relativePath", alias = "relative_path")]
    pub(super) path: String,
    pub(super) content: String,
    #[serde(default, alias = "expected_sha256")]
    pub(super) expected_sha256: Option<String>,
}
