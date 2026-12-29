//! Native Google Workspace MCP tools (Contacts, Gmail, Calendar, Drive/Docs/Sheets)
//! backed directly by official Google REST APIs and Host-managed OAuth2 credentials.

use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE, URL_SAFE_NO_PAD},
};
use serde_json::{Value, json};

use super::{optional_str, optional_u64, required_str, truncate_chars};
use crate::connector_oauth::StoredProviderCredentials;

const MAX_READ_CHARS: usize = 32_000;

fn encode_path_segment(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        let is_unreserved =
            byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~');
        if is_unreserved {
            out.push(*byte as char);
        } else {
            out.push_str(&format!("%{:02X}", byte));
        }
    }
    out
}

pub fn list_tools(selected_services: &[String]) -> Vec<Value> {
    let mut tools = vec![json!({
        "name": "google_contacts_search",
        "description": "Search Google Contacts (and Other Contacts) by person name or email address.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "query": { "type": "string", "description": "Name or email fragment to look up." },
                "limit": { "type": "integer", "minimum": 1, "maximum": 30, "default": 10 }
            },
            "required": ["query"]
        }
    })];

    if selected_services.iter().any(|s| s == "gmail") {
        tools.extend([
            json!({
                "name": "gmail_search_messages",
                "description": "Search Gmail messages using standard Gmail search syntax (e.g. 'from:alice is:unread newer_than:7d').",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "description": "Gmail search query. Leave empty for recent inbox messages." },
                        "max_results": { "type": "integer", "minimum": 1, "maximum": 25, "default": 10 }
                    }
                }
            }),
            json!({
                "name": "gmail_get_message",
                "description": "Fetch the full headers and decoded body text of a specific Gmail message by ID.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "message_id": { "type": "string", "description": "Gmail message ID." }
                    },
                    "required": ["message_id"]
                }
            }),
            json!({
                "name": "gmail_create_draft",
                "description": "Create a Gmail draft email for user review before sending.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "to": { "type": "string", "description": "Recipient email address(es), comma-separated." },
                        "subject": { "type": "string", "description": "Email subject line." },
                        "body": { "type": "string", "description": "Plain-text email body." },
                        "cc": { "type": "string", "description": "Optional CC recipients." },
                        "thread_id": { "type": "string", "description": "Optional Gmail thread ID when replying." }
                    },
                    "required": ["to", "subject", "body"]
                }
            }),
            json!({
                "name": "gmail_send_message",
                "description": "Send an email via Gmail (either a new message or an existing draft_id). Always get explicit user confirmation before sending.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "draft_id": { "type": "string", "description": "Existing Gmail draft ID to send. When omitted, to/subject/body are required." },
                        "to": { "type": "string", "description": "Recipient email address(es), comma-separated." },
                        "subject": { "type": "string", "description": "Email subject line." },
                        "body": { "type": "string", "description": "Plain-text email body." },
                        "cc": { "type": "string", "description": "Optional CC recipients." },
                        "thread_id": { "type": "string", "description": "Optional Gmail thread ID when replying." }
                    }
                }
            }),
        ]);
    }

    if selected_services.iter().any(|s| s == "calendar") {
        tools.extend([
            json!({
                "name": "google_calendar_list_events",
                "description": "List events from a Google Calendar (defaults to 'primary').",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "calendar_id": { "type": "string", "default": "primary" },
                        "time_min": { "type": "string", "description": "RFC3339 lower bound, e.g. '2026-12-07T00:00:00Z'." },
                        "time_max": { "type": "string", "description": "RFC3339 upper bound." },
                        "query": { "type": "string", "description": "Optional free-text filter." },
                        "max_results": { "type": "integer", "minimum": 1, "maximum": 50, "default": 15 }
                    }
                }
            }),
            json!({
                "name": "google_calendar_create_event",
                "description": "Create a new Google Calendar event.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "calendar_id": { "type": "string", "default": "primary" },
                        "summary": { "type": "string", "description": "Event title." },
                        "start": { "type": "string", "description": "Start time in RFC3339 (e.g. '2026-12-08T10:00:00+08:00') or YYYY-MM-DD for all-day." },
                        "end": { "type": "string", "description": "End time in RFC3339 or YYYY-MM-DD for all-day." },
                        "description": { "type": "string" },
                        "location": { "type": "string" },
                        "attendees": { "type": "array", "items": { "type": "string" }, "description": "Optional attendee email addresses." }
                    },
                    "required": ["summary", "start", "end"]
                }
            }),
            json!({
                "name": "google_calendar_update_event",
                "description": "Update an existing Google Calendar event by event_id.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "calendar_id": { "type": "string", "default": "primary" },
                        "event_id": { "type": "string" },
                        "summary": { "type": "string" },
                        "start": { "type": "string" },
                        "end": { "type": "string" },
                        "description": { "type": "string" },
                        "location": { "type": "string" }
                    },
                    "required": ["event_id"]
                }
            }),
            json!({
                "name": "google_calendar_delete_event",
                "description": "Delete a Google Calendar event by event_id.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "calendar_id": { "type": "string", "default": "primary" },
                        "event_id": { "type": "string" }
                    },
                    "required": ["event_id"]
                }
            }),
        ]);
    }

    if selected_services.iter().any(|s| s == "drive") {
        tools.extend([
            json!({
                "name": "google_drive_search_files",
                "description": "Search files in Google Drive (Docs, Sheets, Slides, PDFs, folders).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "description": "Filename text or raw Drive query syntax (e.g. \"name contains 'Q4'\")." },
                        "max_results": { "type": "integer", "minimum": 1, "maximum": 50, "default": 15 }
                    }
                }
            }),
            json!({
                "name": "google_drive_read_file",
                "description": "Read text content of a Google Drive file (exports Google Docs/Slides as plain text and Google Sheets as CSV).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "file_id": { "type": "string", "description": "Google Drive file ID." }
                    },
                    "required": ["file_id"]
                }
            }),
            json!({
                "name": "google_docs_append_text",
                "description": "Append plain text to the end of a Google Doc.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "document_id": { "type": "string" },
                        "text": { "type": "string" }
                    },
                    "required": ["document_id", "text"]
                }
            }),
            json!({
                "name": "google_sheets_read_range",
                "description": "Read cell values from a Google Sheet range (e.g. 'Sheet1!A1:E20').",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "spreadsheet_id": { "type": "string" },
                        "range": { "type": "string", "description": "A1 notation range, e.g. 'Sheet1!A1:D20'." }
                    },
                    "required": ["spreadsheet_id", "range"]
                }
            }),
            json!({
                "name": "google_sheets_update_range",
                "description": "Write cell values to a Google Sheet range using USER_ENTERED parsing.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "spreadsheet_id": { "type": "string" },
                        "range": { "type": "string" },
                        "values": {
                            "type": "array",
                            "items": { "type": "array", "items": { "type": "string" } },
                            "description": "2D array of row cell values."
                        }
                    },
                    "required": ["spreadsheet_id", "range", "values"]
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
    let token = creds.access_token.as_str();
    match tool_name {
        "google_contacts_search" => contacts_search(client, token, args).await,
        "gmail_search_messages" => gmail_search_messages(client, token, args).await,
        "gmail_get_message" => gmail_get_message(client, token, args).await,
        "gmail_create_draft" => gmail_create_draft(client, token, args).await,
        "gmail_send_message" => gmail_send_message(client, token, args).await,
        "google_calendar_list_events" => calendar_list_events(client, token, args).await,
        "google_calendar_create_event" => calendar_create_event(client, token, args).await,
        "google_calendar_update_event" => calendar_update_event(client, token, args).await,
        "google_calendar_delete_event" => calendar_delete_event(client, token, args).await,
        "google_drive_search_files" => drive_search_files(client, token, args).await,
        "google_drive_read_file" => drive_read_file(client, token, args).await,
        "google_docs_append_text" => docs_append_text(client, token, args).await,
        "google_sheets_read_range" => sheets_read_range(client, token, args).await,
        "google_sheets_update_range" => sheets_update_range(client, token, args).await,
        other => Err(format!("unknown Google tool `{other}`")),
    }
}

