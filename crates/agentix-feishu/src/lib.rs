//! Feishu long-connection and Card JSON 2.0 channel adapter.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use agentix_domain::{
    ActionStyle, ChannelAdapter, ChannelError, ChannelKind, CommandMenu, ConversationRef,
    InboundEnvelope, MessageCenter, MessageRef, OutboundView, ViewStatus, include_reply_context,
};
use async_trait::async_trait;
use larksuite_oapi_sdk_rs::card::v2::{
    Behavior, Body, Button, ButtonType, Card, CardDocument, Config, Element, Header, Markdown,
    TemplateColor, Text,
};
use larksuite_oapi_sdk_rs::channel::{
    Channel, ChannelPolicy, DmMode, NormalizedMessage, SendInput,
};
use larksuite_oapi_sdk_rs::service::im::v1::{GetMessageRespData, PatchMessageReqBody};
use larksuite_oapi_sdk_rs::{
    AccessTokenType, ApiReq, EventDispatcher, HttpMethod, LarkClient, LarkError, RequestOption,
};
use tokio::sync::{Mutex, mpsc};
use tokio_util::sync::CancellationToken;

mod card_delivery;
mod card_pages;
mod card_sections;
const ATTACHED_COMMAND_MARKER: &str = "✌️ ";
const INVALID_TENANT_ACCESS_TOKEN: i64 = 99_991_663;
const TENANT_ACCESS_TOKEN_CACHE_KEY_PREFIX: &str = "tenant_access_token:app_secret:";

#[derive(Debug, Clone)]
pub struct FeishuPolicy {
    owner_open_ids: Arc<RwLock<HashSet<String>>>,
}

impl FeishuPolicy {
    #[must_use]
    pub fn new<I, S>(owner_open_ids: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            owner_open_ids: Arc::new(RwLock::new(
                owner_open_ids.into_iter().map(Into::into).collect(),
            )),
        }
    }

    #[must_use]
    pub fn accept(&self, sender_open_id: &str, private_chat: bool, mentioned_bot: bool) -> bool {
        self.contains_owner(sender_open_id) && (private_chat || mentioned_bot)
    }

    fn contains_owner(&self, sender_open_id: &str) -> bool {
        self.owner_open_ids
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(sender_open_id)
    }

    fn add_owner(&self, sender_open_id: String) {
        self.owner_open_ids
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(sender_open_id);
    }

    fn channel_policy() -> ChannelPolicy {
        // The SDK policy is fixed for the lifetime of its websocket. Authorization
        // stays in handle_message/card callbacks, which read the live owner set.
        ChannelPolicy::default()
            .allow_message_type("text")
            .require_mention(false)
            .dm_mode(DmMode::Open)
    }
}

pub use agentix_domain::OwnerClaimer as FeishuOwnerClaimer;

#[derive(Clone)]
struct OwnerClaim {
    claimer: Arc<dyn FeishuOwnerClaimer>,
    completed: Arc<Mutex<bool>>,
}

impl OwnerClaim {
    async fn claim(&self, code: &str, owner_open_id: &str) -> Option<Result<bool, String>> {
        let mut completed = self.completed.lock().await;
        if *completed {
            return None;
        }
        let result = self.claimer.claim(code, owner_open_id).await;
        if matches!(result, Ok(true)) {
            *completed = true;
        }
        Some(result)
    }
}

type CommandMenuState = Arc<Mutex<Option<MessageRef>>>;

#[derive(Clone)]
pub struct FeishuAdapter {
    client: LarkClient,
    topics: Arc<Mutex<HashSet<ConversationRef>>>,
    flat_chats: Arc<RwLock<HashSet<ConversationRef>>>,
    policy: FeishuPolicy,
    owner_claim: Option<OwnerClaim>,
    views: Arc<Mutex<HashMap<MessageRef, Arc<Mutex<card_delivery::CardGroup>>>>>,
    command_menu_messages: Arc<Mutex<HashMap<ConversationRef, CommandMenuState>>>,
    messages: MessageCenter,
    cooldown: Arc<Mutex<Option<tokio::time::Instant>>>,
    token_generation: Arc<Mutex<u64>>,
}

