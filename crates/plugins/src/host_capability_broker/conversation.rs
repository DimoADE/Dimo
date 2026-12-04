use serde_json::{Value, json};

use super::{HostCapabilityBroker, broker_error};

impl HostCapabilityBroker {
    pub(super) async fn call_conversation(
        &self,
        plugin_id: &str,
        operation: &str,
        input: Value,
    ) -> Result<Value, crate::WorkerHostError> {
        match operation {
            "create" => {
                let request: crate::PluginConversationCreate = serde_json::from_value(input)
                    .map_err(|error| broker_error("conversation_invalid", error))?;
                if request.agent_id.trim().is_empty() {
                    return Err(broker_error("conversation_invalid", "agentId is required"));
                }
                let created = self
                    .conversations
                    .create(plugin_id, request)
                    .await
                    .map_err(conversation_error)?;
                self.audit(
                    plugin_id,
                    "conversation_created",
                    json!({ "conversationId": created.summary.id }),
                )
                .await;
                serde_json::to_value(created)
                    .map_err(|error| broker_error("conversation_invalid", error))
            }
            "list" => {
                let conversations = self
                    .conversations
                    .list(plugin_id)
                    .await
                    .map_err(conversation_error)?;
                Ok(json!({ "conversations": conversations }))
            }
            "read.get" | "get" => {
                let conversation_id = required_id(&input, "conversationId")?;
                let view = self
                    .conversations
                    .get(plugin_id, &conversation_id)
                    .await
                    .map_err(conversation_error)?;
                serde_json::to_value(view)
                    .map_err(|error| broker_error("conversation_invalid", error))
            }
            "append.enqueueInput" | "enqueue" => {
                let request: crate::PluginConversationEnqueue = serde_json::from_value(input)
                    .map_err(|error| broker_error("conversation_invalid", error))?;
                if request.conversation_id.trim().is_empty() {
                    return Err(broker_error(
                        "conversation_invalid",
                        "conversationId is required",
                    ));
                }
                if request.text.trim().is_empty() {
                    return Err(broker_error("conversation_invalid", "text is required"));
                }
                let receipt = self
                    .conversations
                    .enqueue(plugin_id, request)
                    .await
                    .map_err(conversation_error)?;
                self.audit(
                    plugin_id,
                    "conversation_enqueued",
                    json!({
                        "conversationId": receipt.conversation_id,
                        "inputId": receipt.input_id,
                    }),
                )
                .await;
                serde_json::to_value(receipt)
                    .map_err(|error| broker_error("conversation_invalid", error))
            }
            "steer" => {
                let request: crate::PluginConversationSteer = serde_json::from_value(input)
                    .map_err(|error| broker_error("conversation_invalid", error))?;
                if request.conversation_id.trim().is_empty()
                    || request.expected_turn_id.trim().is_empty()
                    || request.text.trim().is_empty()
                {
                    return Err(broker_error(
                        "conversation_invalid",
                        "conversationId, expectedTurnId, and text are required",
                    ));
                }
                let receipt = self
                    .conversations
                    .steer(plugin_id, request)
                    .await
                    .map_err(conversation_error)?;
                Ok(receipt)
            }
            "cancel" => {
                let conversation_id = required_id(&input, "conversationId")?;
                self.conversations
                    .cancel(plugin_id, &conversation_id)
                    .await
                    .map_err(conversation_error)?;
                self.audit(
                    plugin_id,
                    "conversation_cancelled",
                    json!({ "conversationId": conversation_id }),
                )
                .await;
                Ok(json!({ "cancelled": true }))
            }
            "cancelInput" => {
                let request: crate::PluginConversationCancelInput =
                    serde_json::from_value(input)
                        .map_err(|error| broker_error("conversation_invalid", error))?;
                self.conversations
                    .cancel_input(plugin_id, request)
                    .await
                    .map_err(conversation_error)
            }
            "listInputs" => {
                let conversation_id = required_id(&input, "conversationId")?;
                self.conversations
                    .list_inputs(plugin_id, &conversation_id)
                    .await
                    .map_err(conversation_error)
            }
            "respondPermission" => {
                let request: crate::PluginConversationPermission = serde_json::from_value(input)
                    .map_err(|error| broker_error("conversation_invalid", error))?;
                self.conversations
                    .respond_permission(plugin_id, request)
                    .await
                    .map_err(conversation_error)?;
                Ok(json!({ "ok": true }))
            }
            "respondQuestion" => {
                let request: crate::PluginConversationQuestion = serde_json::from_value(input)
                    .map_err(|error| broker_error("conversation_invalid", error))?;
                self.conversations
                    .respond_question(plugin_id, request)
                    .await
                    .map_err(conversation_error)?;
                Ok(json!({ "ok": true }))
            }
            "setMode" => {
                let conversation_id = required_id(&input, "conversationId")?;
                let mode_id = required_id(&input, "modeId")?;
                self.conversations
                    .set_mode(plugin_id, &conversation_id, &mode_id)
                    .await
                    .map_err(conversation_error)?;
                Ok(json!({ "ok": true }))
            }
            "setConfigOption" => {
                let conversation_id = required_id(&input, "conversationId")?;
                let key = required_id(&input, "key")?;
                let value = input.get("value").cloned().unwrap_or(Value::Null);
                self.conversations
                    .set_config_option(plugin_id, &conversation_id, &key, value)
                    .await
                    .map_err(conversation_error)?;
                Ok(json!({ "ok": true }))
            }
            "catalog" => self
                .conversations
                .catalog(plugin_id)
                .await
                .map_err(conversation_error),
            "archive" => {
                let conversation_id = required_id(&input, "conversationId")?;
                self.conversations
                    .archive(plugin_id, &conversation_id)
                    .await
                    .map_err(conversation_error)?;
                Ok(json!({ "archived": true }))
            }
            "draft.insert" => {
                let request: crate::PluginConversationDraftInsert =
                    serde_json::from_value(input)
                        .map_err(|error| broker_error("conversation_invalid", error))?;
                if request.token.label.trim().is_empty() || request.token.markdown.trim().is_empty()
                {
                    return Err(broker_error(
                        "conversation_invalid",
                        "token.label and token.markdown are required",
                    ));
                }
                let receipt = self
                    .conversations
                    .insert_draft(plugin_id, request)
                    .await
                    .map_err(conversation_error)?;
                self.audit(
                    plugin_id,
                    "conversation_draft_inserted",
                    json!({ "conversationId": receipt.conversation_id }),
                )
                .await;
                serde_json::to_value(receipt)
                    .map_err(|error| broker_error("conversation_invalid", error))
            }
            "events.since" => {
                let conversation_id = required_id(&input, "conversationId")?;
                let after_sequence = input
                    .get("afterSequence")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                let page = self
                    .conversations
                    .events_since(plugin_id, &conversation_id, after_sequence)
                    .await
                    .map_err(conversation_error)?;
                serde_json::to_value(page)
                    .map_err(|error| broker_error("conversation_invalid", error))
            }
            _ => Err(broker_error(
                "capability_unimplemented",
                format!("conversation.{operation} is not implemented"),
            )),
        }
    }
}

fn conversation_error(error: crate::PluginConversationError) -> crate::WorkerHostError {
    crate::WorkerHostError::broker(error.code().as_str(), error)
}

fn required_id(input: &Value, field: &str) -> Result<String, crate::WorkerHostError> {
    let value = input
        .get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| broker_error("conversation_invalid", format!("{field} is required")))?;
    Ok(value.to_owned())
}