async fn google_json_request(
    request: reqwest::RequestBuilder,
    context: &str,
) -> Result<Value, String> {
    let response = request
        .send()
        .await
        .map_err(|err| format!("{context} network error: {err}"))?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|err| format!("{context} read body error: {err}"))?;
    if !status.is_success() {
        return Err(format!(
            "{context} failed (HTTP {status}): {}",
            truncate_chars(&text, 600)
        ));
    }
    if text.trim().is_empty() {
        return Ok(json!({ "ok": true }));
    }
    serde_json::from_str(&text).map_err(|err| {
        format!(
            "{context} invalid JSON: {err} ({})",
            truncate_chars(&text, 200)
        )
    })
}

async fn contacts_search(
    client: &reqwest::Client,
    token: &str,
    args: &Value,
) -> Result<Value, String> {
    let query = required_str(args, "query")?;
    let limit = optional_u64(args, "limit", 10, 30);

    let primary = google_json_request(
        client
            .get("https://people.googleapis.com/v1/people:searchContacts")
            .bearer_auth(token)
            .query(&[
                ("query", query),
                (
                    "readMask",
                    "names,emailAddresses,phoneNumbers,organizations",
                ),
                ("pageSize", &limit.to_string()),
            ]),
        "Google People searchContacts",
    )
    .await;

    let mut contacts = Vec::new();
    if let Ok(body) = &primary
        && let Some(results) = body.get("results").and_then(Value::as_array)
    {
        for item in results {
            if let Some(person) = item.get("person") {
                contacts.push(format_person_contact(person));
            }
        }
    }

    if contacts.len() < limit as usize {
        let other = google_json_request(
            client
                .get("https://people.googleapis.com/v1/otherContacts:search")
                .bearer_auth(token)
                .query(&[
                    ("query", query),
                    ("readMask", "names,emailAddresses,phoneNumbers"),
                    ("pageSize", &limit.to_string()),
                ]),
            "Google People otherContacts.search",
        )
        .await;
        if let Ok(body) = other
            && let Some(results) = body.get("results").and_then(Value::as_array)
        {
            for item in results {
                if let Some(person) = item.get("person") {
                    contacts.push(format_person_contact(person));
                }
            }
        } else if let Err(err) = primary {
            return Err(err);
        }
    }

    Ok(json!({ "contacts": contacts }))
}

