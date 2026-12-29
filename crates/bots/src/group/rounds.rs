//! Sequential round scheduler & three-tier governance engine for global multi-Bot `GroupSpace`.
//!
//! Enforces Dimo's sequential turn model (`docs/specs/dimo-bot-v2.md` §6):
//! - Respects [`GroupGovernanceMode`] (`SupervisorLed`, `LeadCoordinated`, `PeerRoundRobin`)
//!   and [`GroupMemberRole`] (`Supervisor` > `Lead` > `Member` escalation priority).
//! - Bounds sequential rounds (`max_rounds`) and bot-to-bot ping-pong chains (`chain_limit`).
//! - Supports Early Grace Detach (`skip_turn` / `[PASS]`) when a Bot declares no incremental
//!   contribution, immediately advancing to the next queued seat without advancing chain depth.
//! - Abstracts Bot addressing via [`RemoteBotSeat`] (`Local(bot_id)` | `Remote { environment_id, remote_bot_id }`).

use std::collections::HashSet;

use api_types::bot_v2::{GroupGovernanceMode, GroupMemberRole};
use serde::{Deserialize, Serialize};

use super::mentions::{MentionCandidate, parse_markdown_mentions};
use crate::error::{BotError, BotResult};

pub const DEFAULT_MAX_ROUNDS: u32 = 6;
pub const DEFAULT_CHAIN_LIMIT: u32 = 4;

/// Addressing enum for a Bot seat in a global `GroupSpace`, supporting local Bots
/// and future remote paired-host Bots.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteBotSeat {
    Local(String),
    Remote {
        environment_id: String,
        remote_bot_id: String,
    },
}

impl RemoteBotSeat {
    pub fn local(bot_id: impl Into<String>) -> Self {
        Self::Local(bot_id.into())
    }

    pub fn remote(environment_id: impl Into<String>, remote_bot_id: impl Into<String>) -> Self {
        Self::Remote {
            environment_id: environment_id.into(),
            remote_bot_id: remote_bot_id.into(),
        }
    }

    pub fn bot_id(&self) -> &str {
        match self {
            Self::Local(bot_id) => bot_id.as_str(),
            Self::Remote { remote_bot_id, .. } => remote_bot_id.as_str(),
        }
    }

    pub fn environment_id(&self) -> Option<&str> {
        match self {
            Self::Local(_) => None,
            Self::Remote { environment_id, .. } => Some(environment_id.as_str()),
        }
    }

    pub const fn is_local(&self) -> bool {
        matches!(self, Self::Local(_))
    }

    pub const fn is_remote(&self) -> bool {
        matches!(self, Self::Remote { .. })
    }

    /// Stable, globally unique key across local and remote environments.
    pub fn seat_key(&self) -> String {
        match self {
            Self::Local(bot_id) => format!("local:{bot_id}"),
            Self::Remote {
                environment_id,
                remote_bot_id,
            } => format!("remote:{environment_id}:{remote_bot_id}"),
        }
    }
}

/// Group roster member bound to a local or remote Bot seat and governance role.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupSeatMember {
    pub seat: RemoteBotSeat,
    pub slug: String,
    pub name: String,
    pub role: GroupMemberRole,
    #[serde(default = "default_active")]
    pub active: bool,
}

const fn default_active() -> bool {
    true
}

impl GroupSeatMember {
    pub fn local(
        bot_id: impl Into<String>,
        slug: impl Into<String>,
        name: impl Into<String>,
        role: GroupMemberRole,
    ) -> Self {
        Self {
            seat: RemoteBotSeat::local(bot_id),
            slug: slug.into(),
            name: name.into(),
            role,
            active: true,
        }
    }

    pub fn remote(
        environment_id: impl Into<String>,
        remote_bot_id: impl Into<String>,
        slug: impl Into<String>,
        name: impl Into<String>,
        role: GroupMemberRole,
    ) -> Self {
        Self {
            seat: RemoteBotSeat::remote(environment_id, remote_bot_id),
            slug: slug.into(),
            name: name.into(),
            role,
            active: true,
        }
    }

