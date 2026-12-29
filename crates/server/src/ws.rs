use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use application::{
    ApplicationError, ConversationRepository, ConversationSubscriptionRegistrar, Principal,
};
use async_trait::async_trait;
use axum::{
    extract::{
        Extension, State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    response::Response,
};
use futures::{SinkExt, StreamExt};
use remote_protocol::{
    ConversationId, ErrorCode, ErrorEnvelope, OperationId, RemoteEvent, SubscriptionBootstrap,
    SubscriptionClientMessage, SubscriptionId, SubscriptionResource, SubscriptionServerMessage,
};
use tokio::{
    sync::mpsc::{self, error::TrySendError},
    task::JoinHandle,
};

use crate::{
    AuthenticatedCredential,
    host::events::{DurableWakeTarget, EventLane, SharedHostEvent},
    runtime::ServerState,
};

/// Safety-net durable subscription reconciliation cadence when SQLite commit-hook
/// push wakeups are attached.
const LIVE_RECONCILE_INTERVAL: Duration = Duration::from_secs(30);
/// Fallback durable reconciliation cadence for standalone `ServerRuntime` instances
/// without a wired DB commit-hook wakeup producer (e.g. bare in-memory test pools).
const LIVE_FALLBACK_RECONCILE_INTERVAL: Duration = Duration::from_millis(250);
/// Safety-net credential revocation reconciliation cadence (in-process push handles revocations).
const REVOCATION_RECONCILE_INTERVAL: Duration = Duration::from_secs(30);
const KEEP_ALIVE_INTERVAL: Duration = Duration::from_secs(15);
const KEEP_ALIVE_TIMEOUT: Duration = Duration::from_secs(45);
const WS_WRITE_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_CLIENT_FRAME_BYTES: usize = 1024 * 1024;
/// Bounded per-WebSocket outbound queue capacity for streaming data frames.
/// Sized to absorb initial attach/reconnect snapshot bursts across multi-tab
/// desktop sessions (while staying below the 1024-event topic broadcast window)
/// and still evict genuinely stalled sinks promptly.
pub(crate) const WS_WRITER_QUEUE_CAPACITY: usize = 768;
/// Bounded per-WebSocket prioritized control queue capacity.
const WS_CONTROL_QUEUE_CAPACITY: usize = 512;
/// Bounded per-WebSocket topic multiplexer queue capacity.
const WS_TOPIC_MUX_CAPACITY: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WriterSendError {
    /// Outbound queue filled up (slow/stalled client) — trigger backpressure eviction.
    BackpressureEvicted,
    /// Writer actor exited or underlying socket closed.
    Closed,
}

/// Per-WebSocket bounded outbound writer actor handle.
///
/// Prioritizes control frames (`Control` lane, protocol responses, pongs, errors) ahead of
/// bounded streaming data frames (`mpsc::channel(256)`), and never blocks `HostEventBus` or
/// healthy sibling WebSocket clients when a slow client stalls.
struct WsWriterActor {
    control_tx: Option<mpsc::Sender<Message>>,
    data_tx: Option<mpsc::Sender<Message>>,
    task: Option<JoinHandle<()>>,
}

impl WsWriterActor {
    fn spawn<S>(mut sender: S) -> Self
    where
        S: futures::Sink<Message> + Unpin + Send + 'static,
    {
        let (control_tx, mut control_rx) = mpsc::channel::<Message>(WS_CONTROL_QUEUE_CAPACITY);
        let (data_tx, mut data_rx) = mpsc::channel::<Message>(WS_WRITER_QUEUE_CAPACITY);
        let task = tokio::spawn(async move {
            loop {
                let next_frame = tokio::select! {
                    biased;
                    frame = control_rx.recv() => match frame {
                        Some(frame) => frame,
                        None => break,
                    },
                    frame = data_rx.recv() => match frame {
                        Some(frame) => frame,
                        None => break,
                    },
                };
                if send_frame(&mut sender, next_frame).await.is_err() {
                    break;
                }
            }
        });
        Self {
            control_tx: Some(control_tx),
            data_tx: Some(data_tx),
            task: Some(task),
        }
    }

    fn try_send_control(&self, frame: Message) -> Result<(), WriterSendError> {
        let Some(tx) = self.control_tx.as_ref() else {
            return Err(WriterSendError::Closed);
        };
        match tx.try_send(frame) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err(WriterSendError::BackpressureEvicted),
            Err(TrySendError::Closed(_)) => Err(WriterSendError::Closed),
        }
    }

    fn try_send_lane(&self, lane: EventLane, frame: Message) -> Result<(), WriterSendError> {
        match lane {
            EventLane::Control => self.try_send_control(frame),
            EventLane::LiveDelta => {
                let Some(tx) = self.data_tx.as_ref() else {
                    return Err(WriterSendError::Closed);
                };
                match tx.try_send(frame) {
                    Ok(()) => Ok(()),
                    Err(TrySendError::Full(_)) => Err(WriterSendError::BackpressureEvicted),
                    Err(TrySendError::Closed(_)) => Err(WriterSendError::Closed),
                }
            }
            EventLane::Background => {
                let Some(tx) = self.data_tx.as_ref() else {
                    return Err(WriterSendError::Closed);
                };
                match tx.try_send(frame) {
                    Ok(()) | Err(TrySendError::Full(_)) => Ok(()),
                    Err(TrySendError::Closed(_)) => Err(WriterSendError::Closed),
                }
            }
        }
    }

    fn send_message(
        &self,
        message: SubscriptionServerMessage,
        e2ee_cipher: Option<&ring::aead::LessSafeKey>,
        lane: EventLane,
    ) -> Result<(), WriterSendError> {
        let text = serde_json::to_string(&message).map_err(|_| WriterSendError::Closed)?;
        self.send_json_text(text, e2ee_cipher, lane)
    }

    fn send_shared_event(
        &self,
        subscription_id: SubscriptionId,
        event: &SharedHostEvent,
        e2ee_cipher: Option<&ring::aead::LessSafeKey>,
    ) -> Result<(), WriterSendError> {
        let text = event.format_ws_event_frame(subscription_id);
        self.send_json_text(text, e2ee_cipher, event.lane)
    }

    fn send_json_text(
        &self,
        text: String,
        e2ee_cipher: Option<&ring::aead::LessSafeKey>,
        lane: EventLane,
    ) -> Result<(), WriterSendError> {
        let wire_text =
            encode_ws_wire_text(text, e2ee_cipher).map_err(|()| WriterSendError::Closed)?;
        self.try_send_lane(lane, Message::Text(wire_text.into()))
    }
}