fn format_person_contact(person: &Value) -> Value {
    let name = person
        .get("names")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|n| n.get("displayName"))
        .and_then(Value::as_str);
    let emails: Vec<&str> = person
        .get("emailAddresses")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|e| e.get("value").and_then(Value::as_str))
                .collect()
        })
        .unwrap_or_default();
    let phones: Vec<&str> = person
        .get("phoneNumbers")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|p| p.get("value").and_then(Value::as_str))
                .collect()
        })
        .unwrap_or_default();
    let org = person
        .get("organizations")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|o| o.get("name"))
        .and_then(Value::as_str);

    json!({
        "name": name,
        "emails": emails,
        "phones": phones,
        "organization": org,
    })
}

async fn gmail_search_messages(
    client: &reqwest::Client,
    token: &str,
    args: &Value,
) -> Result<Value, String> {
    let max_results = optional_u64(args, "max_results", 10, 25);
    let mut query_params = vec![("maxResults", max_results.to_string())];
    if let Some(q) = optional_str(args, "query") {
        query_params.push(("q", q.to_string()));
    }

    let list_body = google_json_request(
        client
            .get("https://gmail.googleapis.com/gmail/v1/users/me/messages")
            .bearer_auth(token)
            .query(&query_params),
        "Gmail messages.list",
    )
    .await?;

    let ids: Vec<String> = list_body
        .get("messages")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|m| m.get("id").and_then(Value::as_str).map(ToOwned::to_owned))
                .collect()
        })
        .unwrap_or_default();

    let mut summaries = Vec::with_capacity(ids.len());
    for msg_id in ids {
        let url = format!("https://gmail.googleapis.com/gmail/v1/users/me/messages/{msg_id}");
        let meta = google_json_request(
            client.get(&url).bearer_auth(token).query(&[
                ("format", "metadata"),
                ("metadataHeaders", "Subject"),
                ("metadataHeaders", "From"),
                ("metadataHeaders", "To"),
                ("metadataHeaders", "Date"),
            ]),
            "Gmail messages.get(metadata)",
        )
        .await;
        if let Ok(msg) = meta {
            summaries.push(json!({
                "id": msg.get("id"),
                "threadId": msg.get("threadId"),
                "subject": extract_header(&msg, "Subject"),
                "from": extract_header(&msg, "From"),
                "to": extract_header(&msg, "To"),
                "date": extract_header(&msg, "Date"),
                "snippet": msg.get("snippet"),
                "labelIds": msg.get("labelIds"),
            }));
        }
    }

    Ok(json!({
        "messages": summaries,
        "resultSizeEstimate": list_body.get("resultSizeEstimate"),
    }))
}