    pub fn with_active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    pub fn as_mention_candidate(&self) -> MentionCandidate {
        MentionCandidate::new(self.seat.bot_id(), &self.slug, &self.name)
    }

    fn as_seat_key_candidate(&self) -> MentionCandidate {
        MentionCandidate::new(self.seat.seat_key(), &self.slug, &self.name)
    }
}

/// Governance and loop-safety policy for a [`GroupRoundScheduler`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupRoundPolicy {
    pub governance_mode: GroupGovernanceMode,
    /// Maximum sequential rounds allowed per user-initiated conversation cycle.
    pub max_rounds: u32,
    /// Maximum consecutive bot-to-bot handoff rounds before halting ping-pong loops.
    pub chain_limit: u32,
    /// When `true` and a `Supervisor` seat is active, hitting `chain_limit` schedules one
    /// supervisor escalation turn (if within `max_rounds`) before halting.
    pub escalate_to_supervisor_on_limit: bool,
}

impl Default for GroupRoundPolicy {
    fn default() -> Self {
        Self {
            governance_mode: GroupGovernanceMode::LeadCoordinated,
            max_rounds: DEFAULT_MAX_ROUNDS,
            chain_limit: DEFAULT_CHAIN_LIMIT,
            escalate_to_supervisor_on_limit: true,
        }
    }
}

impl GroupRoundPolicy {
    pub fn new(governance_mode: GroupGovernanceMode) -> Self {
        Self {
            governance_mode,
            ..Self::default()
        }
    }

    pub fn with_max_rounds(mut self, max_rounds: u32) -> Self {
        self.max_rounds = max_rounds;
        self
    }

    pub fn with_chain_limit(mut self, chain_limit: u32) -> Self {
        self.chain_limit = chain_limit;
        self
    }

    pub fn with_supervisor_escalation(mut self, enabled: bool) -> Self {
        self.escalate_to_supervisor_on_limit = enabled;
        self
    }
}

/// Lifecycle state of the sequential round scheduler.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoundState {
    Idle,
    Active,
    Completed,
    StoppedMaxRounds,
    StoppedChainLimit,
}

/// Execution state of an individual seat slot within a sequential round.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnSlotStatus {
    Queued,
    Running,
    Replied,
    Skipped,
    Cancelled,
}

/// Single sequential turn slot assigned to a local or remote Bot seat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledTurn {
    pub round_number: u32,
    pub ordinal: usize,
    pub seat: RemoteBotSeat,
    pub role: GroupMemberRole,
    pub status: TurnSlotStatus,
    #[serde(default)]
    pub skip_reason: Option<String>,
    #[serde(default)]
    pub escalated: bool,
}

/// Active round snapshot managed by [`GroupRoundScheduler`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveRound {
    pub round_number: u32,
    pub turns: Vec<ScheduledTurn>,
    pub current_index: usize,
    pending_handoffs: Vec<RemoteBotSeat>,
}

/// Result returned when planning a new user-initiated round.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoundPlan {
    pub round_number: u32,
    pub state: RoundState,
    pub active_turn: Option<ScheduledTurn>,
    pub queue: Vec<ScheduledTurn>,
}

/// Outcome of completing or skipping (`skip_turn`) the active sequential turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RoundAdvance {
    /// Advanced sequentially to the next queued Bot within the same round.
    NextTurn { turn: ScheduledTurn },
    /// Current round completed and a bot-to-bot handoff opened the next sequential round.
    NextRoundStarted {
        round_number: u32,
        active_turn: ScheduledTurn,
        queue: Vec<ScheduledTurn>,
    },
    /// Ping-pong chain limit triggered supervisor-level escalation priority.
    EscalatedToSupervisor {
        round_number: u32,
        turn: ScheduledTurn,
        reason: String,
    },
    /// Round completed normally with no pending bot-to-bot handoffs.
    RoundCompleted {
        round_number: u32,
        state: RoundState,
    },
    /// Scheduler halted because `max_rounds` or `chain_limit` was reached.
    Halted {
        round_number: u32,
        state: RoundState,
        reason: String,
    },
}

