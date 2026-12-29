//! Gitea hosting service implementation using Gitea REST API v1 directly over HTTP.
//!
//! No external `tea` CLI is required; local and self-hosted Gitea instances
//! (including custom HTTP/SSH ports and subpath mounts) work in parallel with
//! GitHub and Azure DevOps.

use std::{path::Path, time::Duration};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use db::models::merge::{MergeStatus, PullRequestInfo};
use futures::future::join_all;
use reqwest::{Client, Method, Response, StatusCode};
use serde::{Deserialize, Serialize};
use tracing::info;

use super::{
    GitHostProvider,
    config::{GiteaInstanceConfig, ParsedGitUrl},
    types::{
        CreatePrRequest, GitHostError, GitHubIssueAuthor, GitHubIssueInfo, GitHubLabel, OpenPrInfo,
        ProviderKind, UnifiedPrComment,
    },
};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const PAGE_LIMIT: usize = 50;
const MAX_PR_SEARCH_PAGES: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GiteaRepoRef {
    pub owner: String,
    pub repo: String,
}

#[derive(Debug, Clone)]
pub struct GiteaProvider {
    config: GiteaInstanceConfig,
    base_url: String,
    client: Client,
}

impl GiteaProvider {
    pub fn new(config: GiteaInstanceConfig) -> Result<Self, GitHostError> {
        let base_url = config.normalized_base_url();
        if base_url.is_empty() {
            return Err(GitHostError::Repository(
                "Gitea instance base_url cannot be empty".to_string(),
            ));
        }

        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

        let mut builder = Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .user_agent("Dimo")
            .danger_accept_invalid_certs(config.insecure_skip_verify);

        // Local Gitea instances should bypass system HTTP proxies so loopback traffic is never hijacked.
        if ParsedGitUrl::parse(&base_url).is_some_and(|parsed| {
            matches!(parsed.host.as_str(), "localhost" | "127.0.0.1" | "[::1]")
        }) {
            builder = builder.no_proxy();
        }

        let client = builder.build().map_err(|err| {
            GitHostError::Repository(format!(
                "Failed to initialize Gitea HTTP client for {base_url}: {err}"
            ))
        })?;

        Ok(Self {
            config,
            base_url,
            client,
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    fn api_url(&self, path: &str) -> String {
        let trimmed = path.trim_start_matches('/');
        format!("{}/api/v1/{trimmed}", self.base_url)
    }

    /// Extract `(owner, repo)` from a Gitea HTTP(S) or SSH remote URL.
    pub fn parse_repo_from_url(&self, remote_url: &str) -> Result<GiteaRepoRef, GitHostError> {
        let parsed = ParsedGitUrl::parse(remote_url).ok_or_else(|| {
            GitHostError::Repository(format!(
                "Failed to parse Gitea repository URL: {remote_url}"
            ))
        })?;

        let stripped = strip_base_path(&parsed.path, self.config.base_path_prefix().as_deref());
        let segments: Vec<&str> = stripped
            .trim_matches('/')
            .split('/')
            .filter(|s| !s.is_empty())
            .collect();

        if segments.len() < 2 {
            return Err(GitHostError::Repository(format!(
                "Invalid Gitea repository URL (expected owner/repo): {remote_url}"
            )));
        }

        let owner = segments[0].to_string();
        let repo = segments[1]
            .strip_suffix(".git")
            .unwrap_or(segments[1])
            .to_string();
        if owner.is_empty() || repo.is_empty() {
            return Err(GitHostError::Repository(format!(
                "Invalid Gitea repository URL (empty owner or repo): {remote_url}"
            )));
        }

        Ok(GiteaRepoRef { owner, repo })
    }

    /// Extract `(owner, repo, pr_number)` from a Gitea PR URL such as
    /// `http://localhost:3000/owner/repo/pulls/42`.
    pub fn parse_pr_url(&self, pr_url: &str) -> Result<(GiteaRepoRef, i64), GitHostError> {
        let parsed = ParsedGitUrl::parse(pr_url).ok_or_else(|| {
            GitHostError::PullRequest(format!("Failed to parse Gitea PR URL: {pr_url}"))
        })?;

        let stripped = strip_base_path(&parsed.path, self.config.base_path_prefix().as_deref());
        let segments: Vec<&str> = stripped
            .trim_matches('/')
            .split('/')
            .filter(|s| !s.is_empty())
            .collect();

        if segments.len() < 4 || (segments[2] != "pulls" && segments[2] != "pull") {
            return Err(GitHostError::PullRequest(format!(
                "Invalid Gitea PR URL (expected /owner/repo/pulls/<number>): {pr_url}"
            )));
        }

        let pr_number = segments[3].parse::<i64>().map_err(|err| {
            GitHostError::PullRequest(format!("Invalid Gitea PR number in URL '{pr_url}': {err}"))
        })?;

        Ok((
            GiteaRepoRef {
                owner: segments[0].to_string(),
                repo: segments[1].to_string(),
            },
            pr_number,
        ))
    }

    async fn send_json<T: serde::de::DeserializeOwned>(
        &self,
        method: Method,
        api_path: &str,
        query: &[(&str, String)],
        body: Option<&impl Serialize>,
    ) -> Result<T, GitHostError> {
        let url = self.api_url(api_path);
        let mut req = self.client.request(method, &url);
        if !query.is_empty() {
            req = req.query(query);
        }
        if let Some(token) = self
            .config
            .token
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
        {
            req = req.header("Authorization", format!("token {token}"));
        }
        if let Some(payload) = body {
            req = req.json(payload);
        }

        let response = req.send().await.map_err(|err| {
            GitHostError::PullRequest(format!(
                "Failed to connect to Gitea at {}: {err}",
                self.base_url
            ))
        })?;

        self.parse_response(response, api_path).await
    }

    async fn parse_response<T: serde::de::DeserializeOwned>(
        &self,
        response: Response,
        api_path: &str,
    ) -> Result<T, GitHostError> {
        let status = response.status();
        let text = response.text().await.unwrap_or_default();

        if status.is_success() {
            return serde_json::from_str::<T>(&text).map_err(|err| {
                GitHostError::UnexpectedOutput(format!(
                    "Failed to parse Gitea API response from {api_path}: {err}"
                ))
            });
        }

        let detail = extract_gitea_error_message(&text);
        Err(match status {
            StatusCode::UNAUTHORIZED => GitHostError::AuthFailed(format!(
                "Gitea authentication failed (HTTP 401) for {}: {detail}. Configure a Gitea Personal Access Token via git_hosts.json, GITEA_TOKEN, or `git config dimo.giteaToken`.",
                self.base_url
            )),
            StatusCode::FORBIDDEN => GitHostError::InsufficientPermissions(format!(
                "Gitea access forbidden (HTTP 403) for {}: {detail}",
                self.base_url
            )),
            StatusCode::NOT_FOUND => GitHostError::RepoNotFoundOrNoAccess(format!(
                "Gitea resource not found (HTTP 404) at {api_path}: {detail}"
            )),
            _ => GitHostError::PullRequest(format!(
                "Gitea API error (HTTP {}) at {api_path}: {detail}",
                status.as_u16()
            )),
        })
    }

    async fn fetch_issue_comments(
        &self,
        repo: &GiteaRepoRef,
        pr_number: i64,
    ) -> Result<Vec<GiteaIssueComment>, GitHostError> {
        let path = format!(
            "repos/{}/{}/issues/{pr_number}/comments",
            repo.owner, repo.repo
        );
        self.send_json::<Vec<GiteaIssueComment>>(Method::GET, &path, &[], None::<&()>)
            .await
    }

    async fn fetch_pr_reviews(
        &self,
        repo: &GiteaRepoRef,
        pr_number: i64,
    ) -> Result<Vec<GiteaPullReview>, GitHostError> {
        let path = format!(
            "repos/{}/{}/pulls/{pr_number}/reviews",
            repo.owner, repo.repo
        );
        self.send_json::<Vec<GiteaPullReview>>(Method::GET, &path, &[], None::<&()>)
            .await
    }

    async fn fetch_review_comments(
        &self,
        repo: &GiteaRepoRef,
        pr_number: i64,
        review_id: i64,
    ) -> Result<Vec<GiteaPullReviewComment>, GitHostError> {
        let path = format!(
            "repos/{}/{}/pulls/{pr_number}/reviews/{review_id}/comments",
            repo.owner, repo.repo
        );
        self.send_json::<Vec<GiteaPullReviewComment>>(Method::GET, &path, &[], None::<&()>)
            .await
    }

    fn pr_to_info(&self, repo: &GiteaRepoRef, pr: GiteaPullRequest) -> PullRequestInfo {
        let status = if pr.merged {
            MergeStatus::Merged
        } else {
            match pr.state.to_ascii_lowercase().as_str() {
                "open" => MergeStatus::Open,
                "closed" => MergeStatus::Closed,
                _ => MergeStatus::Unknown,
            }
        };

        let url = pr
            .html_url
            .filter(|u| !u.is_empty())
            .or_else(|| pr.url.filter(|u| !u.is_empty()))
            .unwrap_or_else(|| {
                format!(
                    "{}/{}/{}/pulls/{}",
                    self.base_url, repo.owner, repo.repo, pr.number
                )
            });

        PullRequestInfo {
            number: pr.number,
            url,
            status,
            merged_at: pr.merged_at,
            merge_commit_sha: pr.merge_commit_sha.filter(|sha| !sha.is_empty()),
        }
    }
}

#[async_trait]
impl GitHostProvider for GiteaProvider {
    async fn create_pr(
        &self,
        _repo_path: &Path,
        remote_url: &str,
        request: &CreatePrRequest,
    ) -> Result<PullRequestInfo, GitHostError> {
        let target_repo = self.parse_repo_from_url(remote_url)?;

        let head = if let Some(ref head_url) = request.head_repo_url {
            match self.parse_repo_from_url(head_url) {
                Ok(head_repo) if head_repo.owner != target_repo.owner => {
                    format!("{}:{}", head_repo.owner, request.head_branch)
                }
                _ => request.head_branch.clone(),
            }
        } else {
            request.head_branch.clone()
        };

        // Gitea uses a "WIP:" title prefix convention to mark draft pull requests.
        let title = if request.draft.unwrap_or(false)
            && !request.title.to_ascii_lowercase().starts_with("wip:")
        {
            format!("WIP: {}", request.title)
        } else {
            request.title.clone()
        };

        let payload = GiteaCreatePullRequest {
            title,
            body: request.body.clone().unwrap_or_default(),
            head,
            base: request.base_branch.clone(),
        };

        let path = format!("repos/{}/{}/pulls", target_repo.owner, target_repo.repo);
        let created: GiteaPullRequest = self
            .send_json(Method::POST, &path, &[], Some(&payload))
            .await?;

        let info = self.pr_to_info(&target_repo, created);
        info!(
            "Created Gitea PR #{} on {} for branch {}",
            info.number, self.base_url, request.head_branch
        );
        Ok(info)
    }

    async fn get_pr_status(&self, pr_url: &str) -> Result<PullRequestInfo, GitHostError> {
        let (repo, pr_number) = self.parse_pr_url(pr_url)?;
        let path = format!("repos/{}/{}/pulls/{pr_number}", repo.owner, repo.repo);
        let pr: GiteaPullRequest = self.send_json(Method::GET, &path, &[], None::<&()>).await?;
        Ok(self.pr_to_info(&repo, pr))
    }

    async fn list_prs_for_branch(
        &self,
        _repo_path: &Path,
        remote_url: &str,
        branch_name: &str,
    ) -> Result<Vec<PullRequestInfo>, GitHostError> {
        let repo = self.parse_repo_from_url(remote_url)?;
        let path = format!("repos/{}/{}/pulls", repo.owner, repo.repo);
        let mut matched = Vec::new();

        for page in 1..=MAX_PR_SEARCH_PAGES {
            let query = [
                ("state", "all".to_string()),
                ("limit", PAGE_LIMIT.to_string()),
                ("page", page.to_string()),
            ];
            let prs: Vec<GiteaPullRequest> = self
                .send_json(Method::GET, &path, &query, None::<&()>)
                .await?;
            let count = prs.len();

            for pr in prs {
                let head_matches = pr.head.as_ref().is_some_and(|h| {
                    h.ref_name == branch_name
                        || h.label.as_deref().is_some_and(|label| {
                            label == branch_name || label.ends_with(&format!(":{branch_name}"))
                        })
                });
                if head_matches {
                    matched.push(self.pr_to_info(&repo, pr));
                }
            }

            if count < PAGE_LIMIT {
                break;
            }
        }

        Ok(matched)
    }

    async fn get_pr_comments(
        &self,
        _repo_path: &Path,
        remote_url: &str,
        pr_number: i64,
    ) -> Result<Vec<UnifiedPrComment>, GitHostError> {
        let repo = self.parse_repo_from_url(remote_url)?;

        let (issue_comments_res, reviews_res) = tokio::join!(
            self.fetch_issue_comments(&repo, pr_number),
            self.fetch_pr_reviews(&repo, pr_number)
        );

        let issue_comments = issue_comments_res?;
        let reviews = reviews_res?;

        let mut unified = Vec::new();

        for comment in issue_comments {
            unified.push(UnifiedPrComment::General {
                id: comment.id.to_string(),
                author: comment
                    .user
                    .as_ref()
                    .map(GiteaUser::display_login)
                    .unwrap_or_else(|| "unknown".to_string()),
                author_association: None,
                body: comment.body,
                created_at: comment.created_at.unwrap_or_else(Utc::now),
                url: comment.html_url.filter(|u| !u.is_empty()),
            });
        }

        let review_comment_fetches: Vec<_> = reviews
            .iter()
            .filter(|r| r.comments_count.unwrap_or(1) > 0)
            .map(|r| self.fetch_review_comments(&repo, pr_number, r.id))
            .collect();
        let review_comment_results = join_all(review_comment_fetches).await;

        for review in &reviews {
            if !review.body.trim().is_empty() {
                unified.push(UnifiedPrComment::General {
                    id: format!("review-{}", review.id),
                    author: review
                        .user
                        .as_ref()
                        .map(GiteaUser::display_login)
                        .unwrap_or_else(|| "unknown".to_string()),
                    author_association: None,
                    body: review.body.clone(),
                    created_at: review.submitted_at.unwrap_or_else(Utc::now),
                    url: review.html_url.clone().filter(|u| !u.is_empty()),
                });
            }
        }

        for result in review_comment_results {
            for comment in result? {
                let (line, side) = if let Some(new_line) = comment.new_line_num.filter(|&n| n > 0) {
                    (Some(new_line), Some("RIGHT".to_string()))
                } else if let Some(old_line) = comment.old_line_num.filter(|&n| n > 0) {
                    (Some(old_line), Some("LEFT".to_string()))
                } else {
                    (comment.position.filter(|&n| n > 0), None)
                };

                unified.push(UnifiedPrComment::Review {
                    id: comment.id,
                    author: comment
                        .user
                        .as_ref()
                        .map(GiteaUser::display_login)
                        .unwrap_or_else(|| "unknown".to_string()),
                    author_association: None,
                    body: comment.body,
                    created_at: comment.created_at.unwrap_or_else(Utc::now),
                    url: comment.html_url.filter(|u| !u.is_empty()),
                    path: comment.path,
                    line,
                    side,
                    diff_hunk: comment.diff_hunk.filter(|h| !h.is_empty()),
                });
            }
        }

        unified.sort_by_key(|c| c.created_at());
        Ok(unified)
    }

    async fn list_open_prs(
        &self,
        _repo_path: &Path,
        remote_url: &str,
    ) -> Result<Vec<OpenPrInfo>, GitHostError> {
        let repo = self.parse_repo_from_url(remote_url)?;
        let path = format!("repos/{}/{}/pulls", repo.owner, repo.repo);
        let query = [
            ("state", "open".to_string()),
            ("limit", PAGE_LIMIT.to_string()),
        ];
        let prs: Vec<GiteaPullRequest> = self
            .send_json(Method::GET, &path, &query, None::<&()>)
            .await?;

        Ok(prs
            .into_iter()
            .map(|pr| {
                let url = pr
                    .html_url
                    .filter(|u| !u.is_empty())
                    .or_else(|| pr.url.filter(|u| !u.is_empty()))
                    .unwrap_or_else(|| {
                        format!(
                            "{}/{}/{}/pulls/{}",
                            self.base_url, repo.owner, repo.repo, pr.number
                        )
                    });
                OpenPrInfo {
                    number: pr.number,
                    url,
                    title: pr.title,
                    head_branch: pr.head.map(|h| h.ref_name).unwrap_or_default(),
                    base_branch: pr.base.map(|b| b.ref_name).unwrap_or_default(),
                }
            })
            .collect())
    }

    async fn list_issues(
        &self,
        _repo_path: &Path,
        remote_url: &str,
        state: &str,
    ) -> Result<Vec<GitHubIssueInfo>, GitHostError> {
        let repo = self.parse_repo_from_url(remote_url)?;
        let normalized_state = match state.trim().to_ascii_lowercase().as_str() {
            "closed" => "closed",
            "all" => "all",
            _ => "open",
        };
        let path = format!("repos/{}/{}/issues", repo.owner, repo.repo);
        let query = [
            ("type", "issues".to_string()),
            ("state", normalized_state.to_string()),
            ("limit", PAGE_LIMIT.to_string()),
        ];

        let issues: Vec<GiteaIssue> = self
            .send_json(Method::GET, &path, &query, None::<&()>)
            .await?;

        Ok(issues
            .into_iter()
            // Older Gitea versions may still include PR entries in `/issues`
            .filter(|issue| issue.pull_request.is_none())
            .map(|issue| {
                let url = issue
                    .html_url
                    .filter(|u| !u.is_empty())
                    .or_else(|| issue.url.filter(|u| !u.is_empty()))
                    .unwrap_or_else(|| {
                        format!(
                            "{}/{}/{}/issues/{}",
                            self.base_url, repo.owner, repo.repo, issue.number
                        )
                    });
                GitHubIssueInfo {
                    number: issue.number,
                    title: issue.title,
                    url,
                    state: issue.state.to_ascii_uppercase(),
                    created_at: issue.created_at.unwrap_or_else(Utc::now),
                    author: GitHubIssueAuthor {
                        login: issue
                            .user
                            .as_ref()
                            .map(GiteaUser::display_login)
                            .unwrap_or_else(|| "unknown".to_string()),
                    },
                    labels: issue
                        .labels
                        .into_iter()
                        .map(|label| GitHubLabel {
                            name: label.name,
                            color: label.color.trim_start_matches('#').to_string(),
                        })
                        .collect(),
                    comments_count: issue.comments,
                }
            })
            .collect())
    }

    fn provider_kind(&self) -> ProviderKind {
        ProviderKind::Gitea
    }
}

fn strip_base_path<'a>(path: &'a str, base_prefix: Option<&str>) -> &'a str {
    let trimmed = path.trim_start_matches('/');
    let Some(prefix) = base_prefix
        .map(|p| p.trim_matches('/'))
        .filter(|p| !p.is_empty())
    else {
        return trimmed;
    };
    trimmed
        .strip_prefix(prefix)
        .and_then(|rest| rest.strip_prefix('/'))
        .unwrap_or(trimmed)
}

fn extract_gitea_error_message(body: &str) -> String {
    #[derive(Deserialize)]
    struct GiteaErrorBody {
        message: Option<String>,
    }

    if let Ok(parsed) = serde_json::from_str::<GiteaErrorBody>(body.trim())
        && let Some(msg) = parsed.message.filter(|m| !m.trim().is_empty())
    {
        return msg;
    }

    let trimmed = body.trim();
    if trimmed.is_empty() {
        "empty response body".to_string()
    } else {
        trimmed.chars().take(300).collect()
    }
}

#[derive(Serialize)]
struct GiteaCreatePullRequest {
    title: String,
    body: String,
    head: String,
    base: String,
}

#[derive(Deserialize)]
struct GiteaUser {
    #[serde(default)]
    login: String,
    #[serde(default)]
    username: String,
}

impl GiteaUser {
    fn display_login(&self) -> String {
        if !self.login.is_empty() {
            self.login.clone()
        } else if !self.username.is_empty() {
            self.username.clone()
        } else {
            "unknown".to_string()
        }
    }
}

#[derive(Deserialize)]
struct GiteaPrBranch {
    #[serde(rename = "ref", default)]
    ref_name: String,
    #[serde(default)]
    label: Option<String>,
}

#[derive(Deserialize)]
struct GiteaPullRequest {
    number: i64,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    title: String,
    #[serde(default)]
    state: String,
    #[serde(default)]
    merged: bool,
    #[serde(default)]
    merged_at: Option<DateTime<Utc>>,
    #[serde(default)]
    merge_commit_sha: Option<String>,
    #[serde(default)]
    head: Option<GiteaPrBranch>,
    #[serde(default)]
    base: Option<GiteaPrBranch>,
}

#[derive(Deserialize)]
struct GiteaLabel {
    #[serde(default)]
    name: String,
    #[serde(default)]
    color: String,
}

#[derive(Deserialize)]
struct GiteaIssue {
    number: i64,
    #[serde(default)]
    title: String,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    state: String,
    #[serde(default)]
    created_at: Option<DateTime<Utc>>,
    #[serde(default)]
    user: Option<GiteaUser>,
    #[serde(default)]
    labels: Vec<GiteaLabel>,
    #[serde(default)]
    comments: i64,
    #[serde(default)]
    pull_request: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct GiteaIssueComment {
    id: i64,
    #[serde(default)]
    user: Option<GiteaUser>,
    #[serde(default)]
    body: String,
    #[serde(default)]
    created_at: Option<DateTime<Utc>>,
    #[serde(default)]
    html_url: Option<String>,
}

#[derive(Deserialize)]
struct GiteaPullReview {
    id: i64,
    #[serde(default)]
    user: Option<GiteaUser>,
    #[serde(default)]
    body: String,
    #[serde(default)]
    submitted_at: Option<DateTime<Utc>>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    comments_count: Option<i64>,
}

#[derive(Deserialize)]
struct GiteaPullReviewComment {
    id: i64,
    #[serde(default)]
    user: Option<GiteaUser>,
    #[serde(default)]
    body: String,
    #[serde(default)]
    created_at: Option<DateTime<Utc>>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    path: String,
    #[serde(default)]
    position: Option<i64>,
    #[serde(default)]
    old_line_num: Option<i64>,
    #[serde(default)]
    new_line_num: Option<i64>,
    #[serde(default)]
    diff_hunk: Option<String>,
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use serde_json::json;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    use super::*;
    use crate::services::git_host::{GitHostRegistry, GitHostService};