async fn gmail_get_message(
    client: &reqwest::Client,
    token: &str,
    args: &Value,
) -> Result<Value, String> {
    let message_id = required_str(args, "message_id")?;
    let url = format!("https://gmail.googleapis.com/gmail/v1/users/me/messages/{message_id}");
    let msg = google_json_request(
        client
            .get(&url)
            .bearer_auth(token)
            .query(&[("format", "full")]),
        "Gmail messages.get",
    )
    .await?;

    let body_text = msg
        .get("payload")
        .map(extract_gmail_body_text)
        .unwrap_or_default();

    Ok(json!({
        "id": msg.get("id"),
        "threadId": msg.get("threadId"),
        "subject": extract_header(&msg, "Subject"),
        "from": extract_header(&msg, "From"),
        "to": extract_header(&msg, "To"),
        "cc": extract_header(&msg, "Cc"),
        "date": extract_header(&msg, "Date"),
        "snippet": msg.get("snippet"),
        "body": truncate_chars(&body_text, MAX_READ_CHARS),
    }))
}

async fn gmail_create_draft(
    client: &reqwest::Client,
    token: &str,
    args: &Value,
) -> Result<Value, String> {
    let to = required_str(args, "to")?;
    let subject = required_str(args, "subject")?;
    let body = required_str(args, "body")?;
    let cc = optional_str(args, "cc");
    let raw = encode_rfc2822_base64url(to, cc, subject, body);

    let mut message = json!({ "raw": raw });
    if let Some(thread_id) = optional_str(args, "thread_id") {
        message["threadId"] = json!(thread_id);
    }

    let created = google_json_request(
        client
            .post("https://gmail.googleapis.com/gmail/v1/users/me/drafts")
            .bearer_auth(token)
            .json(&json!({ "message": message })),
        "Gmail drafts.create",
    )
    .await?;

    Ok(json!({
        "draftId": created.get("id"),
        "messageId": created.get("message").and_then(|m| m.get("id")),
        "threadId": created.get("message").and_then(|m| m.get("threadId")),
    }))
}

async fn gmail_send_message(
    client: &reqwest::Client,
    token: &str,
    args: &Value,
) -> Result<Value, String> {
    if let Some(draft_id) = optional_str(args, "draft_id") {
        let sent = google_json_request(
            client
                .post("https://gmail.googleapis.com/gmail/v1/users/me/drafts/send")
                .bearer_auth(token)
                .json(&json!({ "id": draft_id })),
            "Gmail drafts.send",
        )
        .await?;
        return Ok(json!({
            "sent": true,
            "messageId": sent.get("id"),
            "threadId": sent.get("threadId"),
        }));
    }

    let to = required_str(args, "to")?;
    let subject = required_str(args, "subject")?;
    let body = required_str(args, "body")?;
    let cc = optional_str(args, "cc");
    let raw = encode_rfc2822_base64url(to, cc, subject, body);

    let mut payload = json!({ "raw": raw });
    if let Some(thread_id) = optional_str(args, "thread_id") {
        payload["threadId"] = json!(thread_id);
    }

    let sent = google_json_request(
        client
            .post("https://gmail.googleapis.com/gmail/v1/users/me/messages/send")
            .bearer_auth(token)
            .json(&payload),
        "Gmail messages.send",
    )
    .await?;

    Ok(json!({
        "sent": true,
        "messageId": sent.get("id"),
        "threadId": sent.get("threadId"),
    }))
}