/// Priority rank for three-tier governance roles (`Supervisor` > `Lead` > `Member`).
pub const fn role_priority(role: GroupMemberRole) -> u8 {
    match role {
        GroupMemberRole::Supervisor => 0,
        GroupMemberRole::Lead => 1,
        GroupMemberRole::Member => 2,
    }
}

/// Returns `true` when `text` declares no incremental contribution (empty text, `[PASS]`,
/// `[SKIP]`, `[SKIP_TURN]`, or `skip_turn`, optionally wrapped in inline backticks).
pub fn is_skip_turn_declaration(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return true;
    }
    let unwrapped = strip_matching_backticks(trimmed).trim();
    unwrapped.is_empty()
        || unwrapped.eq_ignore_ascii_case("[PASS]")
        || unwrapped.eq_ignore_ascii_case("[SKIP]")
        || unwrapped.eq_ignore_ascii_case("[SKIP_TURN]")
        || unwrapped.eq_ignore_ascii_case("skip_turn")
}

fn strip_matching_backticks(s: &str) -> &str {
    let open = s.bytes().take_while(|&b| b == b'`').count();
    if open == 0 {
        return s;
    }
    let close = s.bytes().rev().take_while(|&b| b == b'`').count();
    if open == close && s.len() >= open + close {
        &s[open..s.len() - close]
    } else {
        s
    }
}

/// Stateful sequential round scheduler & multi-Bot governance engine for a single `GroupSpace`.
#[derive(Debug, Clone)]
pub struct GroupRoundScheduler {
    group_id: String,
    policy: GroupRoundPolicy,
    members: Vec<GroupSeatMember>,
    completed_rounds: u32,
    chain_depth: u32,
    supervisor_escalated: bool,
    round_robin_cursor: usize,
    state: RoundState,
    active_round: Option<ActiveRound>,
}

impl GroupRoundScheduler {
    pub fn new(
        group_id: impl Into<String>,
        policy: GroupRoundPolicy,
        members: Vec<GroupSeatMember>,
    ) -> Self {
        Self {
            group_id: group_id.into(),
            policy,
            members,
            completed_rounds: 0,
            chain_depth: 0,
            supervisor_escalated: false,
            round_robin_cursor: 0,
            state: RoundState::Idle,
            active_round: None,
        }
    }

    pub fn with_round_robin_cursor(mut self, cursor: usize) -> Self {
        self.round_robin_cursor = cursor;
        self
    }

    pub const fn round_robin_cursor(&self) -> usize {
        self.round_robin_cursor
    }

    pub fn group_id(&self) -> &str {
        &self.group_id
    }

    pub fn policy(&self) -> &GroupRoundPolicy {
        &self.policy
    }

    pub fn members(&self) -> &[GroupSeatMember] {
        &self.members
    }

    pub fn member_by_seat(&self, seat: &RemoteBotSeat) -> Option<&GroupSeatMember> {
        self.members.iter().find(|member| &member.seat == seat)
    }

    pub fn state(&self) -> RoundState {
        self.state
    }

    pub fn completed_rounds(&self) -> u32 {
        self.completed_rounds
    }

    pub fn chain_depth(&self) -> u32 {
        self.chain_depth
    }

    pub fn active_round(&self) -> Option<&ActiveRound> {
        self.active_round.as_ref()
    }

    pub fn current_turn(&self) -> Option<&ScheduledTurn> {
        let round = self.active_round.as_ref()?;
        round
            .turns
            .get(round.current_index)
            .filter(|slot| slot.status == TurnSlotStatus::Running)
    }