impl FeishuAdapter {
    pub fn new<I, S>(
        app_id: impl Into<String>,
        app_secret: impl Into<String>,
        owners: I,
    ) -> Result<Self, ChannelError>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let client = LarkClient::builder(app_id.into(), app_secret.into())
            .max_retries(1)
            .build()
            .map_err(|error| ChannelError::InvalidPayload(error.to_string()))?;
        Ok(Self::with_client(client, owners))
    }

    #[must_use]
    pub fn with_client<I, S>(client: LarkClient, owners: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            client,
            topics: Arc::default(),
            flat_chats: Arc::default(),
            policy: FeishuPolicy::new(owners),
            owner_claim: None,
            views: Arc::new(Mutex::new(HashMap::new())),
            command_menu_messages: Arc::new(Mutex::new(HashMap::new())),
            messages: MessageCenter::default(),
            cooldown: Arc::new(Mutex::new(None)),
            token_generation: Arc::new(Mutex::new(0)),
        }
    }

    #[must_use]
    pub fn with_owner_claimer(mut self, claimer: Arc<dyn FeishuOwnerClaimer>) -> Self {
        self.owner_claim = Some(OwnerClaim {
            claimer,
            completed: Arc::new(Mutex::new(false)),
        });
        self
    }

    async fn latest_thread_position(&self, topic: &ConversationRef, thread: &str) -> Option<u64> {
        // The SDK's typed message model omits the position and AppLink fields.
        let mut request = ApiReq::new(HttpMethod::GET, "/open-apis/im/v1/messages");
        request.supported_access_token_types = vec![AccessTokenType::Tenant];
        request.query_params.set("container_id_type", "thread");
        request.query_params.set("container_id", thread);
        request.query_params.set("sort_type", "ByCreateTimeDesc");
        request.query_params.set("page_size", "1");
        let option = RequestOption::default();
        let (_, response) = with_tenant_token_refresh(self, Some(topic), || {
            self.client
                .raw_request_typed::<serde_json::Value>(&request, &option)
        })
        .await
        .inspect_err(|error| tracing::debug!(%error, "Feishu thread history unavailable"))
        .ok()?;
        let data = response.data?;
        let latest = data.pointer("/items/0")?;
        let position = &latest["thread_message_position"];
        position
            .as_u64()
            .or_else(|| position.as_str()?.parse().ok())
            .or_else(|| {
                let link = url::Url::parse(latest["message_app_link"].as_str()?).ok()?;
                link.query_pairs()
                    .find(|(key, _)| key == "thread_position")?
                    .1
                    .parse()
                    .ok()
            })
    }
}

#[async_trait]
impl ChannelAdapter for FeishuAdapter {
    fn supports_session_topics(&self, chat: &ConversationRef) -> bool {
        let parent = chat.topic_parts().map(|(parent, _)| parent);
        !self
            .flat_chats
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(parent.as_ref().unwrap_or(chat))
    }
    fn register_flat_chat(&self, parent: &ConversationRef) {
        self.flat_chats
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(parent.clone());
    }

    async fn topic_link(&self, topic: &ConversationRef) -> Result<Option<String>, ChannelError> {
        let Some((parent, root)) = topic.topic_parts() else {
            return Ok(None);
        };
        let option = RequestOption::default();
        let result = with_tenant_token_refresh(self, Some(topic), || async {
            self.client.im().message.get(root, None, &option).await
        })
        .await
        .map_err(|e| delivery_error(&e))?;
        let thread = result
            .data
            .and_then(|d| d.items)
            .and_then(|items| items.into_iter().find_map(|message| message.thread_id))
            .filter(|id| !id.is_empty());
        let position = match thread.as_deref() {
            Some(id) => self.latest_thread_position(topic, id).await,
            None => None,
        };
        // A thread that has no replies yet can still be opened at its root.
        let thread = thread.as_deref().unwrap_or(root);
        let api_base = self.client.config().base_url();
        let host = if url::Url::parse(api_base)
            .is_ok_and(|api| api.host_str() == Some("open.larksuite.com"))
        {
            "applink.larksuite.com"
        } else {
            "applink.feishu.cn"
        };
        let mut link = url::Url::parse(&format!("https://{host}/client/thread/open"))
            .expect("valid AppLink base");
        // Keep both key variants so desktop and mobile clients can resolve the topic.
        link.query_pairs_mut()
            .append_pair("openthreadid", thread)
            .append_pair("openchatid", &parent.conversation_id)
            .append_pair("open_thread_id", thread)
            .append_pair("open_chat_id", &parent.conversation_id)
            .append_pair(
                "thread_position",
                &position.map_or_else(|| "-1".into(), |p| p.to_string()),
            );
        Ok(Some(link.into()))
    }
    async fn existing_topic_root(
        &self,
        parent: &ConversationRef,
        root: &str,
    ) -> Result<Option<OutboundView>, ChannelError> {
        let option = RequestOption::default();
        // The default GET can replace a Card JSON 2.0 body with an upgrade prompt.
        // The typed SDK endpoint cannot request the original card.
        let mut request = ApiReq::new(HttpMethod::GET, "/open-apis/im/v1/messages/:message_id");
        request.path_params.set("message_id", root);
        request
            .query_params
            .set("card_msg_content_type", "user_card_content");
        request.supported_access_token_types = vec![AccessTokenType::Tenant];
        let (_, response) = with_tenant_token_refresh(self, Some(parent), || {
            self.client
                .raw_request_typed::<GetMessageRespData>(&request, &option)
        })
        .await
        .map_err(|error| delivery_error(&error))?;
        let messages = response
            .data
            .and_then(|data| data.items)
            .unwrap_or_default();
        Ok(messages
            .into_iter()
            .filter(|message| {
                message.message_id.as_deref() == Some(root)
                    && message.chat_id.as_deref() == Some(parent.conversation_id.as_str())
                    && message.msg_type.as_deref() == Some("interactive")
                    && message
                        .sender
                        .as_ref()
                        .and_then(|sender| sender.id.as_deref())
                        == Some(self.client.config().app_id())
            })
            .find_map(|message| {
                card_sections::session_topic_root(message.body?.content.as_deref()?)
            }))
    }