impl Drop for WsWriterActor {
    fn drop(&mut self) {
        self.control_tx.take();
        self.data_tx.take();
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

enum TopicDelivery {
    Event(SharedHostEvent),
    Lagged { topic: String, skipped: u64 },
}

struct TopicPump {
    refs: usize,
    task: JoinHandle<()>,
}

/// Per-WebSocket topic-partitioned subscription multiplexer.
///
/// Subscribes only to the exact topics attached by this client so unrelated bus traffic
/// never wakes the socket task.
struct WsTopicMux {
    tx: mpsc::Sender<TopicDelivery>,
    rx: mpsc::Receiver<TopicDelivery>,
    pumps: HashMap<String, TopicPump>,
}

impl WsTopicMux {
    fn new() -> Self {
        let (tx, rx) = mpsc::channel(WS_TOPIC_MUX_CAPACITY);
        Self {
            tx,
            rx,
            pumps: HashMap::new(),
        }
    }

    fn retain(&mut self, bus: &crate::HostEventBus, topic: &str) {
        if let Some(pump) = self.pumps.get_mut(topic) {
            pump.refs = pump.refs.saturating_add(1);
            return;
        }
        let mut sub = bus.subscribe_topic(topic);
        let tx = self.tx.clone();
        let topic_name = topic.to_string();
        let task = tokio::spawn(async move {
            loop {
                match sub.recv().await {
                    Ok(event) => {
                        if tx.send(TopicDelivery::Event(event)).await.is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        if tx
                            .send(TopicDelivery::Lagged {
                                topic: topic_name.clone(),
                                skipped,
                            })
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });
        self.pumps
            .insert(topic.to_string(), TopicPump { refs: 1, task });
    }

    fn release(&mut self, topic: &str) {
        let remove = match self.pumps.get_mut(topic) {
            Some(pump) if pump.refs > 1 => {
                pump.refs -= 1;
                false
            }
            Some(_) => true,
            None => false,
        };
        if remove && let Some(pump) = self.pumps.remove(topic) {
            pump.task.abort();
        }
    }

    async fn recv(&mut self) -> Option<TopicDelivery> {
        self.rx.recv().await
    }
}

impl Drop for WsTopicMux {
    fn drop(&mut self) {
        for (_, pump) in self.pumps.drain() {
            pump.task.abort();
        }
    }
}

fn topics_for_subscription(
    sub: &ActiveSubscription,
    watch_conversation_bus_topics: bool,
) -> Vec<String> {
    match sub {
        ActiveSubscription::HostEvent { channel, .. }
        | ActiveSubscription::PatchStream { channel, .. } => vec![channel.clone()],
        ActiveSubscription::Conversation {
            conversation_id, ..
        } => {
            if watch_conversation_bus_topics {
                vec![
                    format!("conversation-events:{}", conversation_id.as_uuid()),
                    "conversation-events".to_string(),
                ]
            } else {
                Vec::new()
            }
        }
        ActiveSubscription::WorkflowRun { .. } => Vec::new(),
    }
}

struct DurablePollingRegistration;

#[async_trait]
impl ConversationSubscriptionRegistrar for DurablePollingRegistration {
    async fn register(
        &self,
        _subscription_id: SubscriptionId,
        _conversation_id: ConversationId,
    ) -> Result<(), ApplicationError> {
        Ok(())
    }
}

#[derive(Clone)]
enum ActiveSubscription {
    Conversation {
        conversation_id: ConversationId,
        after_sequence: i64,
    },
    WorkflowRun {
        run_id: uuid::Uuid,
        after_sequence: i64,
    },
    HostEvent {
        channel: String,
        after_sequence: i64,
        exact: bool,
    },
    PatchStream {
        channel: String,
        after_sequence: i64,
    },
}

impl ActiveSubscription {
    const fn after_sequence(&self) -> i64 {
        match self {
            Self::Conversation { after_sequence, .. }
            | Self::WorkflowRun { after_sequence, .. }
            | Self::HostEvent { after_sequence, .. }
            | Self::PatchStream { after_sequence, .. } => *after_sequence,
        }
    }

    fn advance(&mut self, sequence: i64) {
        match self {
            Self::Conversation { after_sequence, .. }
            | Self::WorkflowRun { after_sequence, .. }
            | Self::HostEvent { after_sequence, .. }
            | Self::PatchStream { after_sequence, .. } => *after_sequence = sequence,
        }
    }
}

struct PatchStreamRegistry<'a> {
    bus: &'a crate::HostEventBus,
    keys: HashMap<SubscriptionId, String>,
}

impl<'a> PatchStreamRegistry<'a> {
    fn new(bus: &'a crate::HostEventBus) -> Self {
        Self {
            bus,
            keys: HashMap::new(),
        }
    }

    fn track(&mut self, subscription_id: SubscriptionId, task_key: String) {
        self.release(&subscription_id);
        self.bus.retain_stream_task(&task_key);
        self.keys.insert(subscription_id, task_key);
    }

    fn release(&mut self, subscription_id: &SubscriptionId) {
        if let Some(previous_key) = self.keys.remove(subscription_id) {
            self.bus.release_stream_task(&previous_key);
        }
    }
}

impl Drop for PatchStreamRegistry<'_> {
    fn drop(&mut self) {
        for (_, task_key) in self.keys.drain() {
            self.bus.release_stream_task(&task_key);
        }
    }
}

fn has_durable_subscriptions(subscriptions: &HashMap<SubscriptionId, ActiveSubscription>) -> bool {
    subscriptions.values().any(|sub| {
        matches!(
            sub,
            ActiveSubscription::Conversation { .. } | ActiveSubscription::WorkflowRun { .. }
        )
    })
}

pub(crate) async fn ws_handler<R>(
    State(state): State<Arc<ServerState<R>>>,
    Extension(credential): Extension<AuthenticatedCredential>,
    e2ee_session: Option<Extension<crate::e2ee::E2eeSession>>,
    upgrade: WebSocketUpgrade,
) -> Response
where
    R: ConversationRepository + Send + Sync + 'static,
{
    let e2ee = e2ee_session.map(|ext| ext.0);
    upgrade
        .max_frame_size(MAX_CLIENT_FRAME_BYTES)
        .max_message_size(MAX_CLIENT_FRAME_BYTES)
        .protocols(["dimo.v1"])
        .on_upgrade(move |socket| handle_socket(socket, state, credential, e2ee))
}

async fn handle_socket<R>(
    socket: WebSocket,
    state: Arc<ServerState<R>>,
    credential: AuthenticatedCredential,
    e2ee_session: Option<crate::e2ee::E2eeSession>,
) where
    R: ConversationRepository + Send + Sync + 'static,
{
    let (sender, mut receiver) = socket.split();
    let writer = WsWriterActor::spawn(sender);
    let mut ws_e2ee_key: Option<[u8; 32]> = e2ee_session
        .as_ref()
        .filter(|s| s.active_e2ee)
        .map(|s| s.key);
    let mut ws_e2ee_cipher: Option<Arc<ring::aead::LessSafeKey>> = e2ee_session
        .as_ref()
        .filter(|s| s.active_e2ee)
        .and_then(|s| crate::e2ee::cached_aead_key_for_session(&s.session_id, &s.key).ok());
    let mut subscriptions = HashMap::<SubscriptionId, ActiveSubscription>::new();
    let mut patch_streams = PatchStreamRegistry::new(&state.events);
    let mut topic_mux = WsTopicMux::new();
    let watch_conversation_bus_topics = !state.events.has_durable_wake_producer();

    let live_interval = if state.events.has_durable_wake_producer() {
        LIVE_RECONCILE_INTERVAL
    } else {
        LIVE_FALLBACK_RECONCILE_INTERVAL
    };
    let mut live_ticker =
        tokio::time::interval_at(tokio::time::Instant::now() + live_interval, live_interval);
    live_ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut revocation_ticker = tokio::time::interval_at(
        tokio::time::Instant::now() + REVOCATION_RECONCILE_INTERVAL,
        REVOCATION_RECONCILE_INTERVAL,
    );
    revocation_ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut keepalive_ticker = tokio::time::interval_at(
        tokio::time::Instant::now() + KEEP_ALIVE_INTERVAL,
        KEEP_ALIVE_INTERVAL,
    );
    keepalive_ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    let mut last_client_activity = tokio::time::Instant::now();
    let principal = credential.principal();
    let mut revocation_rx = state.events.subscribe_revocation();
    let mut durable_wake_rx = state.events.subscribe_durable_wake();

    loop {
        tokio::select! {
            incoming = receiver.next() => {
                let Some(Ok(message)) = incoming else {
                    break;
                };
                last_client_activity = tokio::time::Instant::now();
                let text = match message {
                    Message::Close(_) => break,
                    Message::Ping(_) => {
                        // axum / tokio-tungstenite automatically queues and flushes the
                        // protocol Pong reply for incoming Ping frames; sending a second
                        // Pong through WsWriterActor would duplicate the control frame.
                        continue;
                    }
                    Message::Pong(_) => continue,
                    Message::Text(text) => text,
                    Message::Binary(_) => continue,
                };
                let Ok(decoded_text) = decode_ws_text_with_cipher(
                    &text,
                    e2ee_session.as_ref(),
                    &mut ws_e2ee_key,
                    &mut ws_e2ee_cipher,
                ) else {
                    break;
                };
                let message = match serde_json::from_str::<SubscriptionClientMessage>(&decoded_text) {
                    Ok(message) => message,
                    Err(error) => {
                        if writer
                            .send_message(
                                SubscriptionServerMessage::Error {
                                    error: ErrorEnvelope::new(
                                        ErrorCode::BadRequest,
                                        format!("invalid subscription message: {error}"),
                                        false,
                                        OperationId::new(),
                                    ),
                                    subscription_id: None,
                                },
                                ws_e2ee_cipher.as_deref(),
                                EventLane::Control,
                            )
                            .is_err()
                        {
                            break;
                        }
                        continue;
                    }
                };
                if handle_client_message(
                    state.as_ref(),
                    &principal,
                    message,
                    watch_conversation_bus_topics,
                    &mut subscriptions,
                    &mut patch_streams,
                    &mut topic_mux,
                    &writer,
                    ws_e2ee_cipher.as_deref(),
                )
                .await
                .is_err()
                {
                    break;
                }
            }
            changed = revocation_rx.changed() => {
                if changed.is_err() || !verify_credential_or_close(&state, &credential, &writer, ws_e2ee_cipher.as_deref()).await {
                    return;
                }
            }
            _ = revocation_ticker.tick() => {
                if !verify_credential_or_close(&state, &credential, &writer, ws_e2ee_cipher.as_deref()).await {
                    return;
                }
            }
            delivery = topic_mux.recv() => {
                let Some(delivery) = delivery else {
                    break;
                };
                match delivery {
                    TopicDelivery::Lagged { topic, skipped } => {
                        tracing::warn!(
                            %topic,
                            skipped,
                            "websocket topic receiver lagged; recovering subscriptions"
                        );
                        if crate::HostEventBus::is_patch_stream_channel(&topic) {
                            if detach_lagged_patch_streams_for_topic(
                                Some(&topic),
                                skipped,
                                &mut subscriptions,
                                &mut patch_streams,
                                &mut topic_mux,
                                &writer,
                                ws_e2ee_cipher.as_deref(),
                            )
                            .is_err()
                            {
                                break;
                            }
                            continue;
                        }
                        if has_durable_subscriptions(&subscriptions)
                            && reconcile_durable_subscriptions(
                                state.as_ref(),
                                &principal,
                                watch_conversation_bus_topics,
                                &mut subscriptions,
                                &mut patch_streams,
                                &mut topic_mux,
                                DurableWakeTarget::All,
                                &writer,
                                ws_e2ee_cipher.as_deref(),
                            )
                            .await
                            .is_err()
                        {
                            break;
                        }
                        if recover_lagged_host_events(
                            state.as_ref(),
                            Some(&topic),
                            skipped,
                            &mut subscriptions,
                            &mut topic_mux,
                            &writer,
                            ws_e2ee_cipher.as_deref(),
                        )
                        .is_err()
                        {
                            break;
                        }
                    }
                    TopicDelivery::Event(event) => {
                        let matching_ids = subscriptions
                            .iter()
                            .filter(|(_, subscription)| match subscription {
                                ActiveSubscription::PatchStream {
                                    channel,
                                    after_sequence,
                                } => event.sequence > *after_sequence && channel.as_str() == event.channel.as_ref(),
                                ActiveSubscription::HostEvent {
                                    channel,
                                    after_sequence,
                                    exact,
                                } => {
                                    event.sequence > *after_sequence
                                        && (channel.as_str() == event.channel.as_ref()
                                            || (!*exact
                                                && event
                                                    .channel
                                                    .strip_prefix(channel.as_str())
                                                    .is_some_and(|rest| rest.starts_with(':'))))
                                }
                                _ => false,
                            })
                            .map(|(id, _)| *id)
                            .collect::<Vec<_>>();
                        for subscription_id in matching_ids {
                            match writer.send_shared_event(
                                subscription_id,
                                &event,
                                ws_e2ee_cipher.as_deref(),
                            ) {
                                Ok(()) => {
                                    if let Some(subscription) =
                                        subscriptions.get_mut(&subscription_id)
                                    {
                                        subscription.advance(event.sequence);
                                    }
                                }
                                Err(WriterSendError::BackpressureEvicted)
                                    if event.lane == EventLane::LiveDelta =>
                                {
                                    tracing::warn!(
                                        %subscription_id,
                                        channel = %event.channel,
                                        "detaching lagging live-delta websocket subscription after outbound queue saturation"
                                    );
                                    if detach_backpressured_subscription(
                                        subscription_id,
                                        format!(
                                            "live delta queue saturated on `{}`; reconnect to resync",
                                            event.channel
                                        ),
                                        watch_conversation_bus_topics,
                                        &mut subscriptions,
                                        &mut patch_streams,
                                        &mut topic_mux,
                                        &writer,
                                        ws_e2ee_cipher.as_deref(),
                                    )
                                    .is_err()
                                    {
                                        return;
                                    }
                                }
                                Err(err) => {
                                    if err == WriterSendError::BackpressureEvicted {
                                        tracing::warn!(
                                            %subscription_id,
                                            channel = %event.channel,
                                            "evicting stalled websocket client after control queue overflow"
                                        );
                                    }
                                    return;
                                }
                            }
                        }
                        if watch_conversation_bus_topics
                            && let Some(target) = conversation_wake_target(&event.channel)
                            && subscriptions
                                .values()
                                .any(|sub| matches_durable_wake_target(sub, target))
                        {
                            let targets =
                                coalesce_durable_wake_targets(target, &mut durable_wake_rx);
                            for wake_target in targets {
                                if reconcile_durable_subscriptions(
                                    state.as_ref(),
                                    &principal,
                                    watch_conversation_bus_topics,
                                    &mut subscriptions,
                                    &mut patch_streams,
                                    &mut topic_mux,
                                    wake_target,
                                    &writer,
                                    ws_e2ee_cipher.as_deref(),
                                )
                                .await
                                .is_err()
                                {
                                    return;
                                }
                            }
                        }
                    }
                }
            }
            wake = durable_wake_rx.recv(), if has_durable_subscriptions(&subscriptions) => {
                let first_target = match wake {
                    Ok(target) => target,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        DurableWakeTarget::All
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                };
                let targets = coalesce_durable_wake_targets(first_target, &mut durable_wake_rx);
                for target in targets {
                    if reconcile_durable_subscriptions(
                        state.as_ref(),
                        &principal,
                        watch_conversation_bus_topics,
                        &mut subscriptions,
                        &mut patch_streams,
                        &mut topic_mux,
                        target,
                        &writer,
                        ws_e2ee_cipher.as_deref(),
                    )
                    .await
                    .is_err()
                    {
                        return;
                    }
                }
            }
            _ = keepalive_ticker.tick() => {
                if last_client_activity.elapsed() >= KEEP_ALIVE_TIMEOUT {
                    break;
                }
                if writer.try_send_control(Message::Ping(Default::default())).is_err() {
                    break;
                }
            }
            _ = live_ticker.tick(), if has_durable_subscriptions(&subscriptions) => {
                if reconcile_durable_subscriptions(
                    state.as_ref(),
                    &principal,
                    watch_conversation_bus_topics,
                    &mut subscriptions,
                    &mut patch_streams,
                    &mut topic_mux,
                    DurableWakeTarget::All,
                    &writer,
                    ws_e2ee_cipher.as_deref(),
                )
                .await
                .is_err()
                {
                    break;
                }
            }
        }
    }
}

async fn verify_credential_or_close<R>(
    state: &ServerState<R>,
    credential: &AuthenticatedCredential,
    writer: &WsWriterActor,
    e2ee_cipher: Option<&ring::aead::LessSafeKey>,
) -> bool
where
    R: ConversationRepository + Send + Sync + 'static,
{
    match state.is_credential_active(credential).await {
        Ok(true) => true,
        Ok(false) => {
            let _ = writer.send_message(
                SubscriptionServerMessage::Error {
                    error: ErrorEnvelope::new(
                        ErrorCode::Unauthorized,
                        "credential has been revoked",
                        false,
                        OperationId::new(),
                    ),
                    subscription_id: None,
                },
                e2ee_cipher,
                EventLane::Control,
            );
            // Allow the writer actor to flush the control frame briefly before disconnect.
            tokio::time::sleep(Duration::from_millis(25)).await;
            false
        }
        Err(_) => false,
    }
}

#[allow(clippy::too_many_arguments)]
fn detach_backpressured_subscription(
    subscription_id: SubscriptionId,
    reason: String,
    watch_conversation_bus_topics: bool,
    subscriptions: &mut HashMap<SubscriptionId, ActiveSubscription>,
    patch_streams: &mut PatchStreamRegistry<'_>,
    topic_mux: &mut WsTopicMux,
    writer: &WsWriterActor,
    e2ee_cipher: Option<&ring::aead::LessSafeKey>,
) -> Result<(), WriterSendError> {
    if let Some(previous) = subscriptions.remove(&subscription_id) {
        for topic in topics_for_subscription(&previous, watch_conversation_bus_topics) {
            topic_mux.release(&topic);
        }
    }
    patch_streams.release(&subscription_id);
    writer.send_message(
        SubscriptionServerMessage::Detached {
            subscription_id,
            reason,
        },
        e2ee_cipher,
        EventLane::Control,
    )
}

fn detach_lagged_patch_streams_for_topic(
    topic_filter: Option<&str>,
    skipped: u64,
    subscriptions: &mut HashMap<SubscriptionId, ActiveSubscription>,
    patch_streams: &mut PatchStreamRegistry<'_>,
    topic_mux: &mut WsTopicMux,
    writer: &WsWriterActor,
    e2ee_cipher: Option<&ring::aead::LessSafeKey>,
) -> Result<(), WriterSendError> {
    let lagged_ids = subscriptions
        .iter()
        .filter_map(|(id, subscription)| match subscription {
            ActiveSubscription::PatchStream { channel, .. }
                if topic_filter.is_none_or(|target| target == channel.as_str()) =>
            {
                Some((*id, channel.clone()))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    for (subscription_id, channel) in lagged_ids {
        subscriptions.remove(&subscription_id);
        patch_streams.release(&subscription_id);
        topic_mux.release(&channel);
        writer.send_message(
            SubscriptionServerMessage::Detached {
                subscription_id,
                reason: format!(
                    "patch stream lagged by {skipped} messages; reconnect to resync snapshot"
                ),
            },
            e2ee_cipher,
            EventLane::Control,
        )?;
    }
    Ok(())
}

fn recover_lagged_host_events<R>(
    state: &ServerState<R>,
    topic_filter: Option<&str>,
    skipped: u64,
    subscriptions: &mut HashMap<SubscriptionId, ActiveSubscription>,
    topic_mux: &mut WsTopicMux,
    writer: &WsWriterActor,
    e2ee_cipher: Option<&ring::aead::LessSafeKey>,
) -> Result<(), WriterSendError>
where
    R: ConversationRepository + Send + Sync + 'static,
{
    let host_subs = subscriptions
        .iter()
        .filter_map(|(id, subscription)| match subscription {
            ActiveSubscription::HostEvent {
                channel,
                after_sequence,
                exact,
            } if topic_filter.is_none_or(|target| target == channel.as_str()) => {
                Some((*id, channel.clone(), *after_sequence, *exact))
            }
            _ => None,
        })
        .collect::<Vec<_>>();

    for (subscription_id, channel, after_sequence, exact) in host_subs {
        if crate::HostEventBus::is_patch_stream_channel(&channel) {
            subscriptions.remove(&subscription_id);
            topic_mux.release(&channel);
            writer.send_message(
                SubscriptionServerMessage::Detached {
                    subscription_id,
                    reason: format!(
                        "event stream lagged by {skipped} messages; reconnect to resync snapshot"
                    ),
                },
                e2ee_cipher,
                EventLane::Control,
            )?;
            continue;
        }
        for event in state
            .events
            .latest_shared_invalidations_for(&channel, exact, after_sequence)
        {
            if let Some(subscription) = subscriptions.get_mut(&subscription_id) {
                subscription.advance(event.sequence);
            }
            writer.send_shared_event(subscription_id, &event, e2ee_cipher)?;
        }
    }
    Ok(())
}

fn conversation_wake_target(channel: &str) -> Option<DurableWakeTarget> {
    if channel == "conversation-events" {
        return Some(DurableWakeTarget::Conversations);
    }
    channel
        .strip_prefix("conversation-events:")
        .and_then(|raw| uuid::Uuid::parse_str(raw).ok())
        .map(DurableWakeTarget::Conversation)
}

fn coalesce_durable_wake_targets(
    first: DurableWakeTarget,
    rx: &mut tokio::sync::broadcast::Receiver<DurableWakeTarget>,
) -> Vec<DurableWakeTarget> {
    let mut wake_all = false;
    let mut wake_all_conversations = false;
    let mut wake_all_workflows = false;
    let mut conv_ids = HashSet::new();
    let mut run_ids = HashSet::new();

    let mut fold = |target: DurableWakeTarget| match target {
        DurableWakeTarget::All => wake_all = true,
        DurableWakeTarget::Conversations => wake_all_conversations = true,
        DurableWakeTarget::WorkflowRuns => wake_all_workflows = true,
        DurableWakeTarget::Conversation(id) => {
            conv_ids.insert(id);
        }
        DurableWakeTarget::WorkflowRun(id) => {
            run_ids.insert(id);
        }
    };

    fold(first);
    loop {
        match rx.try_recv() {
            Ok(next) => fold(next),
            Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {
                fold(DurableWakeTarget::All);
            }
            Err(
                tokio::sync::broadcast::error::TryRecvError::Empty
                | tokio::sync::broadcast::error::TryRecvError::Closed,
            ) => break,
        }
    }

    if wake_all || (wake_all_conversations && wake_all_workflows) {
        return vec![DurableWakeTarget::All];
    }
    let mut out = Vec::new();
    if wake_all_conversations {
        out.push(DurableWakeTarget::Conversations);
    } else {
        out.extend(conv_ids.into_iter().map(DurableWakeTarget::Conversation));
    }
    if wake_all_workflows {
        out.push(DurableWakeTarget::WorkflowRuns);
    } else {
        out.extend(run_ids.into_iter().map(DurableWakeTarget::WorkflowRun));
    }
    out
}

fn matches_durable_wake_target(
    subscription: &ActiveSubscription,
    wake_target: DurableWakeTarget,
) -> bool {
    match (subscription, wake_target) {
        (ActiveSubscription::HostEvent { .. } | ActiveSubscription::PatchStream { .. }, _) => false,
        (
            ActiveSubscription::Conversation {
                conversation_id, ..
            },
            DurableWakeTarget::Conversation(target),
        ) => conversation_id.as_uuid() == target,
        (ActiveSubscription::Conversation { .. }, DurableWakeTarget::Conversations) => true,
        (
            ActiveSubscription::Conversation { .. },
            DurableWakeTarget::WorkflowRun(_) | DurableWakeTarget::WorkflowRuns,
        ) => false,
        (
            ActiveSubscription::WorkflowRun { run_id, .. },
            DurableWakeTarget::WorkflowRun(target),
        ) => *run_id == target,
        (ActiveSubscription::WorkflowRun { .. }, DurableWakeTarget::WorkflowRuns) => true,
        (
            ActiveSubscription::WorkflowRun { .. },
            DurableWakeTarget::Conversation(_) | DurableWakeTarget::Conversations,
        ) => false,
        (_, DurableWakeTarget::All) => true,
    }
}

#[allow(clippy::too_many_arguments)]
async fn reconcile_durable_subscriptions<R>(
    state: &ServerState<R>,
    principal: &Principal,
    watch_conversation_bus_topics: bool,
    subscriptions: &mut HashMap<SubscriptionId, ActiveSubscription>,
    patch_streams: &mut PatchStreamRegistry<'_>,
    topic_mux: &mut WsTopicMux,
    wake_target: DurableWakeTarget,
    writer: &WsWriterActor,
    e2ee_cipher: Option<&ring::aead::LessSafeKey>,
) -> Result<bool, WriterSendError>
where
    R: ConversationRepository + Send + Sync + 'static,
{
    let active = subscriptions
        .iter()
        .filter(|(_, subscription)| matches_durable_wake_target(subscription, wake_target))
        .map(|(id, subscription)| (*id, subscription.clone()))
        .collect::<Vec<_>>();
    let mut emitted_any = false;
    for (subscription_id, subscription) in active {
        let bootstrap = match subscription {
            ActiveSubscription::HostEvent { .. } | ActiveSubscription::PatchStream { .. } => {
                continue;
            }
            ActiveSubscription::Conversation {
                conversation_id,
                after_sequence,
            } => {
                state
                    .core
                    .attach_conversation(
                        principal,
                        subscription_id,
                        conversation_id,
                        after_sequence,
                        &DurablePollingRegistration,
                    )
                    .await
            }
            ActiveSubscription::WorkflowRun {
                run_id,
                after_sequence,
            } => {
                state
                    .core
                    .attach_workflow_run(principal, subscription_id, run_id, after_sequence)
                    .await
            }
        };
        let Ok(bootstrap) = bootstrap else {
            continue;
        };
        let high_water_mark = bootstrap.high_water_mark;
        let mut cursor = subscription.after_sequence();
        let mut detached = false;
        for event in live_events(bootstrap) {
            emitted_any = true;
            let next_seq = event.sequence;
            match writer.send_message(
                SubscriptionServerMessage::Event {
                    subscription_id,
                    event,
                },
                e2ee_cipher,
                EventLane::LiveDelta,
            ) {
                Ok(()) => {
                    cursor = cursor.max(next_seq);
                }
                Err(WriterSendError::BackpressureEvicted) => {
                    tracing::warn!(
                        %subscription_id,
                        "detaching lagging durable websocket subscription after outbound queue saturation"
                    );
                    detach_backpressured_subscription(
                        subscription_id,
                        "durable subscription outbound queue saturated; reconnect to resync"
                            .to_string(),
                        watch_conversation_bus_topics,
                        subscriptions,
                        patch_streams,
                        topic_mux,
                        writer,
                        e2ee_cipher,
                    )?;
                    detached = true;
                    break;
                }
                Err(err) => return Err(err),
            }
        }
        if !detached && let Some(active) = subscriptions.get_mut(&subscription_id) {
            active.advance(cursor.max(high_water_mark));
        }
    }
    Ok(emitted_any)
}

#[allow(clippy::too_many_arguments)]
async fn handle_client_message<R>(
    state: &ServerState<R>,
    principal: &Principal,
    message: SubscriptionClientMessage,
    watch_conversation_bus_topics: bool,
    subscriptions: &mut HashMap<SubscriptionId, ActiveSubscription>,
    patch_streams: &mut PatchStreamRegistry<'_>,
    topic_mux: &mut WsTopicMux,
    writer: &WsWriterActor,
    e2ee_cipher: Option<&ring::aead::LessSafeKey>,
) -> Result<(), WriterSendError>
where
    R: ConversationRepository + Send + Sync + 'static,
{
    match message {
        SubscriptionClientMessage::Attach { request } => {
            let subscription_id = request.subscription_id;
            if let Some(previous) = subscriptions.remove(&subscription_id) {
                for topic in topics_for_subscription(&previous, watch_conversation_bus_topics) {
                    topic_mux.release(&topic);
                }
            }
            patch_streams.release(&subscription_id);
            let attached = attach_resource(
                state,
                principal,
                request,
                watch_conversation_bus_topics,
                subscriptions,
                patch_streams,
                topic_mux,
            )
            .await;
            let (bootstrap, active) = match attached {
                Ok(attached) => attached,
                Err(error) => {
                    writer.send_message(
                        SubscriptionServerMessage::Error {
                            error,
                            subscription_id: Some(subscription_id),
                        },
                        e2ee_cipher,
                        EventLane::Control,
                    )?;
                    return Ok(());
                }
            };
            writer.send_message(
                SubscriptionServerMessage::Ready { subscription_id },
                e2ee_cipher,
                EventLane::Control,
            )?;
            let mut cursor = active.after_sequence();
            if let Some(snapshot) = bootstrap.snapshot {
                cursor = cursor.max(snapshot.through_sequence);
                writer.send_message(
                    SubscriptionServerMessage::Snapshot {
                        subscription_id,
                        snapshot,
                    },
                    e2ee_cipher,
                    EventLane::Control,
                )?;
            }
            for event in bootstrap.replay {
                cursor = cursor.max(event.sequence);
                writer.send_message(
                    SubscriptionServerMessage::Event {
                        subscription_id,
                        event,
                    },
                    e2ee_cipher,
                    EventLane::Control,
                )?;
            }
            writer.send_message(
                SubscriptionServerMessage::Live {
                    subscription_id,
                    high_water_mark: bootstrap.high_water_mark,
                },
                e2ee_cipher,
                EventLane::Control,
            )?;
            subscriptions.insert(subscription_id, {
                let mut active = active;
                active.advance(cursor.max(bootstrap.high_water_mark));
                active
            });
        }
        SubscriptionClientMessage::Detach { subscription_id } => {
            if let Some(previous) = subscriptions.remove(&subscription_id) {
                for topic in topics_for_subscription(&previous, watch_conversation_bus_topics) {
                    topic_mux.release(&topic);
                }
            }
            patch_streams.release(&subscription_id);
        }
        SubscriptionClientMessage::Ping => {
            writer.send_message(
                SubscriptionServerMessage::Pong,
                e2ee_cipher,
                EventLane::Control,
            )?;
        }
    }
    Ok(())
}

async fn attach_resource<R>(
    state: &ServerState<R>,
    principal: &Principal,
    request: remote_protocol::SubscriptionRequest,
    watch_conversation_bus_topics: bool,
    subscriptions: &mut HashMap<SubscriptionId, ActiveSubscription>,
    patch_streams: &mut PatchStreamRegistry<'_>,
    topic_mux: &mut WsTopicMux,
) -> Result<(SubscriptionBootstrap, ActiveSubscription), ErrorEnvelope>
where
    R: ConversationRepository + Send + Sync + 'static,
{
    match request.resource {
        SubscriptionResource::Conversation {
            conversation_id,
            after_sequence,
        } => {
            let conv_topic = format!("conversation-events:{}", conversation_id.as_uuid());
            if watch_conversation_bus_topics {
                topic_mux.retain(&state.events, &conv_topic);
                topic_mux.retain(&state.events, "conversation-events");
            }
            let bootstrap = match state
                .core
                .attach_conversation(
                    principal,
                    request.subscription_id,
                    conversation_id,
                    after_sequence,
                    &DurablePollingRegistration,
                )
                .await
            {
                Ok(bootstrap) => bootstrap,
                Err(error) => {
                    if watch_conversation_bus_topics {
                        topic_mux.release(&conv_topic);
                        topic_mux.release("conversation-events");
                    }
                    return Err(error.into_envelope());
                }
            };
            Ok((
                bootstrap,
                ActiveSubscription::Conversation {
                    conversation_id,
                    after_sequence,
                },
            ))
        }
        SubscriptionResource::WorkflowRun {
            run_id,
            after_sequence,
        } => {
            let bootstrap = state
                .core
                .attach_workflow_run(principal, request.subscription_id, run_id, after_sequence)
                .await
                .map_err(application::ApplicationError::into_envelope)?;
            Ok((
                bootstrap,
                ActiveSubscription::WorkflowRun {
                    run_id,
                    after_sequence,
                },
            ))
        }
        SubscriptionResource::HostEvent {
            channel,
            after_sequence,
        } => {
            authorize_host_channel(principal, &channel)?;
            topic_mux.retain(&state.events, &channel);
            let bootstrap = match state.events.attach_bootstrap(
                request.subscription_id,
                &channel,
                after_sequence,
            ) {
                Ok(bootstrap) => bootstrap,
                Err(message) => {
                    topic_mux.release(&channel);
                    return Err(ErrorEnvelope::new(
                        ErrorCode::BadRequest,
                        message,
                        false,
                        OperationId::new(),
                    ));
                }
            };
            let after_sequence = bootstrap.high_water_mark;
            Ok((
                bootstrap,
                ActiveSubscription::HostEvent {
                    channel,
                    after_sequence,
                    exact: false,
                },
            ))
        }
        SubscriptionResource::PatchStream { stream, args } => {
            let command = crate::patch_stream_subscribe_command(&stream).ok_or_else(|| {
                ErrorEnvelope::new(
                    ErrorCode::BadRequest,
                    format!("unknown patch stream `{stream}`"),
                    false,
                    OperationId::new(),
                )
            })?;
            let channel = crate::patch_stream_channel(&stream, &args).map_err(|message| {
                ErrorEnvelope::new(ErrorCode::BadRequest, message, false, OperationId::new())
            })?;
            authorize_host_channel(principal, &channel)?;
            topic_mux.retain(&state.events, &channel);
            let bootstrap =
                match state
                    .events
                    .attach_bootstrap(request.subscription_id, &channel, 0)
                {
                    Ok(bootstrap) => bootstrap,
                    Err(message) => {
                        topic_mux.release(&channel);
                        return Err(ErrorEnvelope::new(
                            ErrorCode::BadRequest,
                            message,
                            false,
                            OperationId::new(),
                        ));
                    }
                };
            let after_sequence = bootstrap.high_water_mark;
            subscriptions.insert(
                request.subscription_id,
                ActiveSubscription::PatchStream {
                    channel: channel.clone(),
                    after_sequence,
                },
            );
            let task_key =
                crate::patch_stream_task_key(&stream, &args).unwrap_or_else(|_| channel.clone());
            // Track before awaiting so dropping/cancelling the socket mid-attach still
            // releases the producer task via `PatchStreamRegistry::drop`.
            patch_streams.track(request.subscription_id, task_key);
            if let Err(error) = state
                .commands
                .execute_name(principal, command, OperationId::new(), args)
                .await
            {
                patch_streams.release(&request.subscription_id);
                subscriptions.remove(&request.subscription_id);
                topic_mux.release(&channel);
                return Err(error);
            }
            Ok((
                bootstrap,
                ActiveSubscription::PatchStream {
                    channel,
                    after_sequence,
                },
            ))
        }
    }
}

fn authorize_host_channel(principal: &Principal, channel: &str) -> Result<(), ErrorEnvelope> {
    let Some(scope) = crate::HostEventBus::required_scope(channel) else {
        return Err(ErrorEnvelope::new(
            ErrorCode::NotFound,
            format!("host event channel `{channel}` is not registered"),
            false,
            OperationId::new(),
        ));
    };
    if !principal.allows(scope) {
        return Err(ErrorEnvelope::new(
            ErrorCode::Forbidden,
            format!("principal lacks {scope}"),
            false,
            OperationId::new(),
        ));
    }
    Ok(())
}

#[cfg(test)]
fn decode_ws_text(
    text: &str,
    e2ee_session: Option<&crate::e2ee::E2eeSession>,
    ws_e2ee_key: &mut Option<[u8; 32]>,
) -> Result<String, ()> {
    let mut cipher = None;
    decode_ws_text_with_cipher(text, e2ee_session, ws_e2ee_key, &mut cipher)
}

fn decode_ws_text_with_cipher(
    text: &str,
    e2ee_session: Option<&crate::e2ee::E2eeSession>,
    ws_e2ee_key: &mut Option<[u8; 32]>,
    ws_e2ee_cipher: &mut Option<Arc<ring::aead::LessSafeKey>>,
) -> Result<String, ()> {
    if let Some(session) = e2ee_session
        && let Ok(wrapper) = serde_json::from_str::<serde_json::Value>(text)
        && wrapper.get("type").and_then(|v| v.as_str()) == Some("e2ee")
    {
        let cipher_b64 = wrapper.get("d").and_then(|v| v.as_str()).ok_or(())?;
        let cipher = if let Some(existing) = ws_e2ee_cipher.as_ref() {
            Arc::clone(existing)
        } else {
            let resolved =
                crate::e2ee::cached_aead_key_for_session(&session.session_id, &session.key)
                    .map_err(|_| ())?;
            *ws_e2ee_cipher = Some(Arc::clone(&resolved));
            resolved
        };
        let plain_bytes =
            crate::e2ee::decrypt_payload_with_key(&cipher, crate::e2ee::AAD_WS, cipher_b64)
                .map_err(|_| ())?;
        let plain_str = String::from_utf8(plain_bytes).map_err(|_| ())?;
        *ws_e2ee_key = Some(session.key);
        crate::e2ee::mark_session_active_e2ee(&session.session_id);
        return Ok(plain_str);
    }

    if ws_e2ee_key.is_some() || e2ee_session.is_some_and(|session| session.active_e2ee) {
        return Err(());
    }

    Ok(text.to_string())
}

fn encode_ws_wire_text(
    text: String,
    e2ee_cipher: Option<&ring::aead::LessSafeKey>,
) -> Result<String, ()> {
    if let Some(cipher) = e2ee_cipher {
        let encrypted =
            crate::e2ee::encrypt_payload_with_key(cipher, crate::e2ee::AAD_WS, text.as_bytes())
                .map_err(|_| ())?;
        Ok(serde_json::json!({
            "type": "e2ee",
            "d": encrypted,
        })
        .to_string())
    } else {
        Ok(text)
    }
}

async fn send_frame<S>(sender: &mut S, frame: Message) -> Result<(), ()>
where
    S: futures::Sink<Message> + Unpin,
{
    match tokio::time::timeout(WS_WRITE_TIMEOUT, sender.send(frame)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(_)) | Err(_) => Err(()),
    }
}

/// Live polling reuses `attach`, which parks `after_sequence == 0` events in
/// `snapshot` and leaves `replay` empty. A brand-new conversation attaches at
/// sequence 0 before any events exist; the first turn would then be captured
/// in a snapshot the poll loop never forwarded, and the cursor would skip it.
fn live_events(bootstrap: SubscriptionBootstrap) -> Vec<RemoteEvent> {
    if !bootstrap.replay.is_empty() {
        return bootstrap.replay;
    }
    bootstrap
        .snapshot
        .as_ref()
        .and_then(|snapshot| snapshot.payload.get("events").cloned())
        .and_then(|value| serde_json::from_value(value).ok())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;