    /// Start a new user-initiated cycle, superseding any open round and scheduling
    /// Round 1 strictly sequentially according to Markdown `@mention`s and `governance_mode`.
    pub fn on_user_message(&mut self, markdown: &str) -> RoundPlan {
        // Supersede any previously open round cleanly.
        if let Some(prev) = self.active_round.as_mut() {
            for slot in &mut prev.turns {
                if matches!(
                    slot.status,
                    TurnSlotStatus::Queued | TurnSlotStatus::Running
                ) {
                    slot.status = TurnSlotStatus::Cancelled;
                }
            }
        }
        self.active_round = None;
        self.completed_rounds = 0;
        self.chain_depth = 0;
        self.supervisor_escalated = false;

        if self.policy.max_rounds == 0 {
            self.state = RoundState::StoppedMaxRounds;
            return RoundPlan {
                round_number: 0,
                state: self.state,
                active_turn: None,
                queue: Vec::new(),
            };
        }

        let ordered_members = self.resolve_user_targets(markdown);
        if ordered_members.is_empty() {
            self.state = RoundState::Completed;
            return RoundPlan {
                round_number: 0,
                state: self.state,
                active_turn: None,
                queue: Vec::new(),
            };
        }

        self.start_round_with_members(ordered_members, false)
    }

    /// Early Grace Detach: the active Bot explicitly declares no incremental contribution,
    /// immediately detaching its turn without incrementing `chain_depth` and advancing to
    /// the next queued seat (or closing the round).
    pub fn skip_turn(
        &mut self,
        seat: &RemoteBotSeat,
        reason: Option<String>,
    ) -> BotResult<RoundAdvance> {
        self.ensure_active_seat(seat)?;
        let (round_number, next_turn) = {
            let round = self.active_round.as_mut().expect("validated active round");
            let current = &mut round.turns[round.current_index];
            current.status = TurnSlotStatus::Skipped;
            current.skip_reason = reason.or_else(|| Some("skip_turn".to_string()));
            (round.round_number, Self::activate_next_queued_slot(round))
        };

        if let Some(turn) = next_turn {
            return Ok(RoundAdvance::NextTurn { turn });
        }

        self.finish_round_or_handoff(round_number, Some(seat))
    }

    /// Complete the active Bot's sequential turn with `reply_markdown`.
    ///
    /// - If `reply_markdown` is a no-contribution declaration (`[PASS]`, `[SKIP_TURN]`,
    ///   `skip_turn`, or empty), delegates directly to Early Grace Detach (`skip_turn`).
    /// - Otherwise marks the slot `Replied`, extracts Markdown-aware `@mention` handoffs
    ///   (excluding the speaker and any seat already queued later in the same round), and
    ///   advances to the next sequential turn or bounded follow-up round.
    pub fn complete_turn(
        &mut self,
        seat: &RemoteBotSeat,
        reply_markdown: &str,
    ) -> BotResult<RoundAdvance> {
        self.ensure_active_seat(seat)?;
        if is_skip_turn_declaration(reply_markdown) {
            return self.skip_turn(
                seat,
                Some("early grace detach: no incremental contribution".to_string()),
            );
        }

        let handoff_targets = self.resolve_bot_handoffs(seat, reply_markdown);

        let (round_number, next_turn) = {
            let round = self.active_round.as_mut().expect("validated active round");
            round.turns[round.current_index].status = TurnSlotStatus::Replied;

            let still_queued: HashSet<String> = round
                .turns
                .iter()
                .filter(|slot| slot.status == TurnSlotStatus::Queued)
                .map(|slot| slot.seat.seat_key())
                .collect();

            for target in handoff_targets {
                let key = target.seat.seat_key();
                if still_queued.contains(&key) {
                    continue;
                }
                if !round
                    .pending_handoffs
                    .iter()
                    .any(|existing| existing.seat_key() == key)
                {
                    round.pending_handoffs.push(target.seat);
                }
            }

            (round.round_number, Self::activate_next_queued_slot(round))
        };

        if let Some(turn) = next_turn {
            return Ok(RoundAdvance::NextTurn { turn });
        }

        self.finish_round_or_handoff(round_number, Some(seat))
    }