async fn calendar_list_events(
    client: &reqwest::Client,
    token: &str,
    args: &Value,
) -> Result<Value, String> {
    let calendar_id = optional_str(args, "calendar_id").unwrap_or("primary");
    let max_results = optional_u64(args, "max_results", 15, 50);
    let url = format!(
        "https://www.googleapis.com/calendar/v3/calendars/{}/events",
        encode_path_segment(calendar_id)
    );
    let mut query = vec![
        ("singleEvents", "true".to_string()),
        ("orderBy", "startTime".to_string()),
        ("maxResults", max_results.to_string()),
    ];
    if let Some(time_min) = optional_str(args, "time_min") {
        query.push(("timeMin", time_min.to_string()));
    }
    if let Some(time_max) = optional_str(args, "time_max") {
        query.push(("timeMax", time_max.to_string()));
    }
    if let Some(q) = optional_str(args, "query") {
        query.push(("q", q.to_string()));
    }

    let body = google_json_request(
        client.get(&url).bearer_auth(token).query(&query),
        "Google Calendar events.list",
    )
    .await?;

    let items: Vec<Value> = body
        .get("items")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|ev| {
                    json!({
                        "id": ev.get("id"),
                        "summary": ev.get("summary"),
                        "start": ev.get("start"),
                        "end": ev.get("end"),
                        "location": ev.get("location"),
                        "description": ev.get("description"),
                        "htmlLink": ev.get("htmlLink"),
                        "attendees": ev.get("attendees"),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    Ok(json!({ "events": items }))
}

fn calendar_time_object(raw: &str) -> Value {
    if raw.len() == 10 && raw.chars().filter(|c| *c == '-').count() == 2 {
        json!({ "date": raw })
    } else {
        json!({ "dateTime": raw })
    }
}

async fn calendar_create_event(
    client: &reqwest::Client,
    token: &str,
    args: &Value,
) -> Result<Value, String> {
    let calendar_id = optional_str(args, "calendar_id").unwrap_or("primary");
    let summary = required_str(args, "summary")?;
    let start = required_str(args, "start")?;
    let end = required_str(args, "end")?;
    let url = format!(
        "https://www.googleapis.com/calendar/v3/calendars/{}/events",
        encode_path_segment(calendar_id)
    );

    let mut event = json!({
        "summary": summary,
        "start": calendar_time_object(start),
        "end": calendar_time_object(end),
    });
    if let Some(desc) = optional_str(args, "description") {
        event["description"] = json!(desc);
    }
    if let Some(loc) = optional_str(args, "location") {
        event["location"] = json!(loc);
    }
    if let Some(attendees) = args.get("attendees").and_then(Value::as_array) {
        let mapped: Vec<Value> = attendees
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|email| json!({ "email": email }))
            .collect();
        if !mapped.is_empty() {
            event["attendees"] = Value::Array(mapped);
        }
    }

    google_json_request(
        client.post(&url).bearer_auth(token).json(&event),
        "Google Calendar events.insert",
    )
    .await
}

async fn calendar_update_event(
    client: &reqwest::Client,
    token: &str,
    args: &Value,
) -> Result<Value, String> {
    let calendar_id = optional_str(args, "calendar_id").unwrap_or("primary");
    let event_id = required_str(args, "event_id")?;
    let url = format!(
        "https://www.googleapis.com/calendar/v3/calendars/{}/events/{}",
        encode_path_segment(calendar_id),
        encode_path_segment(event_id)
    );

    let mut patch = serde_json::Map::new();
    if let Some(summary) = optional_str(args, "summary") {
        patch.insert("summary".to_string(), json!(summary));
    }
    if let Some(start) = optional_str(args, "start") {
        patch.insert("start".to_string(), calendar_time_object(start));
    }
    if let Some(end) = optional_str(args, "end") {
        patch.insert("end".to_string(), calendar_time_object(end));
    }
    if let Some(desc) = optional_str(args, "description") {
        patch.insert("description".to_string(), json!(desc));
    }
    if let Some(loc) = optional_str(args, "location") {
        patch.insert("location".to_string(), json!(loc));
    }

    google_json_request(
        client
            .patch(&url)
            .bearer_auth(token)
            .json(&Value::Object(patch)),
        "Google Calendar events.patch",
    )
    .await
}

async fn calendar_delete_event(
    client: &reqwest::Client,
    token: &str,
    args: &Value,
) -> Result<Value, String> {
    let calendar_id = optional_str(args, "calendar_id").unwrap_or("primary");
    let event_id = required_str(args, "event_id")?;
    let url = format!(
        "https://www.googleapis.com/calendar/v3/calendars/{}/events/{}",
        encode_path_segment(calendar_id),
        encode_path_segment(event_id)
    );
    google_json_request(
        client.delete(&url).bearer_auth(token),
        "Google Calendar events.delete",
    )
    .await?;
    Ok(json!({ "deleted": true, "eventId": event_id }))
}

async fn drive_search_files(
    client: &reqwest::Client,
    token: &str,
    args: &Value,
) -> Result<Value, String> {
    let max_results = optional_u64(args, "max_results", 15, 50);
    let q = match optional_str(args, "query") {
        Some(raw)
            if raw.contains("contains")
                || raw.contains("mimeType")
                || raw.contains("in parents") =>
        {
            format!("({raw}) and trashed = false")
        }
        Some(raw) => {
            let escaped = raw.replace('\'', "\\'");
            format!("name contains '{escaped}' and trashed = false")
        }
        None => "trashed = false".to_string(),
    };

    google_json_request(
        client
            .get("https://www.googleapis.com/drive/v3/files")
            .bearer_auth(token)
            .query(&[
                ("q", q.as_str()),
                ("pageSize", &max_results.to_string()),
                ("orderBy", "modifiedTime desc"),
                (
                    "fields",
                    "files(id,name,mimeType,modifiedTime,webViewLink,size)",
                ),
            ]),
        "Google Drive files.list",
    )
    .await
}

async fn drive_read_file(
    client: &reqwest::Client,
    token: &str,
    args: &Value,
) -> Result<Value, String> {
    let file_id = required_str(args, "file_id")?;
    let meta_url = format!(
        "https://www.googleapis.com/drive/v3/files/{}",
        encode_path_segment(file_id)
    );
    let meta = google_json_request(
        client
            .get(&meta_url)
            .bearer_auth(token)
            .query(&[("fields", "id,name,mimeType,webViewLink")]),
        "Google Drive files.get(meta)",
    )
    .await?;
    let mime = meta
        .get("mimeType")
        .and_then(Value::as_str)
        .unwrap_or("application/octet-stream");

    let content_resp = match mime {
        "application/vnd.google-apps.document" | "application/vnd.google-apps.presentation" => {
            client
                .get(format!("{meta_url}/export"))
                .bearer_auth(token)
                .query(&[("mimeType", "text/plain")])
                .send()
                .await
        }
        "application/vnd.google-apps.spreadsheet" => {
            client
                .get(format!("{meta_url}/export"))
                .bearer_auth(token)
                .query(&[("mimeType", "text/csv")])
                .send()
                .await
        }
        _ => {
            client
                .get(&meta_url)
                .bearer_auth(token)
                .query(&[("alt", "media")])
                .send()
                .await
        }
    }
    .map_err(|err| format!("Google Drive read content error: {err}"))?;

    let status = content_resp.status();
    let content_text = content_resp
        .text()
        .await
        .map_err(|err| format!("Google Drive read body error: {err}"))?;
    if !status.is_success() {
        return Err(format!(
            "Google Drive read content failed (HTTP {status}): {}",
            truncate_chars(&content_text, 400)
        ));
    }

    Ok(json!({
        "id": meta.get("id"),
        "name": meta.get("name"),
        "mimeType": mime,
        "webViewLink": meta.get("webViewLink"),
        "content": truncate_chars(&content_text, MAX_READ_CHARS),
    }))
}

async fn docs_append_text(
    client: &reqwest::Client,
    token: &str,
    args: &Value,
) -> Result<Value, String> {
    let doc_id = required_str(args, "document_id")?;
    let text = required_str(args, "text")?;
    let url = format!(
        "https://docs.googleapis.com/v1/documents/{}:batchUpdate",
        encode_path_segment(doc_id)
    );
    google_json_request(
        client.post(&url).bearer_auth(token).json(&json!({
            "requests": [{
                "insertText": {
                    "endOfSegmentLocation": {},
                    "text": text
                }
            }]
        })),
        "Google Docs batchUpdate",
    )
    .await
}

async fn sheets_read_range(
    client: &reqwest::Client,
    token: &str,
    args: &Value,
) -> Result<Value, String> {
    let spreadsheet_id = required_str(args, "spreadsheet_id")?;
    let range = required_str(args, "range")?;
    let url = format!(
        "https://sheets.googleapis.com/v4/spreadsheets/{}/values/{}",
        encode_path_segment(spreadsheet_id),
        encode_path_segment(range)
    );
    google_json_request(
        client.get(&url).bearer_auth(token),
        "Google Sheets values.get",
    )
    .await
}

async fn sheets_update_range(
    client: &reqwest::Client,
    token: &str,
    args: &Value,
) -> Result<Value, String> {
    let spreadsheet_id = required_str(args, "spreadsheet_id")?;
    let range = required_str(args, "range")?;
    let values = args
        .get("values")
        .filter(|v| v.is_array())
        .ok_or_else(|| "missing required 2D array argument `values`".to_string())?;
    let url = format!(
        "https://sheets.googleapis.com/v4/spreadsheets/{}/values/{}",
        encode_path_segment(spreadsheet_id),
        encode_path_segment(range)
    );
    google_json_request(
        client
            .put(&url)
            .bearer_auth(token)
            .query(&[("valueInputOption", "USER_ENTERED")])
            .json(&json!({ "values": values })),
        "Google Sheets values.update",
    )
    .await
}

fn extract_header<'a>(msg: &'a Value, name: &str) -> Option<&'a str> {
    msg.get("payload")
        .and_then(|p| p.get("headers"))
        .and_then(Value::as_array)?
        .iter()
        .find(|h| {
            h.get("name")
                .and_then(Value::as_str)
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
        })
        .and_then(|h| h.get("value"))
        .and_then(Value::as_str)
}

