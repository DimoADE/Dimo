---
name: dimo-session-enhance
description: Use Dimo session tools to ask the user structured questions, check mid-turn feedback notes, inspect referenced sessions, or control this session and its descendants.
---

# Session Enhance

These tools are provided by the Dimo Host. They only appear in the tool list when the plugin is enabled, the corresponding toggle is turned on, and the current session is bound. Never fabricate or pretend to call a tool that is not available.

## Ask the User

Use `ask_user_question` when you are genuinely blocked on a user decision. The call blocks until the user answers or skips. In Bot Coordinator or GroupSpace sessions, the question appears inside that conversation or task card; otherwise it appears above the session composer.

Good uses: choosing between approaches, confirming irreversible actions, or asking the user to pick among concrete options.
Avoid using it to: confirm facts already stated in context, report routine progress, or dump a long draft back for open-ended review.

Ask 1-4 questions per call, with 2-4 options each. Do not add an "Other" option yourself—the Host adds it automatically. Place the recommended option first and append ` (Recommended)` to its label. If the user skips, proceed with a sensible default.

## Mid-Turn Feedback

Call `check_user_feedback` before starting work and after completing each phase. The user may leave mid-turn steering notes in the composer.

- If new notes exist: adjust your plan accordingly rather than ignoring them.
- If no new notes exist: continue working without polling or waiting.
- Never use it to replace `ask_user_question`. Steering notes are user-initiated; asking questions is agent-initiated.

## Inspect Other Sessions

When the user explicitly references another conversation with `[title](dimo://conversation/<uuid>)`, call `get_session_info` with that UUID as `conversation_id`. This tool is read-only. If the session is missing, it returns `found: false` rather than an error. Do not mutate the referenced session based on what you read, and do not scan history the user did not mention.

`max_messages` defaults to 20; pass `0` to fetch metadata only.

## Session Control

`send_session_input`, `cancel_session_turn`, and `wait_for_session` apply only to this session or its descendants.

- Append input to a child session with `send_session_input`.
- Stop an in-flight turn with `cancel_session_turn`.
- Wait for a descendant session to finish with `wait_for_session`.

Never send control commands to unrelated, finished, or unauthorized sessions. Canceling a turn does not delete conversation history.

## When Unavailable

If a tool reports that the plugin is disabled or a toggle is off, do not fall back to another MCP tool to impersonate it. Tell the user to enable the corresponding setting under **Plugins -> Session Enhance** and start a new session or rebind the current one.