    #[derive(Debug, Clone)]
    struct RecordedRequest {
        method: String,
        target: String,
        auth_header: Option<String>,
        body: String,
    }

    async fn start_mock_gitea_server<F>(
        handler: F,
    ) -> (
        String,
        Arc<Mutex<Vec<RecordedRequest>>>,
        tokio::task::JoinHandle<()>,
    )
    where
        F: Fn(&RecordedRequest) -> (u16, String) + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local addr");
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let recorded_clone = recorded.clone();
        let handler = Arc::new(handler);

        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let recorded_req = recorded_clone.clone();
                let handler = handler.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    let header_end = loop {
                        let n = match stream.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => n,
                        };
                        buf.extend_from_slice(&chunk[..n]);
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break pos;
                        }
                    };

                    let header_text = String::from_utf8_lossy(&buf[..header_end]).to_string();
                    let mut lines = header_text.lines();
                    let request_line = lines.next().unwrap_or_default();
                    let mut parts = request_line.split_whitespace();
                    let method = parts.next().unwrap_or_default().to_string();
                    let target = parts.next().unwrap_or_default().to_string();

                    let mut content_length = 0usize;
                    let mut auth_header = None;
                    for line in lines {
                        if let Some((k, v)) = line.split_once(':') {
                            let key = k.trim().to_ascii_lowercase();
                            let val = v.trim().to_string();
                            if key == "content-length" {
                                content_length = val.parse().unwrap_or(0);
                            } else if key == "authorization" {
                                auth_header = Some(val);
                            }
                        }
                    }