    async fn recover_topic_root(
        &self,
        parent: &ConversationRef,
        receipt: &str,
    ) -> Result<Option<String>, ChannelError> {
        let option = RequestOption::default();
        let page = with_tenant_token_refresh(self, Some(parent), || async {
            self.client
                .im()
                .message
                .list(
                    "chat",
                    &parent.conversation_id,
                    None,
                    None,
                    Some("ByCreateTimeDesc"),
                    Some(50),
                    None,
                    &option,
                )
                .await
        })
        .await
        .map_err(|e| delivery_error(&e))?;
        if !page.success() {
            return Err(ChannelError::Rejected(page.code_error.to_string()));
        }
        Ok(page
            .data
            .and_then(|p| p.items)
            .into_iter()
            .flatten()
            .find(|m| {
                m.sender.as_ref().and_then(|s| s.id.as_deref())
                    == Some(self.client.config().app_id())
                    && m.body
                        .as_ref()
                        .and_then(|b| b.content.as_deref())
                        .is_some_and(|c| c.contains(receipt))
            })
            .and_then(|m| m.message_id))
    }
    async fn register_session_topic(&self, topic: &ConversationRef) {
        self.topics.lock().await.insert(topic.clone());
    }
    async fn prepare_connection(&self) -> Result<(), ChannelError> {
        agentix_metrics::global()
            .track(agentix_metrics::Operation::FeishuApi, async {
                let request = larksuite_oapi_sdk_rs::token::SelfBuiltTenantTokenReq {
                    app_id: self.client.config().app_id().to_owned(),
                    app_secret: self.client.config().app_secret().to_owned(),
                };
                let (http, response) = self
                    .client
                    .get_tenant_access_token_by_self_built_app(&request)
                    .await
                    .map_err(|error| ChannelError::Transport(error.to_string()))?;
                if http.status_code != 200
                    || !response.success()
                    || response.tenant_access_token.is_empty()
                {
                    return Err(ChannelError::Rejected(format!(
                        "Feishu credential validation failed (code {})",
                        response.code
                    )));
                }
                Ok(())
            })
            .await
    }

    async fn replace_owners(&self, owners: &[String]) {
        *self
            .policy
            .owner_open_ids
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = owners.iter().cloned().collect();
    }

    async fn accepts_lifecycle_recipient(&self, owner_id: &str) -> bool {
        self.policy.contains_owner(owner_id)
    }

    async fn is_direct_chat(
        &self,
        conversation: &ConversationRef,
        owner_id: Option<&str>,
    ) -> Result<bool, ChannelError> {
        let chat = &conversation.conversation_id;
        let valid_chat = conversation.channel == ChannelKind::Feishu
            && chat.strip_prefix("oc_").is_some_and(|id| {
                !id.is_empty()
                    && id
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
            });
        if !valid_chat || !owner_id.is_some_and(|owner| self.policy.contains_owner(owner)) {
            return Ok(false);
        }
        let option = RequestOption::default();
        let result = with_tenant_token_refresh(self, Some(conversation), || async {
            self.client.im().chat.get(chat, None, &option).await
        })
        .await
        .map_err(|error| delivery_error(&error))?;
        Ok(result.data.and_then(|chat| chat.chat_mode).as_deref() == Some("p2p"))
    }

    async fn identity(&self) -> Result<Option<String>, ChannelError> {
        // App secrets can rotate without changing the bot's application identity.
        Ok(Some(self.client.config().app_id().to_owned()))
    }

    fn kind(&self) -> ChannelKind {
        ChannelKind::Feishu
    }

