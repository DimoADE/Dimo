//! Native GitHub REST API MCP tools backed by Host-managed OAuth2 or Personal Access Token.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

use super::{optional_str, optional_u64, required_str, truncate_chars};
use crate::connector_oauth::StoredProviderCredentials;

const MAX_FILE_CHARS: usize = 32_000;

pub fn list_tools(selected_services: &[String]) -> Vec<Value> {
    let mut tools = Vec::new();

    if selected_services.iter().any(|s| s == "repo_read") {
        tools.extend([
            json!({
                "name": "github_list_repos",
                "description": "List GitHub repositories accessible to the authenticated user, sorted by recent updates.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "per_page": { "type": "integer", "minimum": 1, "maximum": 50, "default": 20 }
                    }
                }
            }),
            json!({
                "name": "github_get_file",
                "description": "Read a text file from a GitHub repository at an optional branch/ref.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "owner": { "type": "string" },
                        "repo": { "type": "string" },
                        "path": { "type": "string" },
                        "git_ref": { "type": "string", "description": "Optional branch, tag, or commit SHA." }
                    },
                    "required": ["owner", "repo", "path"]
                }
            }),
        ]);
    }

    if selected_services.iter().any(|s| s == "issues_prs") {
        tools.extend([
            json!({
                "name": "github_search_issues",
                "description": "Search GitHub issues and pull requests using GitHub search syntax.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "description": "e.g. 'repo:owner/name is:open is:issue'." },
                        "per_page": { "type": "integer", "minimum": 1, "maximum": 30, "default": 15 }
                    },
                    "required": ["query"]
                }
            }),
            json!({
                "name": "github_get_issue",
                "description": "Get details of a GitHub issue or pull request by number.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "owner": { "type": "string" },
                        "repo": { "type": "string" },
                        "issue_number": { "type": "integer", "minimum": 1 }
                    },
                    "required": ["owner", "repo", "issue_number"]
                }
            }),
            json!({
                "name": "github_create_issue",
                "description": "Create a new GitHub issue in a repository.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "owner": { "type": "string" },
                        "repo": { "type": "string" },
                        "title": { "type": "string" },
                        "body": { "type": "string" },
                        "labels": { "type": "array", "items": { "type": "string" } }
                    },
                    "required": ["owner", "repo", "title"]
                }
            }),
            json!({
                "name": "github_list_prs",
                "description": "List pull requests in a GitHub repository.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "owner": { "type": "string" },
                        "repo": { "type": "string" },
                        "state": { "type": "string", "enum": ["open", "closed", "all"], "default": "open" },
                        "per_page": { "type": "integer", "minimum": 1, "maximum": 30, "default": 15 }
                    },
                    "required": ["owner", "repo"]
                }
            }),
            json!({
                "name": "github_add_comment",
                "description": "Post a comment on a GitHub issue or pull request.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "owner": { "type": "string" },
                        "repo": { "type": "string" },
                        "issue_number": { "type": "integer", "minimum": 1 },
                        "body": { "type": "string" }
                    },
                    "required": ["owner", "repo", "issue_number", "body"]
                }
            }),
        ]);
    }

    if selected_services.iter().any(|s| s == "actions") {
        tools.push(json!({
            "name": "github_list_workflow_runs",
            "description": "List recent GitHub Actions workflow runs for a repository.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "owner": { "type": "string" },
                    "repo": { "type": "string" },
                    "per_page": { "type": "integer", "minimum": 1, "maximum": 30, "default": 10 }
                },
                "required": ["owner", "repo"]
            }
        }));
    }

    tools
}