    /// Explicitly escalate the current cycle to the highest-priority active `Supervisor`
    /// seat, respecting `max_rounds`.
    pub fn escalate_to_supervisor(
        &mut self,
        exclude_seat: Option<&RemoteBotSeat>,
    ) -> Option<ScheduledTurn> {
        if self.completed_rounds >= self.policy.max_rounds {
            return None;
        }
        let supervisor = self
            .members
            .iter()
            .find(|member| {
                member.active
                    && member.role == GroupMemberRole::Supervisor
                    && exclude_seat.is_none_or(|excluded| &member.seat != excluded)
            })?
            .clone();

        if let Some(prev) = self.active_round.as_mut() {
            for slot in &mut prev.turns {
                if matches!(
                    slot.status,
                    TurnSlotStatus::Queued | TurnSlotStatus::Running
                ) {
                    slot.status = TurnSlotStatus::Cancelled;
                }
            }
        }
        self.supervisor_escalated = true;
        let plan = self.start_round_with_members(vec![supervisor], true);
        plan.active_turn
    }

    fn ensure_active_seat(&self, seat: &RemoteBotSeat) -> BotResult<()> {
        let Some(current) = self.current_turn() else {
            return Err(BotError::InvalidInput(format!(
                "no active sequential turn in group `{}`",
                self.group_id
            )));
        };
        if &current.seat != seat {
            return Err(BotError::InvalidInput(format!(
                "seat `{}` is not the active turn owner (expected `{}`)",
                seat.seat_key(),
                current.seat.seat_key()
            )));
        }
        Ok(())
    }

    fn activate_next_queued_slot(round: &mut ActiveRound) -> Option<ScheduledTurn> {
        for idx in (round.current_index + 1)..round.turns.len() {
            if round.turns[idx].status == TurnSlotStatus::Queued {
                round.current_index = idx;
                round.turns[idx].status = TurnSlotStatus::Running;
                return Some(round.turns[idx].clone());
            }
        }
        None
    }

    fn finish_round_or_handoff(
        &mut self,
        round_number: u32,
        last_speaker: Option<&RemoteBotSeat>,
    ) -> BotResult<RoundAdvance> {
        let pending_seats = self
            .active_round
            .as_mut()
            .map(|round| std::mem::take(&mut round.pending_handoffs))
            .unwrap_or_default();

        if pending_seats.is_empty() {
            self.state = RoundState::Completed;
            return Ok(RoundAdvance::RoundCompleted {
                round_number,
                state: self.state,
            });
        }

        if self.completed_rounds >= self.policy.max_rounds {
            self.state = RoundState::StoppedMaxRounds;
            return Ok(RoundAdvance::Halted {
                round_number,
                state: self.state,
                reason: format!(
                    "reached sequential max_rounds limit ({})",
                    self.policy.max_rounds
                ),
            });
        }

        if self.chain_depth >= self.policy.chain_limit {
            if self.policy.escalate_to_supervisor_on_limit
                && !self.supervisor_escalated
                && let Some(turn) = self.escalate_to_supervisor(last_speaker)
            {
                let escalated_round = turn.round_number;
                return Ok(RoundAdvance::EscalatedToSupervisor {
                    round_number: escalated_round,
                    turn,
                    reason: format!(
                        "bot-to-bot chain_limit ({}) reached; escalated to supervisor",
                        self.policy.chain_limit
                    ),
                });
            }
            self.state = RoundState::StoppedChainLimit;
            return Ok(RoundAdvance::Halted {
                round_number,
                state: self.state,
                reason: format!(
                    "reached bot-to-bot ping-pong chain_limit ({})",
                    self.policy.chain_limit
                ),
            });
        }

        let mut next_members: Vec<GroupSeatMember> = pending_seats
            .into_iter()
            .filter_map(|seat| {
                self.members
                    .iter()
                    .find(|member| member.active && member.seat == seat)
                    .cloned()
            })
            .collect();

        if next_members.is_empty() {
            self.state = RoundState::Completed;
            return Ok(RoundAdvance::RoundCompleted {
                round_number,
                state: self.state,
            });
        }

        self.order_targets_for_mode(&mut next_members);
        self.chain_depth += 1;
        let plan = self.start_round_with_members(next_members, false);
        let active_turn = plan
            .active_turn
            .expect("non-empty next_members must yield an active turn");
        Ok(RoundAdvance::NextRoundStarted {
            round_number: plan.round_number,
            active_turn,
            queue: plan.queue,
        })
    }