    async fn run(
        &self,
        inbound: mpsc::Sender<InboundEnvelope>,
        shutdown: CancellationToken,
    ) -> Result<(), ChannelError> {
        let message_inbound = inbound.clone();
        let message_adapter = self.clone();
        let action_inbound = inbound;
        let action_policy = self.policy.clone();
        let action_messages = self.messages.clone();
        let channel = Channel::builder(&self.client, EventDispatcher::new("", ""))
            .policy(FeishuPolicy::channel_policy())
            .on_message(move |message| {
                let inbound = message_inbound.clone();
                let adapter = message_adapter.clone();
                async move {
                    handle_message(message, inbound, &adapter).await;
                    Ok(())
                }
            })
            .on_card_action(move |action| {
                let inbound = action_inbound.clone();
                let policy = action_policy.clone();
                let messages = action_messages.clone();
                async move {
                    let Some(owner_id) = action.operator_open_id else {
                        return Ok(());
                    };
                    let Some(chat_id) = action.open_chat_id else {
                        return Ok(());
                    };
                    let token = action
                        .action_value
                        .get("token")
                        .and_then(|value| value.as_str())
                        .map(str::to_owned);
                    let command = action
                        .action_value
                        .get("command")
                        .and_then(|value| value.as_str())
                        .filter(|command| command.starts_with('/'))
                        .map(str::to_owned);
                    // Previously sent command menus may still contain a stop button.
                    if command.as_deref() == Some("/stop") || (token.is_none() && command.is_none())
                    {
                        return Ok(());
                    }
                    if !policy.contains_owner(&owner_id) {
                        return Ok(());
                    }
                    let event_value = token.as_deref().or(command.as_deref()).unwrap();
                    let event_id = format!(
                        "card:{}:{}",
                        action.open_message_id.as_deref().unwrap_or("unknown"),
                        event_value
                    );
                    let parent = ConversationRef::new(ChannelKind::Feishu, chat_id);
                    let conversation = action
                        .action_value
                        .get("topic_root")
                        .and_then(|v| v.as_str())
                        .map_or_else(|| parent.clone(), |root| parent.with_topic_root(root));
                    let envelope = if let Some(command) = command {
                        InboundEnvelope::text(event_id, conversation, owner_id, command)
                    } else if let Some(message_id) = action.open_message_id {
                        InboundEnvelope::action_from_message(
                            event_id,
                            conversation.clone(),
                            owner_id,
                            token.unwrap(),
                            MessageRef::new(conversation, message_id),
                        )
                    } else {
                        InboundEnvelope::action(event_id, conversation, owner_id, token.unwrap())
                    };
                    if messages.inbound(&inbound, envelope).await.is_err() {
                        tracing::warn!("Feishu inbound queue is closed");
                    }
                    Ok(())
                }
            })
            .auto_reconnect(true)
            .build();

        tokio::select! {
            result = channel.start() => result.map_err(|error| ChannelError::Transport(error.to_string())),
            () = shutdown.cancelled() => Ok(()),
        }
    }

    async fn send(
        &self,
        conversation: &ConversationRef,
        view: &OutboundView,
    ) -> Result<MessageRef, ChannelError> {
        let guard = agentix_metrics::global().start(agentix_metrics::Operation::FeishuSend);
        let result = self.send_cards(conversation, view).await;
        guard.result(&result);
        result
    }

    async fn update(
        &self,
        conversation: &ConversationRef,
        message: &MessageRef,
        view: &OutboundView,
    ) -> Result<(), ChannelError> {
        let guard = agentix_metrics::global().start(agentix_metrics::Operation::FeishuUpdate);
        let result = self.update_cards(conversation, message, view).await;
        guard.result(&result);
        result
    }

    async fn disable_actions(&self, message: &MessageRef) -> Result<(), ChannelError> {
        self.disable_card_actions(message).await
    }