pub async fn call_tool(
    client: &reqwest::Client,
    creds: &StoredProviderCredentials,
    tool_name: &str,
    args: &Value,
) -> Result<Value, String> {
    let token = creds.access_token.as_str();
    match tool_name {
        "github_list_repos" => {
            let per_page = optional_u64(args, "per_page", 20, 50);
            let repos = github_request(
                client
                    .get("https://api.github.com/user/repos")
                    .query(&[("sort", "updated"), ("per_page", &per_page.to_string())]),
                token,
                "GitHub user/repos",
            )
            .await?;
            let list: Vec<Value> = repos
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .map(|r| {
                            json!({
                                "full_name": r.get("full_name"),
                                "private": r.get("private"),
                                "default_branch": r.get("default_branch"),
                                "description": r.get("description"),
                                "html_url": r.get("html_url"),
                                "updated_at": r.get("updated_at"),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Ok(json!({ "repositories": list }))
        }
        "github_get_file" => {
            let owner = required_str(args, "owner")?;
            let repo = required_str(args, "repo")?;
            let path = required_str(args, "path")?.trim_start_matches('/');
            let url = format!("https://api.github.com/repos/{owner}/{repo}/contents/{path}");
            let mut req = client.get(&url);
            if let Some(git_ref) = optional_str(args, "git_ref") {
                req = req.query(&[("ref", git_ref)]);
            }
            let body = github_request(req, token, "GitHub contents").await?;
            let content = body
                .get("content")
                .and_then(Value::as_str)
                .map(|raw| raw.replace('\n', ""))
                .and_then(|compact| STANDARD.decode(compact).ok())
                .and_then(|bytes| String::from_utf8(bytes).ok())
                .map(|text| truncate_chars(&text, MAX_FILE_CHARS));
            Ok(json!({
                "path": body.get("path"),
                "sha": body.get("sha"),
                "html_url": body.get("html_url"),
                "content": content,
            }))
        }
        "github_search_issues" => {
            let query = required_str(args, "query")?;
            let per_page = optional_u64(args, "per_page", 15, 30);
            let body = github_request(
                client
                    .get("https://api.github.com/search/issues")
                    .query(&[("q", query), ("per_page", &per_page.to_string())]),
                token,
                "GitHub search/issues",
            )
            .await?;
            let items: Vec<Value> = body
                .get("items")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .map(|i| {
                            json!({
                                "number": i.get("number"),
                                "title": i.get("title"),
                                "state": i.get("state"),
                                "html_url": i.get("html_url"),
                                "user": i.get("user").and_then(|u| u.get("login")),
                                "is_pr": i.get("pull_request").is_some(),
                                "updated_at": i.get("updated_at"),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Ok(json!({ "total_count": body.get("total_count"), "items": items }))
        }
        "github_get_issue" => {
            let owner = required_str(args, "owner")?;
            let repo = required_str(args, "repo")?;
            let number = args
                .get("issue_number")
                .and_then(Value::as_u64)
                .ok_or_else(|| "missing required integer `issue_number`".to_string())?;
            let url = format!("https://api.github.com/repos/{owner}/{repo}/issues/{number}");
            let issue = github_request(client.get(&url), token, "GitHub get issue").await?;
            Ok(json!({
                "number": issue.get("number"),
                "title": issue.get("title"),
                "state": issue.get("state"),
                "body": issue.get("body").and_then(Value::as_str).map(|s| truncate_chars(s, MAX_FILE_CHARS)),
                "user": issue.get("user").and_then(|u| u.get("login")),
                "labels": issue.get("labels"),
                "html_url": issue.get("html_url"),
            }))
        }
        "github_create_issue" => {
            let owner = required_str(args, "owner")?;
            let repo = required_str(args, "repo")?;
            let title = required_str(args, "title")?;
            let mut payload = json!({ "title": title });
            if let Some(body) = optional_str(args, "body") {
                payload["body"] = json!(body);
            }
            if let Some(labels) = args.get("labels").filter(|v| v.is_array()) {
                payload["labels"] = labels.clone();
            }
            let url = format!("https://api.github.com/repos/{owner}/{repo}/issues");
            let created = github_request(
                client.post(&url).json(&payload),
                token,
                "GitHub create issue",
            )
            .await?;
            Ok(json!({
                "number": created.get("number"),
                "title": created.get("title"),
                "html_url": created.get("html_url"),
            }))
        }
        "github_list_prs" => {
            let owner = required_str(args, "owner")?;
            let repo = required_str(args, "repo")?;
            let state = optional_str(args, "state").unwrap_or("open");
            let per_page = optional_u64(args, "per_page", 15, 30);
            let url = format!("https://api.github.com/repos/{owner}/{repo}/pulls");
            let body = github_request(
                client
                    .get(&url)
                    .query(&[("state", state), ("per_page", &per_page.to_string())]),
                token,
                "GitHub list PRs",
            )
            .await?;
            let prs: Vec<Value> = body
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .map(|pr| {
                            json!({
                                "number": pr.get("number"),
                                "title": pr.get("title"),
                                "state": pr.get("state"),
                                "draft": pr.get("draft"),
                                "user": pr.get("user").and_then(|u| u.get("login")),
                                "head": pr.get("head").and_then(|h| h.get("ref")),
                                "base": pr.get("base").and_then(|b| b.get("ref")),
                                "html_url": pr.get("html_url"),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Ok(json!({ "pull_requests": prs }))
        }
        "github_add_comment" => {
            let owner = required_str(args, "owner")?;
            let repo = required_str(args, "repo")?;
            let number = args
                .get("issue_number")
                .and_then(Value::as_u64)
                .ok_or_else(|| "missing required integer `issue_number`".to_string())?;
            let body = required_str(args, "body")?;
            let url =
                format!("https://api.github.com/repos/{owner}/{repo}/issues/{number}/comments");
            let created = github_request(
                client.post(&url).json(&json!({ "body": body })),
                token,
                "GitHub create comment",
            )
            .await?;
            Ok(json!({
                "id": created.get("id"),
                "html_url": created.get("html_url"),
            }))
        }
        "github_list_workflow_runs" => {
            let owner = required_str(args, "owner")?;
            let repo = required_str(args, "repo")?;
            let per_page = optional_u64(args, "per_page", 10, 30);
            let url = format!("https://api.github.com/repos/{owner}/{repo}/actions/runs");
            let body = github_request(
                client
                    .get(&url)
                    .query(&[("per_page", &per_page.to_string())]),
                token,
                "GitHub workflow runs",
            )
            .await?;
            let runs: Vec<Value> = body
                .get("workflow_runs")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .map(|run| {
                            json!({
                                "id": run.get("id"),
                                "name": run.get("name"),
                                "status": run.get("status"),
                                "conclusion": run.get("conclusion"),
                                "head_branch": run.get("head_branch"),
                                "html_url": run.get("html_url"),
                                "created_at": run.get("created_at"),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Ok(json!({ "workflow_runs": runs }))
        }
        other => Err(format!("unknown GitHub tool `{other}`")),
    }
}

async fn github_request(
    req: reqwest::RequestBuilder,
    token: &str,
    context: &str,
) -> Result<Value, String> {
    let resp = req
        .bearer_auth(token)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .header("User-Agent", "Dimo-Connector-Runtime/1.0")
        .send()
        .await
        .map_err(|err| format!("{context} network error: {err}"))?;
    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|err| format!("{context} body error: {err}"))?;
    if !status.is_success() {
        return Err(format!(
            "{context} failed (HTTP {status}): {}",
            truncate_chars(&text, 400)
        ));
    }
    serde_json::from_str(&text).map_err(|err| format!("{context} invalid JSON: {err}"))
}
