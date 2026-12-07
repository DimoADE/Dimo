use std::path::PathBuf;

use db::models::{
    repo::Repo,
    workspace::Workspace,
    workspace_repo::{RepoWithTargetBranch, WorkspaceRepo},
};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use ts_rs::TS;
use uuid::Uuid;

/// Ownership marker persisted inside every bundle workspace container directory.
pub const BUNDLE_OWNERSHIP_FILE: &str = ".dimo-workspace.json";

/// Schema version for `.dimo-workspace.json` and bundle intent manifests.
pub const BUNDLE_MANIFEST_VERSION: u32 = 1;

// ---------------------------------------------------------------------------
// Public API / TS-exported Types
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LinkedWorktreeRepoInput {
    pub project_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_branch: Option<String>,
    #[serde(default)]
    pub include_uncommitted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BundlePreflightRepoSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_id: Option<Uuid>,
    pub display_name: String,
    pub repo_path: PathBuf,
    pub base_branch: String,
    #[serde(default)]
    pub include_uncommitted: bool,
    #[serde(default)]
    pub is_primary: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, rename_all = "snake_case")]
pub enum BundlePreflightIssueCode {
    DirectoryMissing,
    NotAGitRepo,
    BaseBranchMissing,
    BranchAlreadyCheckedOut,
    BranchAlreadyExists,
    UncommittedPatchUnsupported,
    DuplicateRepo,
    InvalidBranchName,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, rename_all = "snake_case")]