    async fn set_command_menu(
        &self,
        conversation: &ConversationRef,
        menu: &CommandMenu,
    ) -> Result<(), ChannelError> {
        ensure_feishu(conversation)?;
        let card = render_command_menu(menu)?;
        let scoped = card_delivery::scoped_card(
            &card_sections::wire_json(&card)?,
            conversation.topic_parts().map(|(_, root)| root),
        )?;
        let state = {
            let mut messages = self.command_menu_messages.lock().await;
            messages
                .entry(conversation.clone())
                .or_insert_with(|| Arc::new(Mutex::new(None)))
                .clone()
        };
        let mut stored = state.lock().await;
        if let Some(message) = stored.as_ref() {
            let option = RequestOption::default();
            let patch = PatchMessageReqBody {
                content: Some(scoped),
            };
            with_tenant_token_refresh(self, Some(conversation), || async {
                self.client
                    .im()
                    .message
                    .patch(&message.message_id, &patch, &option)
                    .await
            })
            .await
            .map_err(|error| ChannelError::Transport(error.to_string()))?;
            return Ok(());
        }
        let card_json = scoped;
        let input = SendInput {
            chat_id: conversation
                .topic_parts()
                .is_none()
                .then(|| conversation.conversation_id.clone()),
            card: Some(card_json),
            ..SendInput::default()
        };
        let option = RequestOption::default();
        let result = with_tenant_token_refresh(self, Some(conversation), || async {
            let api = self.client.channel_messaging();
            if let Some((_, root)) = conversation.topic_parts() {
                api.reply_in_thread(root, &input, &option).await
            } else {
                api.send(&input, &option).await
            }
        })
        .await
        .map_err(|error| ChannelError::Transport(error.to_string()))?;
        *stored = Some(MessageRef::new(conversation.clone(), result.message_id));
        Ok(())
    }
}

async fn handle_message(
    message: NormalizedMessage,
    inbound: mpsc::Sender<InboundEnvelope>,
    adapter: &FeishuAdapter,
) {
    let owner_id = message
        .sender
        .user_id
        .as_ref()
        .and_then(|user| user.open_id())
        .unwrap_or_default()
        .to_owned();
    let private_chat = message.chat_type == "p2p";
    let text = strip_bot_mentions(
        &message.text.unwrap_or_default(),
        message
            .mentions
            .iter()
            .filter(|mention| mention.is_bot)
            .map(|mention| mention.key.as_str()),
    );
    if let Some(code) = parse_claim_command(&text) {
        handle_owner_claim(adapter, &message.chat_id, &owner_id, code, private_chat).await;
        return;
    }
    let parent = ConversationRef::new(ChannelKind::Feishu, message.chat_id.clone());
    let topic = parent.with_topic_root(&message.root_id);
    let in_topic = adapter.supports_session_topics(&parent)
        && !message.thread_id.is_empty()
        && !message.root_id.is_empty()
        && adapter.topics.lock().await.contains(&topic);
    if !adapter
        .policy
        .accept(&owner_id, private_chat, message.mentioned_bot || in_topic)
    {
        return;
    }
    let conversation = if in_topic { topic } else { parent };
    let text = if in_topic || message.parent_id.is_empty() || text.trim_start().starts_with('/') {
        text
    } else {
        match fetch_message_text(adapter, &conversation, &message.parent_id).await {
            Ok(quoted) => include_reply_context(&text, quoted.as_deref()),
            Err(error) => {
                tracing::debug!(
                    %error,
                    parent_message_id = %message.parent_id,
                    "failed to fetch replied-to Feishu message"
                );
                text
            }
        }
    };
    if !text.is_empty()
        && adapter
            .messages
            .inbound(
                &inbound,
                InboundEnvelope::text(message.message_id, conversation, owner_id, text)
                    .with_direct_chat(private_chat),
            )
            .await
            .is_err()
    {
        tracing::warn!("Feishu inbound queue is closed");
    }
}

async fn fetch_message_text(
    adapter: &FeishuAdapter,
    conversation: &ConversationRef,
    message_id: &str,
) -> Result<Option<String>, String> {
    let option = RequestOption::default();
    let response = with_tenant_token_refresh(adapter, Some(conversation), || async {
        adapter
            .client
            .im()
            .message
            .get(message_id, Some("open_id"), &option)
            .await
    })
    .await
    .map_err(|error| error.to_string())?;
    if !response.success() {
        return Err(response.code_error.to_string());
    }
    let message = response
        .data
        .and_then(|data| data.items)
        .and_then(|items| items.into_iter().next());
    Ok(message.and_then(|message| {
        let message_type = message.msg_type.unwrap_or_default();
        let content = message.body.and_then(|body| body.content)?;
        extract_message_text(&message_type, &content)
    }))
}

fn extract_message_text(message_type: &str, content: &str) -> Option<String> {
    let value = serde_json::from_str::<serde_json::Value>(content).ok()?;
    if message_type == "text" {
        return value
            .get("text")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
    }
    let mut parts = Vec::new();
    collect_visible_text(&value, &mut parts);
    (!parts.is_empty()).then(|| parts.join("\n"))
}

