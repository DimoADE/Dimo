pub mod azure;
pub mod config;
mod detection;
pub mod gitea;
pub mod github;
mod types;

use std::path::Path;

use async_trait::async_trait;
pub use config::{
    GitHostRegistry, GitHostsFileConfig, GiteaInstanceConfig, ParsedGitUrl, RepoGitHostOverride,
};
use db::models::merge::PullRequestInfo;
use detection::detect_provider_from_url;
use enum_dispatch::enum_dispatch;
pub use types::{
    CreatePrRequest, GitHostError, GitHubIssueAuthor, GitHubIssueInfo, GitHubLabel, OpenPrInfo,
    PrComment, PrCommentAuthor, PrReviewComment, ProviderKind, ReviewCommentUser, UnifiedPrComment,
};

use self::{azure::AzureDevOpsProvider, gitea::GiteaProvider, github::GitHubProvider};

#[async_trait]
#[enum_dispatch(GitHostService)]
pub trait GitHostProvider: Send + Sync {
    async fn create_pr(
        &self,
        repo_path: &Path,
        remote_url: &str,
        request: &CreatePrRequest,
    ) -> Result<PullRequestInfo, GitHostError>;

    async fn get_pr_status(&self, pr_url: &str) -> Result<PullRequestInfo, GitHostError>;

    async fn list_prs_for_branch(
        &self,
        repo_path: &Path,
        remote_url: &str,
        branch_name: &str,
    ) -> Result<Vec<PullRequestInfo>, GitHostError>;

    async fn get_pr_comments(
        &self,
        repo_path: &Path,
        remote_url: &str,
        pr_number: i64,
    ) -> Result<Vec<UnifiedPrComment>, GitHostError>;

    async fn list_open_prs(
        &self,
        repo_path: &Path,
        remote_url: &str,
    ) -> Result<Vec<OpenPrInfo>, GitHostError>;

    async fn list_issues(
        &self,
        repo_path: &Path,
        remote_url: &str,
        state: &str,
    ) -> Result<Vec<GitHubIssueInfo>, GitHostError>;

    fn provider_kind(&self) -> ProviderKind;
}

#[enum_dispatch]
pub enum GitHostService {
    GitHub(GitHubProvider),
    AzureDevOps(AzureDevOpsProvider),
    Gitea(GiteaProvider),
}

impl GitHostService {
    pub fn from_url(url: &str) -> Result<Self, GitHostError> {
        Self::from_url_with_registry(url, &GitHostRegistry::load(None))
    }

    pub fn from_url_with_repo(url: &str, repo_path: &Path) -> Result<Self, GitHostError> {
        Self::from_url_with_registry(url, &GitHostRegistry::load(Some(repo_path)))
    }

    pub fn from_url_with_registry(
        url: &str,
        registry: &GitHostRegistry,
    ) -> Result<Self, GitHostError> {
        if let Some(gitea_config) = registry.resolve_gitea(url) {
            return Ok(Self::Gitea(GiteaProvider::new(gitea_config)?));
        }

        match detect_provider_from_url(url) {
            ProviderKind::GitHub => Ok(Self::GitHub(GitHubProvider::new()?)),
            ProviderKind::AzureDevOps => Ok(Self::AzureDevOps(AzureDevOpsProvider::new()?)),
            ProviderKind::Gitea => {
                let fallback = registry
                    .fallback_gitea_for_url(url)
                    .ok_or(GitHostError::UnsupportedProvider)?;
                Ok(Self::Gitea(GiteaProvider::new(fallback)?))
            }
            ProviderKind::Unknown => Err(GitHostError::UnsupportedProvider),
        }
    }
}
