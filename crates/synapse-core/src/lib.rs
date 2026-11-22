//! Transport-neutral domain contracts for Synapse.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

/// Stable identifier for a conversation, independent of its transport.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ConversationId(Uuid);

impl ConversationId {
    /// Creates an identifier from a transport's stable conversation key.
    pub const fn from_uuid(value: Uuid) -> Self {
        Self(value)
    }

    /// Returns the underlying UUID.
    pub const fn as_uuid(&self) -> Uuid {
        self.0
    }
}

/// A user request normalized by an inbound transport.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentRequest {
    pub conversation_id: ConversationId,
    pub actor_id: String,
    pub content: String,
    pub external_data_authorization: ExternalDataAuthorization,
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DataSensitivity {
    Public,
    Internal,
    #[default]
    Confidential,
    Secret,
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ExternalDataAuthorization {
    pub sensitivity: DataSensitivity,
    pub explicitly_authorized: bool,
    pub provider_terms_compatible: bool,
}

/// A response suitable for delivery by an outbound transport.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentResponse {
    pub content: String,
}

/// Errors exposed by the application service boundary.
#[derive(Debug, Error)]
pub enum CoreError {
    #[error("agent operation failed: {0}")]
    Operation(String),
}

/// Application boundary used by transports such as Discord, CLI, or web.
#[async_trait]
pub trait AgentService: Send + Sync {
    async fn respond(&self, request: AgentRequest) -> Result<AgentResponse, CoreError>;
}

/// Transport-neutral operations surfaced by the Discord adapter.
#[async_trait]
pub trait DiscordApplication: AgentService {
    async fn new_session(&self, actor_id: &str) -> Result<ConversationId, CoreError>;
    async fn models(&self) -> Result<Vec<ModelSummary>, CoreError>;
    async fn select_model(&self, actor_id: &str, model_id: &str) -> Result<(), CoreError>;
    async fn current_model(&self, _actor_id: &str) -> Result<Option<String>, CoreError> {
        Ok(None)
    }
    async fn set_reasoning(&self, _actor_id: &str, _setting: &str) -> Result<(), CoreError> {
        Err(CoreError::Operation(
            "reasoning preferences are not wired".into(),
        ))
    }
    async fn external_data_authorization(
        &self,
        _actor_id: &str,
    ) -> Result<ExternalDataAuthorization, CoreError> {
        Ok(ExternalDataAuthorization::default())
    }
    async fn status(&self) -> Result<SystemStatus, CoreError>;
    async fn usage(&self, actor_id: &str) -> Result<TokenUsage, CoreError>;
    async fn settings(&self, actor_id: &str, action: SettingsAction) -> Result<String, CoreError>;
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModelSummary {
    pub id: String,
    pub label: String,
    pub available: bool,
    pub availability_note: Option<String>,
    pub context_tokens: u32,
    pub streaming: bool,
    pub tool_calling: bool,
    pub images: bool,
    pub reasoning_choices: Vec<String>,
    pub categories: Vec<String>,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SystemStatus {
    pub ready: bool,
    pub detail: String,
}
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TokenUsage {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SettingsAction {
    Show,
    Set { key: String, value: String },
}