fn collect_visible_text(value: &serde_json::Value, parts: &mut Vec<String>) {
    match value {
        serde_json::Value::Array(values) => {
            for value in values {
                collect_visible_text(value, parts);
            }
        }
        serde_json::Value::Object(object) => {
            if object
                .get("tag")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|tag| matches!(tag, "button" | "select_static" | "overflow"))
            {
                return;
            }
            for key in ["title", "text", "content"] {
                if let Some(text) = object.get(key).and_then(serde_json::Value::as_str)
                    && !text.trim().is_empty()
                {
                    parts.push(text.trim().to_owned());
                }
            }
            for (key, value) in object {
                if !matches!(key.as_str(), "title" | "text" | "content") {
                    collect_visible_text(value, parts);
                }
            }
        }
        _ => {}
    }
}

async fn handle_owner_claim(
    adapter: &FeishuAdapter,
    chat_id: &str,
    owner_open_id: &str,
    code: &str,
    private_chat: bool,
) {
    if !private_chat {
        return;
    }
    let Some(claim) = adapter.owner_claim.as_ref() else {
        return;
    };
    let Some(result) = claim.claim(code, owner_open_id).await else {
        return;
    };
    match result {
        Ok(true) => {
            adapter.policy.add_owner(owner_open_id.to_owned());
            send_claim_response(
                adapter,
                chat_id,
                "Owner claimed. This Feishu account can now use Agentix.",
            )
            .await;
        }
        Ok(false) => {
            send_claim_response(
                adapter,
                chat_id,
                "The claim code is invalid or expired. Generate a new code in the local Agentix terminal.",
            )
            .await;
        }
        Err(error) => {
            tracing::error!(%error, "failed to persist claimed Feishu owner");
            send_claim_response(
                adapter,
                chat_id,
                "Owner claim failed. Check the Agentix server logs and try again.",
            )
            .await;
        }
    }
}

fn parse_claim_command(input: &str) -> Option<&str> {
    let mut words = input.split_whitespace();
    if words.next() != Some("/claim") {
        return None;
    }
    let code = words.next()?;
    words.next().is_none().then_some(code)
}

async fn send_claim_response(adapter: &FeishuAdapter, chat_id: &str, text: &str) {
    let conversation = ConversationRef::new(ChannelKind::Feishu, chat_id);
    let input = SendInput {
        chat_id: Some(chat_id.to_owned()),
        text: Some(text.to_owned()),
        ..SendInput::default()
    };
    let option = RequestOption::default();
    if let Err(error) = with_tenant_token_refresh(adapter, Some(&conversation), || async {
        adapter
            .client
            .channel_messaging()
            .send(&input, &option)
            .await
    })
    .await
    {
        tracing::warn!(%error, "failed to send Feishu owner claim response");
    }
}

async fn with_tenant_token_refresh<T, F, Fut>(
    adapter: &FeishuAdapter,
    conversation: Option<&ConversationRef>,
    operation: F,
) -> Result<T, LarkError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, LarkError>>,
{
    adapter
        .messages
        .outbound(conversation, retry_tenant_token(adapter, operation))
        .await
}

// The caller owns the conversation FIFO for the entire logical operation.
async fn retry_tenant_token<T, F, Fut>(
    adapter: &FeishuAdapter,
    operation: F,
) -> Result<T, LarkError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, LarkError>>,
{
    let guard = agentix_metrics::global().start(agentix_metrics::Operation::FeishuApi);
    let result = request_with_retries(adapter, operation).await;
    guard.result(&result);
    result
}

async fn request_with_retries<T, F, Fut>(
    adapter: &FeishuAdapter,
    mut operation: F,
) -> Result<T, LarkError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, LarkError>>,
{
    let mut retry_delay = Duration::from_secs(1);
    let mut token_refreshed = false;
    loop {
        agentix_domain::DeliveryAttempt::waiting();
        loop {
            let deadline = *adapter.cooldown.lock().await;
            if let Some(deadline) =
                deadline.filter(|deadline| *deadline > tokio::time::Instant::now())
            {
                tokio::time::sleep_until(deadline).await;
            } else {
                break;
            }
        }
        let attempted_generation = *adapter.token_generation.lock().await;
        agentix_domain::DeliveryAttempt::dispatched().await;
        match operation().await {
            Err(LarkError::RateLimited(error)) => {
                agentix_metrics::global().event(agentix_metrics::Event::FeishuRetry, 1);
                agentix_domain::DeliveryAttempt::waiting();
                // SDK 0.3.11 drops Retry-After, so use capped backoff.
                // Keep the deadline shared even if this head is cancelled.
                let mut cooldown = adapter.cooldown.lock().await;
                let deadline = tokio::time::Instant::now() + retry_delay;
                *cooldown = Some(cooldown.map_or(deadline, |current| current.max(deadline)));
                tracing::warn!(
                    %error,
                    retry_after_seconds = retry_delay.as_secs(),
                    "Feishu rate limit reached; pausing the outbound queue head"
                );
                retry_delay = (retry_delay * 2).min(Duration::from_mins(1));
            }
            Err(error) if !token_refreshed && is_invalid_tenant_access_token(&error) => {
                agentix_domain::DeliveryAttempt::waiting();
                token_refreshed = true;
                tracing::debug!(
                    app_id = adapter.client.config().app_id(),
                    "refreshing an invalid Feishu tenant access token"
                );
                // Late failures for the previous token must not discard a
                // token another conversation has already refreshed.
                let mut generation = adapter.token_generation.lock().await;
                if *generation == attempted_generation {
                    invalidate_tenant_access_token(&adapter.client).await?;
                    *generation = generation.saturating_add(1);
                }
            }
            result => return result,
        }
    }
}