    fn start_round_with_members(
        &mut self,
        ordered_members: Vec<GroupSeatMember>,
        escalated: bool,
    ) -> RoundPlan {
        self.completed_rounds += 1;
        let round_number = self.completed_rounds;
        let turns: Vec<ScheduledTurn> = ordered_members
            .into_iter()
            .enumerate()
            .map(|(ordinal, member)| ScheduledTurn {
                round_number,
                ordinal,
                seat: member.seat,
                role: member.role,
                status: if ordinal == 0 {
                    TurnSlotStatus::Running
                } else {
                    TurnSlotStatus::Queued
                },
                skip_reason: None,
                escalated,
            })
            .collect();

        let active_turn = turns.first().cloned();
        let queue = turns.clone();
        self.state = if active_turn.is_some() {
            RoundState::Active
        } else {
            RoundState::Completed
        };
        self.active_round = Some(ActiveRound {
            round_number,
            turns,
            current_index: 0,
            pending_handoffs: Vec::new(),
        });

        RoundPlan {
            round_number,
            state: self.state,
            active_turn,
            queue,
        }
    }

    fn resolve_user_targets(&mut self, markdown: &str) -> Vec<GroupSeatMember> {
        let active_members: Vec<GroupSeatMember> = self
            .members
            .iter()
            .filter(|member| member.active)
            .cloned()
            .collect();
        if active_members.is_empty() {
            return Vec::new();
        }

        let candidates: Vec<MentionCandidate> = active_members
            .iter()
            .map(GroupSeatMember::as_seat_key_candidate)
            .collect();
        let parsed = parse_markdown_mentions(markdown, &candidates);

        if parsed.is_broadcast {
            return self.resolve_broadcast_targets(&active_members, None);
        }

        if !parsed.bot_ids.is_empty() {
            let mut mentioned: Vec<GroupSeatMember> = parsed
                .bot_ids
                .iter()
                .filter_map(|seat_key| {
                    active_members
                        .iter()
                        .find(|member| member.seat.seat_key() == *seat_key)
                        .cloned()
                })
                .collect();
            self.order_targets_for_mode(&mut mentioned);
            return mentioned;
        }

        // No explicit `@mention` and no broadcast: apply governance-mode default routing.
        match self.policy.governance_mode {
            GroupGovernanceMode::SupervisorLed => {
                let supervisors = filter_role(&active_members, GroupMemberRole::Supervisor);
                if !supervisors.is_empty() {
                    return supervisors;
                }
                let leads = filter_role(&active_members, GroupMemberRole::Lead);
                if !leads.is_empty() {
                    return leads;
                }
                vec![active_members[0].clone()]
            }
            GroupGovernanceMode::LeadCoordinated => {
                let leads = filter_role(&active_members, GroupMemberRole::Lead);
                if !leads.is_empty() {
                    return leads;
                }
                let supervisors = filter_role(&active_members, GroupMemberRole::Supervisor);
                if !supervisors.is_empty() {
                    return supervisors;
                }
                vec![active_members[0].clone()]
            }
            GroupGovernanceMode::PeerRoundRobin => {
                let idx = self.round_robin_cursor % active_members.len();
                self.round_robin_cursor = (idx + 1) % active_members.len();
                vec![active_members[idx].clone()]
            }
        }
    }

