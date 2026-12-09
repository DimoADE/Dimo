//! Native Linear GraphQL API MCP tools backed by Host-managed OAuth2 or Personal API Key.

use serde_json::{Value, json};

use crate::connector_oauth::StoredProviderCredentials;

use super::{optional_str, optional_u64, required_str, truncate_chars};

pub fn list_tools(selected_services: &[String]) -> Vec<Value> {
    let mut tools = vec![
        json!({
            "name": "linear_list_teams",
            "description": "List Linear teams (IDs, keys, names) and workflow states.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "linear_search_issues",
            "description": "Search Linear issues by keyword or list recent issues.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Search term. Omit to list recent issues." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50, "default": 15 }
                }
            }
        }),
        json!({
            "name": "linear_get_issue",
            "description": "Fetch full details and comments for a Linear issue by ID or identifier (e.g. 'ENG-123').",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Linear issue UUID or identifier (e.g. 'ENG-123')." }
                },
                "required": ["id"]
            }
        }),
    ];

    if selected_services.iter().any(|s| s == "write") {
        tools.extend([
            json!({
                "name": "linear_create_issue",
                "description": "Create a new Linear issue in a team.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "team_id": { "type": "string", "description": "Linear team UUID (from linear_list_teams)." },
                        "title": { "type": "string" },
                        "description": { "type": "string" },
                        "priority": { "type": "integer", "minimum": 0, "maximum": 4, "description": "0=None, 1=Urgent, 2=High, 3=Medium, 4=Low." }
                    },
                    "required": ["team_id", "title"]
                }
            }),
            json!({
                "name": "linear_update_issue",
                "description": "Update an existing Linear issue's title, description, state_id, or priority.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "issue_id": { "type": "string" },
                        "title": { "type": "string" },
                        "description": { "type": "string" },
                        "state_id": { "type": "string" },
                        "priority": { "type": "integer", "minimum": 0, "maximum": 4 }
                    },
                    "required": ["issue_id"]
                }
            }),
            json!({
                "name": "linear_add_comment",
                "description": "Post a markdown comment on a Linear issue.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "issue_id": { "type": "string" },
                        "body": { "type": "string" }
                    },
                    "required": ["issue_id", "body"]
                }
            }),
        ]);
    }

    tools
}

pub async fn call_tool(
    client: &reqwest::Client,
    creds: &StoredProviderCredentials,
    tool_name: &str,
    args: &Value,
) -> Result<Value, String> {
    match tool_name {
        "linear_list_teams" => {
            linear_graphql(
                client,
                &creds.access_token,
                "query { teams { nodes { id key name states { nodes { id name type } } } } }",
                json!({}),
            )
            .await
        }
        "linear_search_issues" => {
            let limit = optional_u64(args, "limit", 15, 50);
            if let Some(term) = optional_str(args, "query") {
                linear_graphql(
                    client,
                    &creds.access_token,
                    "query Search($term: String!, $first: Int!) { searchIssues(term: $term, first: $first) { nodes { id identifier title priority url state { name } assignee { name } team { key } updatedAt } } }",
                    json!({ "term": term, "first": limit }),
                )
                .await
            } else {
                linear_graphql(
                    client,
                    &creds.access_token,
                    "query Recent($first: Int!) { issues(first: $first, orderBy: updatedAt) { nodes { id identifier title priority url state { name } assignee { name } team { key } updatedAt } } }",
                    json!({ "first": limit }),
                )
                .await
            }
        }
        "linear_get_issue" => {
            let id = required_str(args, "id")?;
            linear_graphql(
                client,
                &creds.access_token,
                "query Issue($id: String!) { issue(id: $id) { id identifier title description priority url state { id name } assignee { name email } team { id key name } comments(first: 20) { nodes { id body createdAt user { name } } } } }",
                json!({ "id": id }),
            )
            .await
        }
        "linear_create_issue" => {
            let team_id = required_str(args, "team_id")?;
            let title = required_str(args, "title")?;
            let mut input = json!({ "teamId": team_id, "title": title });
            if let Some(desc) = optional_str(args, "description") {
                input["description"] = json!(desc);
            }
            if let Some(priority) = args.get("priority").and_then(Value::as_i64) {
                input["priority"] = json!(priority);
            }
            linear_graphql(
                client,
                &creds.access_token,
                "mutation CreateIssue($input: IssueCreateInput!) { issueCreate(input: $input) { success issue { id identifier title url } } }",
                json!({ "input": input }),
            )
            .await
        }
        "linear_update_issue" => {
            let issue_id = required_str(args, "issue_id")?;
            let mut input = serde_json::Map::new();
            if let Some(title) = optional_str(args, "title") {
                input.insert("title".to_string(), json!(title));
            }
            if let Some(desc) = optional_str(args, "description") {
                input.insert("description".to_string(), json!(desc));
            }
            if let Some(state_id) = optional_str(args, "state_id") {
                input.insert("stateId".to_string(), json!(state_id));
            }
            if let Some(priority) = args.get("priority").and_then(Value::as_i64) {
                input.insert("priority".to_string(), json!(priority));
            }
            linear_graphql(
                client,
                &creds.access_token,
                "mutation UpdateIssue($id: String!, $input: IssueUpdateInput!) { issueUpdate(id: $id, input: $input) { success issue { id identifier title state { name } url } } }",
                json!({ "id": issue_id, "input": Value::Object(input) }),
            )
            .await
        }
        "linear_add_comment" => {
            let issue_id = required_str(args, "issue_id")?;
            let body = required_str(args, "body")?;
            linear_graphql(
                client,
                &creds.access_token,
                "mutation AddComment($input: CommentCreateInput!) { commentCreate(input: $input) { success comment { id body url } } }",
                json!({ "input": { "issueId": issue_id, "body": body } }),
            )
            .await
        }
        other => Err(format!("unknown Linear tool `{other}`")),
    }
}

async fn linear_graphql(
    client: &reqwest::Client,
    token: &str,
    query: &str,
    variables: Value,
) -> Result<Value, String> {
    let auth_header = if token.starts_with("lin_api_") {
        token.to_string()
    } else {
        format!("Bearer {token}")
    };
    let resp = client
        .post("https://api.linear.app/graphql")
        .header("Authorization", auth_header)
        .json(&json!({ "query": query, "variables": variables }))
        .send()
        .await
        .map_err(|err| format!("Linear GraphQL network error: {err}"))?;
    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|err| format!("Linear GraphQL body error: {err}"))?;
    if !status.is_success() {
        return Err(format!(
            "Linear API failed (HTTP {status}): {}",
            truncate_chars(&text, 400)
        ));
    }
    let body: Value =
        serde_json::from_str(&text).map_err(|err| format!("Linear invalid JSON: {err}"))?;
    if let Some(errors) = body.get("errors").and_then(Value::as_array)
        && !errors.is_empty()
    {
        let first_msg = errors[0]
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("Linear GraphQL error");
        return Err(format!("Linear GraphQL error: {first_msg}"));
    }
    Ok(body.get("data").cloned().unwrap_or(body))
}