fn is_invalid_tenant_access_token(error: &LarkError) -> bool {
    matches!(error, LarkError::Api(error) if error.code == INVALID_TENANT_ACCESS_TOKEN)
}

async fn invalidate_tenant_access_token(client: &LarkClient) -> Result<(), LarkError> {
    let key = format!(
        "{TENANT_ACCESS_TOKEN_CACHE_KEY_PREFIX}{}-",
        client.config().app_id()
    );
    client
        .config()
        .token_cache()
        .set(&key, "", Duration::ZERO)
        .await
}

pub fn render_card(view: &OutboundView) -> Result<CardDocument, ChannelError> {
    let mut cards = render_cards(view)?;
    if cards.len() != 1 {
        return Err(ChannelError::InvalidPayload(
            "Feishu view requires multiple cards; use render_cards".into(),
        ));
    }
    Ok(cards.remove(0))
}

/// Render every capacity-bounded card without truncating the view.
pub fn render_cards(view: &OutboundView) -> Result<Vec<CardDocument>, ChannelError> {
    card_pages::paginate(view)?
        .into_iter()
        .map(|page| render_card_with_action_state(&page.view, false))
        .collect()
}

pub fn render_command_menu(menu: &CommandMenu) -> Result<CardDocument, ChannelError> {
    let attached = menu.commands.iter().any(|command| command.contextual);
    let header = Header::new(Text::plain("Agentix commands")).template(TemplateColor::Default);
    let mut body = Body::new().element(Element::Markdown(Markdown::new(if attached {
        "✌️ Attached session commands are available."
    } else {
        "Select a command."
    })));
    for command in menu
        .commands
        .iter()
        .filter(|command| command.name != "stop")
    {
        let marker = if command.contextual {
            ATTACHED_COMMAND_MARKER
        } else {
            ""
        };
        let button = Button::new(Text::plain(format!("{marker}/{}", command.name)))
            .button_type(ButtonType::Default)
            .behavior(Behavior::callback(
                serde_json::json!({"command": format!("/{}", command.name)}),
            ));
        body = body.element(Element::Button(button));
    }
    CardDocument::new(
        Card::new()
            .config(Config::new().update_multi())
            .header(header)
            .body(body),
    )
    .map_err(|error| ChannelError::InvalidPayload(error.to_string()))
}

fn render_card_with_disabled_actions(view: &OutboundView) -> Result<CardDocument, ChannelError> {
    render_card_with_action_state(view, true)
}

fn render_card_with_action_state(
    view: &OutboundView,
    actions_disabled: bool,
) -> Result<CardDocument, ChannelError> {
    let mut header = Header::new(Text::plain(&view.title)).template(template_color(view.status));
    if let Some(subtitle) = &view.subtitle {
        header = header.subtitle(Text::plain(subtitle));
    }
    let body = card_sections::view_body(view, actions_disabled);
    CardDocument::new(
        Card::new()
            .config(Config::new().update_multi())
            .header(header)
            .body(body),
    )
    .map_err(|error| ChannelError::InvalidPayload(error.to_string()))
}

fn render_action(action: &agentix_domain::ActionButton, actions_disabled: bool) -> Element {
    let button_type = match action.style {
        ActionStyle::Primary => ButtonType::Primary,
        ActionStyle::Default => ButtonType::Default,
        ActionStyle::Danger => ButtonType::Danger,
    };
    let mut button = Button::new(Text::plain(&action.label)).button_type(button_type);
    if action.disabled {
        // The SDK requires a behavior even for disabled buttons; carry no action token.
        button = button.behavior(Behavior::callback(serde_json::json!({})));
    } else if let Some(url) = &action.url {
        button = button.behavior(Behavior::open_url(url));
    } else {
        button = button.behavior(Behavior::callback(
            serde_json::json!({"token": action.token}),
        ));
    }
    button.disabled = (actions_disabled || action.disabled).then_some(true);
    Element::Button(button)
}