    fn resolve_bot_handoffs(
        &mut self,
        speaker: &RemoteBotSeat,
        reply_markdown: &str,
    ) -> Vec<GroupSeatMember> {
        let active_members: Vec<GroupSeatMember> = self
            .members
            .iter()
            .filter(|member| member.active)
            .cloned()
            .collect();
        if active_members.is_empty() {
            return Vec::new();
        }

        let candidates: Vec<MentionCandidate> = active_members
            .iter()
            .map(GroupSeatMember::as_seat_key_candidate)
            .collect();
        let parsed = parse_markdown_mentions(reply_markdown, &candidates);

        if parsed.is_broadcast {
            return self.resolve_broadcast_targets(&active_members, Some(speaker));
        }

        let speaker_key = speaker.seat_key();
        let mut mentioned: Vec<GroupSeatMember> = parsed
            .bot_ids
            .iter()
            .filter(|seat_key| **seat_key != speaker_key)
            .filter_map(|seat_key| {
                active_members
                    .iter()
                    .find(|member| member.seat.seat_key() == *seat_key)
                    .cloned()
            })
            .collect();
        self.order_targets_for_mode(&mut mentioned);
        mentioned
    }

    fn resolve_broadcast_targets(
        &mut self,
        active_members: &[GroupSeatMember],
        exclude: Option<&RemoteBotSeat>,
    ) -> Vec<GroupSeatMember> {
        let mut eligible: Vec<GroupSeatMember> = active_members
            .iter()
            .filter(|member| exclude.is_none_or(|excluded| &member.seat != excluded))
            .cloned()
            .collect();
        if eligible.is_empty() {
            return eligible;
        }
        match self.policy.governance_mode {
            GroupGovernanceMode::SupervisorLed | GroupGovernanceMode::LeadCoordinated => {
                // Stable sort preserves roster order within each governance role tier.
                eligible.sort_by_key(|member| role_priority(member.role));
            }
            GroupGovernanceMode::PeerRoundRobin => {
                let rot = self.round_robin_cursor % eligible.len();
                eligible.rotate_left(rot);
                self.round_robin_cursor = (rot + 1) % eligible.len();
            }
        }
        eligible
    }

    fn order_targets_for_mode(&self, targets: &mut [GroupSeatMember]) {
        match self.policy.governance_mode {
            // Supervisor (0) -> Lead (1) -> Member (2), preserving first-mention order on ties.
            GroupGovernanceMode::SupervisorLed | GroupGovernanceMode::LeadCoordinated => {
                targets.sort_by_key(|member| role_priority(member.role));
            }
            // Direct-mention / peer mode preserves exact mention appearance order.
            GroupGovernanceMode::PeerRoundRobin => {}
        }
    }
}