pub enum BundlePreflightSeverity {
    Error,
    Warning,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BundlePreflightIssue {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_id: Option<Uuid>,
    pub display_name: String,
    pub code: BundlePreflightIssueCode,
    pub severity: BundlePreflightSeverity,
    pub message: String,
}

impl BundlePreflightIssue {
    pub(super) fn from_spec(
        spec: &BundlePreflightRepoSpec,
        code: BundlePreflightIssueCode,
        severity: BundlePreflightSeverity,
        message: impl Into<String>,
    ) -> Self {
        Self {
            project_id: spec.project_id,
            repo_id: spec.repo_id,
            display_name: spec.display_name.clone(),
            code,
            severity,
            message: message.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BundlePreflightResult {
    pub ok: bool,
    pub branch: String,
    pub issues: Vec<BundlePreflightIssue>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorkspaceRepoMemberStatus {
    pub repo_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_project_id: Option<Uuid>,
    pub display_name: String,
    pub member_dir_name: String,
    pub worktree_path: PathBuf,
    pub primary_repo_path: PathBuf,
    pub branch: String,
    pub target_branch: String,
    pub is_primary: bool,
    pub exists: bool,
    pub changed_files: usize,
    pub untracked_files: usize,
    pub conflict_files: usize,
    pub ahead: usize,
    pub behind: usize,
    pub has_uncommitted_changes: bool,
    pub has_unmerged_commits: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BundleDeleteResult {
    pub workspace_id: Uuid,
    pub removed_worktrees: Vec<Uuid>,
    pub deleted_branches: Vec<Uuid>,
    pub kept_unmerged_branches: Vec<Uuid>,
}

// ---------------------------------------------------------------------------
// Manifest & Orchestrator Input/Output Types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleOwnershipMember {
    pub repo_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_project_id: Option<Uuid>,
    pub repo_path: PathBuf,
    pub member_dir_name: String,
    pub base_branch: String,
    pub is_primary: bool,
    pub created_branch: bool,
}

impl BundleOwnershipMember {
    pub(super) fn from_spec(spec: &BundleMemberSpec, created_branch: bool) -> Self {
        Self {
            repo_id: spec.repo.id,
            source_project_id: spec.source_project_id,
            repo_path: spec.repo.path.clone(),
            member_dir_name: spec.member_dir_name.clone(),
            base_branch: spec.base_branch.clone(),
            is_primary: spec.is_primary,
            created_branch,
        }
    }

    pub(super) fn from_repo_member(member: &RepoWithTargetBranch) -> Self {
        Self {
            repo_id: member.repo.id,
            source_project_id: member.source_project_id,
            repo_path: member.repo.path.clone(),
            member_dir_name: member.effective_dir_name().to_string(),
            base_branch: member.target_branch.clone(),
            is_primary: member.is_primary,
            created_branch: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleOwnershipManifest {
    pub version: u32,
    pub workspace_id: Uuid,
    pub branch: String,
    pub created_at: String,
    pub members: Vec<BundleOwnershipMember>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct BundleIntentManifest {
    #[serde(default = "default_manifest_version")]
    pub(super) version: u32,
    pub(super) workspace_id: Uuid,
    pub(super) branch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) container_dir: Option<PathBuf>,
    #[serde(default)]
    pub(super) members: Vec<BundleOwnershipMember>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) pending_member: Option<BundleOwnershipMember>,
    #[serde(default)]
    pub(super) delete_branches: bool,
    #[serde(default)]
    pub(super) keep_unmerged_branches: bool,
}

impl BundleIntentManifest {
    pub(super) fn new(
        workspace: &Workspace,
        container_dir: Option<PathBuf>,
        members: Vec<BundleOwnershipMember>,
        pending_member: Option<BundleOwnershipMember>,
        delete_branches: bool,
        keep_unmerged_branches: bool,
    ) -> Self {
        Self {
            version: BUNDLE_MANIFEST_VERSION,
            workspace_id: workspace.id,
            branch: workspace.branch.clone(),
            container_dir,
            members,
            pending_member,
            delete_branches,
            keep_unmerged_branches,
        }
    }
}

fn default_manifest_version() -> u32 {
    BUNDLE_MANIFEST_VERSION
}

#[derive(Debug, Clone)]
pub struct BundleMemberSpec {
    pub repo: Repo,
    pub source_project_id: Option<Uuid>,
    pub member_dir_name: String,
    pub base_branch: String,
    pub include_uncommitted: bool,
    pub is_primary: bool,
}

#[derive(Debug, Clone)]
pub struct CreatedBundle {
    pub container_dir: PathBuf,
    pub manifest: BundleOwnershipManifest,
    pub intent_id: Uuid,
}

#[derive(Debug, Clone)]
pub struct AddBundleMemberInput {
    pub repo: Repo,
    pub source_project_id: Option<Uuid>,
    pub base_branch: String,
    pub include_uncommitted: bool,
}

#[derive(Debug, Clone)]
pub struct AddedBundleMember {
    pub workspace_repo: WorkspaceRepo,
    pub member_dir_name: String,
    pub worktree_path: PathBuf,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct BundleRecoveryReport {
    pub rolled_back_creates: usize,
    pub rolled_back_adds: usize,
    pub completed_adds: usize,
    pub completed_deletes: usize,
    pub failed_recoveries: usize,
}

fn format_preflight_errors(result: &BundlePreflightResult) -> String {
    result
        .issues
        .iter()
        .filter(|i| i.severity == BundlePreflightSeverity::Error)
        .map(|i| format!("{}: {}", i.display_name, i.message))
        .collect::<Vec<_>>()
        .join("; ")
}

#[derive(Debug, Error)]
pub enum WorkspaceBundleError {
    #[error("Bundle preflight failed: {}", format_preflight_errors(.0))]
    PreflightFailed(BundlePreflightResult),
    #[error("Bundle creation failed for repo '{repo_name}': {reason}")]
    CreateFailed {
        repo_name: String,
        reason: String,
        rolled_back: bool,
    },
    #[error("Workspace {0} is not a worktree workspace or has no container_ref")]
    NotAWorktreeWorkspace(Uuid),
    #[error("Repository {0} is already a member of workspace {1}")]
    MemberAlreadyExists(Uuid, Uuid),
    #[error("Cannot delete bundle without force; dirty repositories: {0}")]
    DirtyMembers(String),
    #[error("Unsafe workspace path outside Dimo-owned storage: {0}")]
    UnsafeWorkspacePath(PathBuf),
    #[error("Invalid member directory name: {0}")]
    InvalidMemberDirName(String),
    #[error("Bundle must contain at least one repository")]
    EmptyMembers,
    #[error("Bundle deletion failed: {0}")]
    DeleteFailed(String),
    #[error(transparent)]
    Git(#[from] git::GitServiceError),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Serde(#[from] serde_json::Error),
    #[error("Task join error: {0}")]
    TaskJoin(String),
}