                    let body_start = header_end + 4;
                    while buf.len() < body_start + content_length {
                        let n = match stream.read(&mut chunk).await {
                            Ok(0) | Err(_) => break,
                            Ok(n) => n,
                        };
                        buf.extend_from_slice(&chunk[..n]);
                    }
                    let body = String::from_utf8_lossy(
                        &buf[body_start..(body_start + content_length).min(buf.len())],
                    )
                    .to_string();

                    let req = RecordedRequest {
                        method,
                        target,
                        auth_header,
                        body,
                    };
                    let (status, resp_body) = handler(&req);
                    recorded_req.lock().unwrap().push(req);

                    let reason = match status {
                        200 => "OK",
                        201 => "Created",
                        401 => "Unauthorized",
                        403 => "Forbidden",
                        404 => "Not Found",
                        _ => "Error",
                    };
                    let response = format!(
                        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                        resp_body.len()
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });

        (
            format!("http://127.0.0.1:{}", addr.port()),
            recorded,
            handle,
        )
    }

    #[test]
    fn parses_remote_and_pr_urls_including_subpath_and_ssh() {
        let provider = GiteaProvider::new(GiteaInstanceConfig {
            base_url: "http://localhost:3000".to_string(),
            token: None,
            ssh_host: Some("localhost:2222".to_string()),
            aliases: vec![],
            insecure_skip_verify: false,
        })
        .unwrap();

        assert_eq!(
            provider
                .parse_repo_from_url("http://localhost:3000/alice/demo.git")
                .unwrap(),
            GiteaRepoRef {
                owner: "alice".to_string(),
                repo: "demo".to_string(),
            }
        );
        assert_eq!(
            provider
                .parse_repo_from_url("git@git.local:team/service.git")
                .unwrap(),
            GiteaRepoRef {
                owner: "team".to_string(),
                repo: "service".to_string(),
            }
        );
        assert_eq!(
            provider
                .parse_repo_from_url("ssh://git@localhost:2222/team/service.git")
                .unwrap(),
            GiteaRepoRef {
                owner: "team".to_string(),
                repo: "service".to_string(),
            }
        );
        assert_eq!(
            provider
                .parse_pr_url("http://localhost:3000/alice/demo/pulls/42")
                .unwrap(),
            (
                GiteaRepoRef {
                    owner: "alice".to_string(),
                    repo: "demo".to_string(),
                },
                42
            )
        );

        let subpath_provider = GiteaProvider::new(GiteaInstanceConfig {
            base_url: "https://git.corp.lan/gitea".to_string(),
            token: None,
            ssh_host: None,
            aliases: vec![],
            insecure_skip_verify: false,
        })
        .unwrap();
        assert_eq!(
            subpath_provider
                .parse_repo_from_url("https://git.corp.lan/gitea/org/app.git")
                .unwrap(),
            GiteaRepoRef {
                owner: "org".to_string(),
                repo: "app".to_string(),
            }
        );
        assert_eq!(
            subpath_provider
                .parse_pr_url("https://git.corp.lan/gitea/org/app/pulls/9")
                .unwrap(),
            (
                GiteaRepoRef {
                    owner: "org".to_string(),
                    repo: "app".to_string(),
                },
                9
            )
        );
    }

    #[tokio::test]
    async fn gitea_provider_end_to_end_rest_operations() {
        let (base_url, recorded, server_handle) = start_mock_gitea_server(|req| {
            let path = req.target.split('?').next().unwrap_or("");
            match (req.method.as_str(), path) {
                ("GET", "/api/v1/repos/alice/demo/pulls") if req.target.contains("state=open") => (
                    200,
                    json!([
                        {
                            "number": 7,
                            "html_url": "http://localhost:3000/alice/demo/pulls/7",
                            "title": "Add local Gitea support",
                            "state": "open",
                            "merged": false,
                            "head": { "ref": "feat/gitea", "label": "alice:feat/gitea" },
                            "base": { "ref": "main" }
                        }
                    ])
                    .to_string(),
                ),
                ("GET", "/api/v1/repos/alice/demo/pulls") if req.target.contains("state=all") => (
                    200,
                    json!([
                        {
                            "number": 7,
                            "html_url": "http://localhost:3000/alice/demo/pulls/7",
                            "title": "Add local Gitea support",
                            "state": "open",
                            "merged": false,
                            "head": { "ref": "feat/gitea", "label": "alice:feat/gitea" },
                            "base": { "ref": "main" }
                        },
                        {
                            "number": 5,
                            "html_url": "http://localhost:3000/alice/demo/pulls/5",
                            "title": "Other branch",
                            "state": "closed",
                            "merged": true,
                            "head": { "ref": "other", "label": "alice:other" },
                            "base": { "ref": "main" }
                        }
                    ])
                    .to_string(),
                ),
                ("GET", "/api/v1/repos/alice/demo/pulls/7") => (
                    200,
                    json!({
                        "number": 7,
                        "html_url": "http://localhost:3000/alice/demo/pulls/7",
                        "title": "Add local Gitea support",
                        "state": "closed",
                        "merged": true,
                        "merged_at": "2026-01-02T03:04:05Z",
                        "merge_commit_sha": "abc123def",
                        "head": { "ref": "feat/gitea" },
                        "base": { "ref": "main" }
                    })
                    .to_string(),
                ),
                ("POST", "/api/v1/repos/alice/demo/pulls") => (
                    201,
                    json!({
                        "number": 8,
                        "html_url": "http://localhost:3000/alice/demo/pulls/8",
                        "title": "WIP: Draft PR",
                        "state": "open",
                        "merged": false,
                        "head": { "ref": "feat/new" },
                        "base": { "ref": "main" }
                    })
                    .to_string(),
                ),
                ("GET", "/api/v1/repos/alice/demo/issues") => (
                    200,
                    json!([
                        {
                            "number": 12,
                            "title": "Bug in parser",
                            "html_url": "http://localhost:3000/alice/demo/issues/12",
                            "state": "open",
                            "created_at": "2026-01-01T10:00:00Z",
                            "user": { "login": "alice" },
                            "labels": [{ "name": "bug", "color": "#d73a4a" }],
                            "comments": 3
                        },
                        {
                            "number": 7,
                            "title": "PR leaked in issues endpoint",
                            "html_url": "http://localhost:3000/alice/demo/pulls/7",
                            "state": "open",
                            "pull_request": { "merged": false }
                        }
                    ])
                    .to_string(),
                ),
                ("GET", "/api/v1/repos/alice/demo/issues/7/comments") => (
                    200,
                    json!([
                        {
                            "id": 101,
                            "user": { "login": "bob" },
                            "body": "Looks good overall!",
                            "created_at": "2026-01-01T12:00:00Z",
                            "html_url": "http://localhost:3000/alice/demo/pulls/7#issuecomment-101"
                        }
                    ])
                    .to_string(),
                ),
                ("GET", "/api/v1/repos/alice/demo/pulls/7/reviews") => (
                    200,
                    json!([
                        {
                            "id": 201,
                            "user": { "login": "carol" },
                            "body": "One small nit",
                            "submitted_at": "2026-01-01T11:00:00Z",
                            "html_url": "http://localhost:3000/alice/demo/pulls/7#pullrequestreview-201",
                            "comments_count": 1
                        }
                    ])
                    .to_string(),
                ),
                ("GET", "/api/v1/repos/alice/demo/pulls/7/reviews/201/comments") => (
                    200,
                    json!([
                        {
                            "id": 301,
                            "user": { "login": "carol" },
                            "body": "Rename this variable",
                            "created_at": "2026-01-01T11:30:00Z",
                            "html_url": "http://localhost:3000/alice/demo/pulls/7#discussion_r301",
                            "path": "src/main.rs",
                            "new_line_num": 42,
                            "diff_hunk": "@@ -40,3 +40,3 @@"
                        }
                    ])
                    .to_string(),
                ),
                _ => (404, json!({ "message": "Not Found" }).to_string()),
            }
        })
        .await;

        let registry = GitHostRegistry::new(vec![GiteaInstanceConfig {
            base_url: base_url.clone(),
            token: Some("secret-gitea-pat".to_string()),
            ssh_host: Some("git.local".to_string()),
            aliases: vec![],
            insecure_skip_verify: false,
        }]);

        // Verify parallel routing: GitHub -> GitHub, local Gitea -> Gitea
        let gh_service = GitHostService::from_url_with_registry(
            "https://github.com/octocat/hello-world.git",
            &registry,
        )
        .expect("GitHub service");
        assert_eq!(gh_service.provider_kind(), ProviderKind::GitHub);

        let remote_url = format!("{base_url}/alice/demo.git");
        let service =
            GitHostService::from_url_with_registry(&remote_url, &registry).expect("Gitea service");
        assert_eq!(service.provider_kind(), ProviderKind::Gitea);

        let dummy_path = Path::new(".");

        // 1. list_open_prs
        let open_prs = service
            .list_open_prs(dummy_path, &remote_url)
            .await
            .unwrap();
        assert_eq!(open_prs.len(), 1);
        assert_eq!(open_prs[0].number, 7);
        assert_eq!(open_prs[0].head_branch, "feat/gitea");
        assert_eq!(open_prs[0].base_branch, "main");

        // 2. list_issues (filters out PR entries, normalizes state & label color)
        let issues = service
            .list_issues(dummy_path, &remote_url, "open")
            .await
            .unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].number, 12);
        assert_eq!(issues[0].state, "OPEN");
        assert_eq!(issues[0].author.login, "alice");
        assert_eq!(issues[0].labels[0].color, "d73a4a");
        assert_eq!(issues[0].comments_count, 3);

        // 3. list_prs_for_branch
        let branch_prs = service
            .list_prs_for_branch(dummy_path, &remote_url, "feat/gitea")
            .await
            .unwrap();
        assert_eq!(branch_prs.len(), 1);
        assert_eq!(branch_prs[0].number, 7);

        // 4. get_pr_status
        let pr_url = format!("{base_url}/alice/demo/pulls/7");
        let status = service.get_pr_status(&pr_url).await.unwrap();
        assert!(matches!(status.status, MergeStatus::Merged));
        assert_eq!(status.merge_commit_sha.as_deref(), Some("abc123def"));

        // 5. get_pr_comments (merges general, review body, and inline review comments sorted by time)
        let comments = service
            .get_pr_comments(dummy_path, &remote_url, 7)
            .await
            .unwrap();
        assert_eq!(comments.len(), 3);
        assert!(matches!(
            &comments[0],
            UnifiedPrComment::General { author, body, .. } if author == "carol" && body == "One small nit"
        ));
        assert!(matches!(
            &comments[1],
            UnifiedPrComment::Review { author, path, line, side, .. }
            if author == "carol" && path == "src/main.rs" && *line == Some(42) && side.as_deref() == Some("RIGHT")
        ));
        assert!(matches!(
            &comments[2],
            UnifiedPrComment::General { author, body, .. } if author == "bob" && body == "Looks good overall!"
        ));

        // 6. create_pr (also works with SSH remote matching ssh_host)
        let created = service
            .create_pr(
                dummy_path,
                "git@git.local:alice/demo.git",
                &CreatePrRequest {
                    title: "Draft PR".to_string(),
                    body: Some("Description".to_string()),
                    head_branch: "feat/new".to_string(),
                    base_branch: "main".to_string(),
                    draft: Some(true),
                    head_repo_url: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(created.number, 8);
        assert!(matches!(created.status, MergeStatus::Open));

        // Verify Authorization header was sent on every request and POST payload included WIP title
        let reqs = recorded.lock().unwrap();
        assert!(!reqs.is_empty());
        for req in reqs.iter() {
            assert_eq!(req.auth_header.as_deref(), Some("token secret-gitea-pat"));
        }
        let post_req = reqs
            .iter()
            .find(|r| r.method == "POST")
            .expect("POST request recorded");
        let payload: serde_json::Value = serde_json::from_str(&post_req.body).unwrap();
        assert_eq!(payload["title"], "WIP: Draft PR");
        assert_eq!(payload["head"], "feat/new");
        assert_eq!(payload["base"], "main");

        server_handle.abort();
    }

    #[tokio::test]
    async fn gitea_provider_maps_401_to_auth_failed_with_gitea_context() {
        let (base_url, _, server_handle) = start_mock_gitea_server(|_| {
            (401, json!({ "message": "token is required" }).to_string())
        })
        .await;

        let provider = GiteaProvider::new(GiteaInstanceConfig {
            base_url: base_url.clone(),
            token: None,
            ssh_host: None,
            aliases: vec![],
            insecure_skip_verify: false,
        })
        .unwrap();

        let err = provider
            .list_issues(
                Path::new("."),
                &format!("{base_url}/alice/demo.git"),
                "open",
            )
            .await
            .expect_err("401 should fail");

        match err {
            GitHostError::AuthFailed(msg) => {
                assert!(
                    msg.contains("Gitea"),
                    "expected Gitea context in error: {msg}"
                );
                assert!(msg.contains("401"), "expected HTTP 401 in error: {msg}");
            }
            other => panic!("expected AuthFailed, got {other:?}"),
        }

        server_handle.abort();
    }
}