#[must_use]
pub fn strip_bot_mentions<I, S>(text: &str, mention_keys: I) -> String
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut text = text.to_owned();
    for key in mention_keys {
        text = text.replace(key.as_ref(), "");
    }
    text.trim().to_owned()
}

fn ensure_feishu(conversation: &ConversationRef) -> Result<(), ChannelError> {
    if conversation.channel == ChannelKind::Feishu {
        Ok(())
    } else {
        Err(ChannelError::InvalidPayload(
            "Feishu adapter received a non-Feishu conversation".into(),
        ))
    }
}

const fn template_color(status: ViewStatus) -> TemplateColor {
    match status {
        ViewStatus::Info => TemplateColor::Default,
        ViewStatus::Running => TemplateColor::Blue,
        ViewStatus::Waiting | ViewStatus::Warning => TemplateColor::Orange,
        ViewStatus::Success => TemplateColor::Green,
        ViewStatus::Error => TemplateColor::Red,
        ViewStatus::Muted => TemplateColor::Grey,
        ViewStatus::Background => TemplateColor::Purple,
    }
}

fn delivery_error(error: &LarkError) -> ChannelError {
    match error {
        LarkError::Api(_) => ChannelError::Rejected(error.to_string()),
        LarkError::IllegalParam(_) => ChannelError::InvalidPayload(error.to_string()),
        LarkError::RateLimited(_) => ChannelError::NotSent(error.to_string()),
        _ => ChannelError::Transport(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use std::future::{Future, poll_fn, ready};
    use std::pin::Pin;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::Poll;

    use super::*;

    #[tokio::test]
    async fn delivery_attempt_tracks_feishu_cooldown_as_unsent() {
        let adapter = FeishuAdapter::new("unused-app", "unused-secret", ["owner"]).unwrap();
        *adapter.cooldown.lock().await =
            Some(tokio::time::Instant::now() + Duration::from_secs(30));
        let attempt = agentix_domain::DeliveryAttempt::default();
        let mut pending = Box::pin(attempt.run(async {
            with_tenant_token_refresh(&adapter, None, || async {
                panic!("cooldown must prevent dispatch");
                #[allow(unreachable_code)]
                Ok::<(), LarkError>(())
            })
            .await
            .map_err(|error| delivery_error(&error))
        }));
        poll_fn(|cx| {
            assert!(pending.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
        assert!(attempt.not_dispatched());
        drop(pending);
        *adapter.cooldown.lock().await = None;
        let attempt = agentix_domain::DeliveryAttempt::default();
        attempt
            .run(async {
                with_tenant_token_refresh(&adapter, None, || async {
                    assert!(!attempt.not_dispatched());
                    Ok::<(), LarkError>(())
                })
                .await
                .map_err(|error| delivery_error(&error))
            })
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn cancelling_rate_limited_head_preserves_feishu_cooldown() {
        let adapter = FeishuAdapter::new("unused-app", "unused-secret", ["owner"]).unwrap();
        let attempts = AtomicUsize::new(0);
        let mut head = Box::pin(with_tenant_token_refresh(&adapter, None, || {
            attempts.fetch_add(1, Ordering::SeqCst);
            ready(Err::<(), _>(LarkError::RateLimited("mock 429".into())))
        }));
        poll_fn(|cx| {
            assert!(head.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        drop(head);
        let deadline = adapter.cooldown.lock().await.unwrap();
        let other = ConversationRef::new(ChannelKind::Feishu, "other");
        let mut next = Box::pin(with_tenant_token_refresh(&adapter, Some(&other), || {
            attempts.fetch_add(1, Ordering::SeqCst);
            ready(Ok::<_, LarkError>(42))
        }));
        poll_fn(|cx| {
            assert!(Pin::new(&mut next).poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        assert_eq!(next.await.unwrap(), 42);
        assert!(tokio::time::Instant::now() >= deadline);
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
    }
}

#[cfg(test)]
mod reload_tests {
    use super::*;
    #[tokio::test]
    async fn owner_reload_updates_existing_connection_clones() {
        let adapter = FeishuAdapter::new("app", "secret", ["1"]).unwrap();
        let receive_policy = FeishuPolicy::channel_policy();
        assert_eq!(receive_policy.dm_mode, DmMode::Open);
        assert!(
            receive_policy.sender_allowlist.is_none(),
            "static SDK allowlists must not reject newly added owners"
        );
        let live = adapter.clone();
        adapter.replace_owners(&["2".into()]).await;
        assert!(live.policy.accept("2", true, false));
        assert!(!live.policy.accept("1", true, false));
    }
}