fn filter_role(members: &[GroupSeatMember], role: GroupMemberRole) -> Vec<GroupSeatMember> {
    members
        .iter()
        .filter(|member| member.role == role)
        .cloned()
        .collect()
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    fn sample_members() -> Vec<GroupSeatMember> {
        vec![
            GroupSeatMember::local("bot-sup", "sup", "Supervisor", GroupMemberRole::Supervisor),
            GroupSeatMember::local("bot-lead", "lead", "Lead", GroupMemberRole::Lead),
            GroupSeatMember::local("bot-dev", "dev", "Dev", GroupMemberRole::Member),
        ]
    }

    #[test]
    fn sequential_broadcast_advances_one_seat_at_a_time_and_handles_pass() {
        let mut scheduler = GroupRoundScheduler::new(
            "grp-1",
            GroupRoundPolicy::new(GroupGovernanceMode::LeadCoordinated),
            sample_members(),
        );
        let plan = scheduler.on_user_message("@all review release checklist");
        assert_eq!(plan.round_number, 1);
        assert_eq!(plan.queue.len(), 3);
        let first = plan.active_turn.expect("first active turn");
        assert_eq!(first.seat, RemoteBotSeat::local("bot-sup"));
        assert_eq!(first.status, TurnSlotStatus::Running);
        assert_eq!(plan.queue[1].status, TurnSlotStatus::Queued);
        assert_eq!(plan.queue[2].status, TurnSlotStatus::Queued);

        // First seat replies [PASS] -> early grace detach to second seat without incrementing chain_depth.
        let adv1 = scheduler
            .complete_turn(&RemoteBotSeat::local("bot-sup"), "[PASS]")
            .expect("complete first turn with PASS");
        assert_eq!(scheduler.chain_depth(), 0);
        let second = match adv1 {
            RoundAdvance::NextTurn { turn } => turn,
            other => panic!("expected NextTurn, got {other:?}"),
        };
        assert_eq!(second.seat, RemoteBotSeat::local("bot-lead"));

        let adv2 = scheduler
            .complete_turn(&RemoteBotSeat::local("bot-lead"), "Checked CI pipeline.")
            .expect("complete second turn");
        let third = match adv2 {
            RoundAdvance::NextTurn { turn } => turn,
            other => panic!("expected NextTurn, got {other:?}"),
        };
        assert_eq!(third.seat, RemoteBotSeat::local("bot-dev"));

        let adv3 = scheduler
            .complete_turn(&RemoteBotSeat::local("bot-dev"), "All tests green.")
            .expect("complete third turn");
        assert!(matches!(
            adv3,
            RoundAdvance::RoundCompleted {
                round_number: 1,
                state: RoundState::Completed
            }
        ));
    }

    #[test]
    fn mention_handoff_enforces_chain_limit_and_escalates_to_supervisor() {
        let policy = GroupRoundPolicy::new(GroupGovernanceMode::LeadCoordinated)
            .with_chain_limit(1)
            .with_max_rounds(4)
            .with_supervisor_escalation(true);
        let mut scheduler = GroupRoundScheduler::new("grp-chain", policy, sample_members());

        let plan = scheduler.on_user_message("@lead start investigation");
        let first = plan.active_turn.expect("lead seat");
        assert_eq!(first.seat, RemoteBotSeat::local("bot-lead"));

        // Lead hands off to @dev -> chain_depth becomes 1, Round 2 starts.
        let adv1 = scheduler
            .complete_turn(
                &RemoteBotSeat::local("bot-lead"),
                "Over to @dev to check logs.",
            )
            .expect("handoff to dev");
        match adv1 {
            RoundAdvance::NextRoundStarted {
                round_number,
                active_turn,
                ..
            } => {
                assert_eq!(round_number, 2);
                assert_eq!(active_turn.seat, RemoteBotSeat::local("bot-dev"));
            }
            other => panic!("expected NextRoundStarted, got {other:?}"),
        }
        assert_eq!(scheduler.chain_depth(), 1);

        // Dev pings back @lead -> hits chain_limit(1) -> escalates to Supervisor!
        let adv2 = scheduler
            .complete_turn(&RemoteBotSeat::local("bot-dev"), "@lead can you re-verify?")
            .expect("chain_limit escalation");
        match adv2 {
            RoundAdvance::EscalatedToSupervisor {
                round_number, turn, ..
            } => {
                assert_eq!(round_number, 3);
                assert_eq!(turn.seat, RemoteBotSeat::local("bot-sup"));
                assert!(turn.escalated);
            }
            other => panic!("expected EscalatedToSupervisor, got {other:?}"),
        }

        // Supervisor still mentioning @dev after escalation -> Halted with StoppedChainLimit.
        let adv3 = scheduler
            .complete_turn(&RemoteBotSeat::local("bot-sup"), "@dev final note")
            .expect("halt after escalation");
        assert!(matches!(
            adv3,
            RoundAdvance::Halted {
                state: RoundState::StoppedChainLimit,
                ..
            }
        ));
    }
}