pub(crate) fn extract_gmail_body_text(payload: &Value) -> String {
    if let Some(parts) = payload.get("parts").and_then(Value::as_array) {
        let mut plain_chunks = Vec::new();
        let mut html_chunks = Vec::new();
        collect_mime_parts(parts, &mut plain_chunks, &mut html_chunks);
        if !plain_chunks.is_empty() {
            return plain_chunks.join("\n");
        }
        if !html_chunks.is_empty() {
            return html_chunks.join("\n");
        }
    }
    payload
        .get("body")
        .and_then(|b| b.get("data"))
        .and_then(Value::as_str)
        .and_then(decode_base64url_utf8)
        .unwrap_or_default()
}

fn collect_mime_parts(parts: &[Value], plain: &mut Vec<String>, html: &mut Vec<String>) {
    for part in parts {
        let mime = part
            .get("mimeType")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if let Some(nested) = part.get("parts").and_then(Value::as_array) {
            collect_mime_parts(nested, plain, html);
            continue;
        }
        let Some(data) = part
            .get("body")
            .and_then(|b| b.get("data"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        if let Some(decoded) = decode_base64url_utf8(data) {
            if mime.eq_ignore_ascii_case("text/plain") {
                plain.push(decoded);
            } else if mime.eq_ignore_ascii_case("text/html") {
                html.push(decoded);
            }
        }
    }
}

fn decode_base64url_utf8(encoded: &str) -> Option<String> {
    let trimmed = encoded.trim();
    let bytes = URL_SAFE_NO_PAD
        .decode(trimmed)
        .or_else(|_| URL_SAFE.decode(trimmed))
        .ok()?;
    String::from_utf8(bytes).ok()
}

pub(crate) fn encode_rfc2822_base64url(
    to: &str,
    cc: Option<&str>,
    subject: &str,
    body: &str,
) -> String {
    let encoded_subject = if subject.is_ascii() {
        subject.to_string()
    } else {
        format!("=?UTF-8?B?{}?=", STANDARD.encode(subject.as_bytes()))
    };
    let mut headers = vec![
        format!("To: {to}"),
        format!("Subject: {encoded_subject}"),
        "MIME-Version: 1.0".to_string(),
        "Content-Type: text/plain; charset=\"UTF-8\"".to_string(),
    ];
    if let Some(cc_val) = cc.map(str::trim).filter(|s| !s.is_empty()) {
        headers.insert(1, format!("Cc: {cc_val}"));
    }
    let raw = format!("{}\r\n\r\n{body}", headers.join("\r\n"));
    URL_SAFE_NO_PAD.encode(raw.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_utf8_gmail_subject_and_decodes_multipart_body() {
        let raw = encode_rfc2822_base64url("alice@example.com", None, "周报同步", "你好，世界");
        let decoded = decode_base64url_utf8(&raw).expect("decode rfc2822");
        assert!(decoded.contains("To: alice@example.com"));
        assert!(decoded.contains("Subject: =?UTF-8?B?"));
        assert!(decoded.ends_with("\r\n\r\n你好，世界"));

        let encoded_part = URL_SAFE_NO_PAD.encode("正文内容".as_bytes());
        let payload = json!({
            "mimeType": "multipart/alternative",
            "parts": [
                { "mimeType": "text/plain", "body": { "data": encoded_part } }
            ]
        });
        assert_eq!(extract_gmail_body_text(&payload), "正文内容");
    }
}
