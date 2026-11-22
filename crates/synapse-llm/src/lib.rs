//! Provider-independent LLM contracts and NVIDIA NIM's OpenAI-compatible adapter.
use async_trait::async_trait;
use futures_util::{Stream, StreamExt};
use reqwest::{
    Client, Response, StatusCode,
    header::{AUTHORIZATION, HeaderMap, HeaderValue},
};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, path::Path, pin::Pin, sync::Arc, time::Duration};
use thiserror::Error;
use tokio::sync::RwLock;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ToolCall>>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub function: FunctionCall,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FunctionCall {
    pub name: String,
    pub arguments: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolDefinition {
    #[serde(rename = "type")]
    pub kind: String,
    pub function: ToolSpec,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: serde_json::Value,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Usage {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
}
#[derive(Clone, Debug)]
pub struct CompletionRequest {
    pub model: String,
    pub messages: Vec<Message>,
    pub temperature: Option<f32>,
    pub max_tokens: Option<u32>,
    pub tools: Vec<ToolDefinition>,
    pub reasoning: Option<ReasoningSetting>,
    pub privacy: RequestPrivacy,
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DataClassification {
    Public,
    Internal,
    #[default]
    Confidential,
    Secret,
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RequestPrivacy {
    pub classification: DataClassification,
    pub explicitly_authorized: bool,
    pub provider_terms_compatible: bool,
}
#[derive(Clone, Debug, Deserialize)]
pub struct Completion {
    pub model: String,
    pub message: Message,
    pub usage: Usage,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    Coding,
    Conversation,
    Planning,
    Review,
    Vision,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningEffort {
    Low,
    Medium,
    High,
    #[serde(rename = "xhigh")]
    XHigh,
    Max,
}
impl ReasoningEffort {
    fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::XHigh => "xhigh",
            Self::Max => "max",
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "mode", content = "effort")]
pub enum ReasoningSetting {
    Off,
    On,
    Effort(ReasoningEffort),
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "levels")]
pub enum ReasoningSupport {
    Unsupported,
    Toggle,
    Effort(Vec<ReasoningEffort>),
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningParameter {
    TopLevelEffort,
    ChatTemplateThinking,
    ChatTemplateEffort,
    None,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReasoningConfig {
    pub support: ReasoningSupport,
    pub parameter: ReasoningParameter,
    #[serde(default)]
    pub disabled_value: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelCapabilities {
    pub tool_calling: bool,
    pub streaming: bool,
    pub images: bool,
    pub reasoning: bool,
    pub context_tokens: u32,
    #[serde(default)]
    pub max_output_tokens: Option<u32>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelAvailability {
    pub programmatic: bool,
    pub reason: Option<String>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelRateLimits {
    pub requests_per_minute: Option<u32>,
    pub tokens_per_minute: Option<u64>,
    pub note: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelConfig {
    pub id: String,
    pub display_name: String,
    pub categories: Vec<Category>,
    pub reasoning: ReasoningConfig,
    pub availability: ModelAvailability,
    #[serde(default)]
    pub rate_limits: ModelRateLimits,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub authorized: bool,
    pub capabilities: ModelCapabilities,
    #[serde(default)]
    pub fallback: Vec<String>,
}
fn default_true() -> bool {
    true
}
impl ModelConfig {
    pub fn is_runnable(&self) -> bool {
        self.enabled && self.authorized && self.availability.programmatic
    }
    pub fn reasoning_setting(&self, choice: &str) -> Result<ReasoningSetting, LlmError> {
        match (&self.reasoning.support, choice) {
            (ReasoningSupport::Toggle, "on") => Ok(ReasoningSetting::On),
            (ReasoningSupport::Toggle, "off") => Ok(ReasoningSetting::Off),
            (ReasoningSupport::Effort(_), "none")
                if self.reasoning.disabled_value.as_deref() == Some("none") =>
            {
                Ok(ReasoningSetting::Off)
            }
            (ReasoningSupport::Effort(levels), value) => levels
                .iter()
                .copied()
                .find(|level| level.as_str() == value)
                .map(ReasoningSetting::Effort)
                .ok_or(LlmError::UnsupportedReasoning),
            _ => Err(LlmError::UnsupportedReasoning),
        }
    }
    pub fn summary(&self) -> synapse_core::ModelSummary {
        let reasoning_choices = match &self.reasoning.support {
            ReasoningSupport::Unsupported => Vec::new(),
            ReasoningSupport::Toggle => vec!["on".to_owned(), "off".to_owned()],
            ReasoningSupport::Effort(levels) => {
                let mut choices = levels
                    .iter()
                    .map(|level| level.as_str().to_owned())
                    .collect::<Vec<_>>();
                if self.reasoning.disabled_value.as_deref() == Some("none") {
                    choices.push("none".to_owned());
                }
                choices
            }
        };
        synapse_core::ModelSummary {
            id: self.id.clone(),
            label: self.display_name.clone(),
            available: self.is_runnable(),
            availability_note: self.availability.reason.clone().or_else(|| {
                (!self.enabled).then(|| "disabled by catalog configuration".to_owned())
            }),
            context_tokens: self.capabilities.context_tokens,
            streaming: self.capabilities.streaming,
            tool_calling: self.capabilities.tool_calling,
            images: self.capabilities.images,
            reasoning_choices,
            categories: self
                .categories
                .iter()
                .map(|category| format!("{category:?}").to_lowercase())
                .collect(),
        }
    }
}
#[derive(Debug, Error)]
pub enum CatalogError {
    #[error("model catalog is invalid")]
    Invalid,
    #[error("model catalog could not be read")]
    Io(#[from] std::io::Error),
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelCatalog {
    models: Vec<ModelConfig>,
}
#[derive(Default)]
pub struct ModelRegistry {
    models: RwLock<HashMap<String, ModelConfig>>,
}
impl ModelRegistry {
    pub async fn register(&self, config: ModelConfig) {
        self.models.write().await.insert(config.id.clone(), config);
    }
    pub async fn get(&self, id: &str) -> Option<ModelConfig> {
        self.models.read().await.get(id).cloned()
    }
    pub async fn fallback_chain(&self, id: &str) -> Vec<ModelConfig> {
        let models = self.models.read().await;
        let mut ids = vec![id.to_owned()];
        if let Some(m) = models.get(id) {
            ids.extend(m.fallback.iter().cloned())
        }
        ids.into_iter()
            .filter_map(|i| models.get(&i).filter(|m| m.is_runnable()).cloned())
            .collect()
    }
    pub async fn list(&self) -> Vec<ModelConfig> {
        let mut result = self
            .models
            .read()
            .await
            .values()
            .cloned()
            .collect::<Vec<_>>();
        result.sort_by(|a, b| a.display_name.cmp(&b.display_name));
        result
    }
    pub async fn load_json(&self, json: &str) -> Result<(), CatalogError> {
        let catalog: ModelCatalog =
            serde_json::from_str(json).map_err(|_| CatalogError::Invalid)?;
        let mut models = HashMap::new();
        for model in catalog.models {
            let reasoning_valid = match (&model.reasoning.support, &model.reasoning.parameter) {
                (ReasoningSupport::Unsupported, ReasoningParameter::None) => true,
                (ReasoningSupport::Toggle, ReasoningParameter::ChatTemplateThinking) => true,
                (
                    ReasoningSupport::Effort(levels),
                    ReasoningParameter::TopLevelEffort | ReasoningParameter::ChatTemplateEffort,
                ) => !levels.is_empty(),
                _ => false,
            };
            let disabled_value_valid =
                model
                    .reasoning
                    .disabled_value
                    .as_deref()
                    .is_none_or(|value| {
                        value == "none"
                            && matches!(model.reasoning.support, ReasoningSupport::Effort(_))
                            && !matches!(model.reasoning.parameter, ReasoningParameter::None)
                    });
            if model.id.is_empty()
                || model.display_name.is_empty()
                || model.capabilities.context_tokens == 0
                || !reasoning_valid
                || !disabled_value_valid
                || model
                    .capabilities
                    .max_output_tokens
                    .is_some_and(|max| max > model.capabilities.context_tokens)
                || models.insert(model.id.clone(), model).is_some()
            {
                return Err(CatalogError::Invalid);
            }
        }
        if models.values().any(|model| {
            model
                .fallback
                .iter()
                .any(|fallback| !models.contains_key(fallback))
        }) {
            return Err(CatalogError::Invalid);
        }
        *self.models.write().await = models;
        Ok(())
    }
    pub async fn load_file(&self, path: impl AsRef<Path>) -> Result<(), CatalogError> {
        self.load_json(&tokio::fs::read_to_string(path).await?)
            .await
    }
    pub async fn load_builtin(&self) -> Result<(), CatalogError> {
        self.load_json(include_str!("../../../config/models.nvidia.json"))
            .await
    }
    pub async fn load_configured(&self) -> Result<(), CatalogError> {
        match std::env::var_os("SYNAPSE_MODEL_CATALOG") {
            Some(path) if !path.is_empty() => self.load_file(path).await,
            _ => self.load_builtin().await,
        }
    }
    pub async fn select_auto(&self, request: &CompletionRequest) -> Result<ModelConfig, LlmError> {
        let prompt = request
            .messages
            .iter()
            .filter_map(|m| m.content.as_deref())
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        let mut intent = vec![Category::Conversation];
        if !request.tools.is_empty()
            || [
                "code",
                "implement",
                "fix",
                "bug",
                "test",
                "refactor",
                "compile",
                "repository",
                "file",
            ]
            .iter()
            .any(|v| prompt.contains(v))
        {
            intent.push(Category::Coding);
        }
        if ["plan", "architecture", "design", "steps", "strategy"]
            .iter()
            .any(|v| prompt.contains(v))
        {
            intent.push(Category::Planning);
        }
        if ["review", "audit", "inspect", "security"]
            .iter()
            .any(|v| prompt.contains(v))
        {
            intent.push(Category::Review);
        }
        let complexity = if prompt.len() > 6000 || !request.tools.is_empty() {
            2
        } else if prompt.contains(" and ") || prompt.contains("multiple") {
            1
        } else {
            0
        };
        let models = self.models.read().await;
        let mut candidates = models
            .values()
            .filter(|m| {
                m.is_runnable() && (request.tools.is_empty() || m.capabilities.tool_calling)
            })
            .collect::<Vec<_>>();
        candidates.sort_by(|a, b| a.id.cmp(&b.id));
        candidates
            .into_iter()
            .max_by_key(|m| {
                let fit = m.categories.iter().filter(|c| intent.contains(c)).count() as i32;
                let complexity_fit = if complexity == 2 && m.categories.contains(&Category::Coding)
                {
                    2
                } else if complexity == 0 && m.display_name.to_lowercase().contains("bolt") {
                    1
                } else {
                    0
                };
                fit * 10 + complexity_fit
            })
            .cloned()
            .ok_or(LlmError::ModelUnavailable)
    }
}

#[derive(Debug, Error)]
pub enum LlmError {
    #[error("provider request failed")]
    Transport,
    #[error("provider rate limit exceeded")]
    RateLimited,
    #[error("provider returned an invalid response")]
    InvalidResponse,
    #[error("model is unavailable or unauthorized")]
    ModelUnavailable,
    #[error("request timed out")]
    Timeout,
    #[error("requested reasoning mode is not supported by this model")]
    UnsupportedReasoning,
    #[error("external processing is not authorized for this request's data classification")]
    PrivacyDenied,
    #[error("provider request failed with status {0}")]
    Http(u16),
}
#[derive(Clone, Debug)]
pub struct StreamEvent {
    pub text: String,
    pub tool_calls: Vec<ToolCall>,
}
pub type CompletionStream = Pin<Box<dyn Stream<Item = Result<StreamEvent, LlmError>> + Send>>;
pub struct RoutedStream {
    pub stream: CompletionStream,
    pub requested_model: String,
    pub selected_model: String,
    pub fallback_used: bool,
}

#[async_trait]
pub trait LlmProvider: Send + Sync {
    async fn complete(&self, request: CompletionRequest) -> Result<Completion, LlmError>;
    async fn stream(&self, request: CompletionRequest) -> Result<CompletionStream, LlmError>;
    async fn complete_routed(
        &self,
        request: CompletionRequest,
    ) -> Result<RoutedCompletion, LlmError> {
        let requested_model = request.model.clone();
        let completion = self.complete(request).await?;
        Ok(RoutedCompletion {
            selected_model: completion.model.clone(),
            completion,
            requested_model,
            fallback_used: false,
        })
    }
    async fn stream_routed(&self, request: CompletionRequest) -> Result<RoutedStream, LlmError> {
        let requested_model = request.model.clone();
        let stream = self.stream(request).await?;
        Ok(RoutedStream {
            stream,
            selected_model: requested_model.clone(),
            requested_model,
            fallback_used: false,
        })
    }
}

#[derive(Clone)]
pub struct NVIDIAProvider {
    client: Client,
    endpoint: String,
    registry: Arc<ModelRegistry>,
    retries: u32,
}
impl NVIDIAProvider {
    pub fn new(
        api_key: String,
        registry: Arc<ModelRegistry>,
        timeout: Duration,
        retries: u32,
    ) -> Result<Self, LlmError> {
        Self::with_endpoint(
            api_key,
            registry,
            "https://integrate.api.nvidia.com/v1/chat/completions".into(),
            timeout,
            retries,
        )
    }
    pub fn with_endpoint(
        api_key: String,
        registry: Arc<ModelRegistry>,
        endpoint: String,
        timeout: Duration,
        retries: u32,
    ) -> Result<Self, LlmError> {
        let mut headers = HeaderMap::new();
        let value =
            HeaderValue::from_str(&format!("Bearer {api_key}")).map_err(|_| LlmError::Transport)?;
        headers.insert(AUTHORIZATION, value);
        let client = Client::builder()
            .default_headers(headers)
            .timeout(timeout)
            .build()
            .map_err(|_| LlmError::Transport)?;
        Ok(Self {
            client,
            endpoint,
            registry,
            retries,
        })
    }
    async fn validate(&self, r: &CompletionRequest) -> Result<ModelConfig, LlmError> {
        if matches!(
            r.privacy.classification,
            DataClassification::Confidential | DataClassification::Secret
        ) && !(r.privacy.explicitly_authorized && r.privacy.provider_terms_compatible)
        {
            return Err(LlmError::PrivacyDenied);
        }
        if contains_credential_material(&r.messages)
            && !(r.privacy.explicitly_authorized && r.privacy.provider_terms_compatible)
        {
            return Err(LlmError::PrivacyDenied);
        }
        let m = self
            .registry
            .get(&r.model)
            .await
            .filter(|m| m.is_runnable())
            .ok_or(LlmError::ModelUnavailable)?;
        let estimated_tokens = r
            .messages
            .iter()
            .filter_map(|message| message.content.as_ref())
            .map(|s| s.chars().count().div_ceil(4))
            .sum::<usize>();
        if estimated_tokens + r.max_tokens.unwrap_or_default() as usize
            > m.capabilities.context_tokens as usize
            || (!r.tools.is_empty() && !m.capabilities.tool_calling)
            || r.max_tokens
                .zip(m.capabilities.max_output_tokens)
                .is_some_and(|(requested, maximum)| requested > maximum)
        {
            return Err(LlmError::ModelUnavailable);
        }
        if let Some(setting) = r.reasoning {
            match (&m.reasoning.support, setting) {
                (ReasoningSupport::Toggle, ReasoningSetting::Off | ReasoningSetting::On) => {}
                (ReasoningSupport::Effort(_), ReasoningSetting::Off)
                    if m.reasoning.disabled_value.as_deref() == Some("none") => {}
                (ReasoningSupport::Effort(levels), ReasoningSetting::Effort(level))
                    if levels.contains(&level) => {}
                _ => return Err(LlmError::UnsupportedReasoning),
            }
        }
        Ok(m)
    }
    async fn post(&self, r: &CompletionRequest, stream: bool) -> Result<Response, LlmError> {
        let model = self.validate(r).await?;
        let mut body = serde_json::Map::new();
        body.insert("model".into(), serde_json::json!(r.model));
        body.insert("messages".into(), serde_json::json!(r.messages));
        body.insert("stream".into(), serde_json::json!(stream));
        if let Some(temperature) = r.temperature {
            body.insert("temperature".into(), serde_json::json!(temperature));
        }
        if let Some(max_tokens) = r.max_tokens {
            body.insert("max_tokens".into(), serde_json::json!(max_tokens));
        }
        if !r.tools.is_empty() {
            body.insert("tools".into(), serde_json::json!(r.tools));
        }
        if let Some(setting) = r.reasoning {
            match (&model.reasoning.parameter, setting) {
                (ReasoningParameter::TopLevelEffort, ReasoningSetting::Effort(level)) => {
                    body.insert("reasoning_effort".into(), serde_json::json!(level.as_str()));
                }
                (ReasoningParameter::TopLevelEffort, ReasoningSetting::Off)
                    if model.reasoning.disabled_value.as_deref() == Some("none") =>
                {
                    body.insert("reasoning_effort".into(), serde_json::json!("none"));
                }
                (ReasoningParameter::ChatTemplateEffort, ReasoningSetting::Effort(level)) => {
                    body.insert("extra_body".into(), serde_json::json!({"chat_template_kwargs":{"reasoning_effort":level.as_str()}}));
                }
                (ReasoningParameter::ChatTemplateEffort, ReasoningSetting::Off)
                    if model.reasoning.disabled_value.as_deref() == Some("none") =>
                {
                    body.insert(
                        "extra_body".into(),
                        serde_json::json!({"chat_template_kwargs":{"reasoning_effort":"none"}}),
                    );
                }
                (ReasoningParameter::ChatTemplateThinking, ReasoningSetting::Off) => {
                    body.insert(
                        "extra_body".into(),
                        serde_json::json!({"chat_template_kwargs":{"enable_thinking":false}}),
                    );
                }
                (ReasoningParameter::ChatTemplateThinking, ReasoningSetting::On) => {
                    body.insert(
                        "extra_body".into(),
                        serde_json::json!({"chat_template_kwargs":{"enable_thinking":true}}),
                    );
                }
                (ReasoningParameter::ChatTemplateThinking, ReasoningSetting::Effort(_)) => {
                    body.insert(
                        "extra_body".into(),
                        serde_json::json!({"chat_template_kwargs":{"enable_thinking":true}}),
                    );
                }
                _ => return Err(LlmError::UnsupportedReasoning),
            }
        }
        let body = serde_json::Value::Object(body);
        for attempt in 0..=self.retries {
            let result = self.client.post(&self.endpoint).json(&body).send().await;
            match result {
                Ok(response) if response.status() == StatusCode::TOO_MANY_REQUESTS => {
                    if attempt == self.retries {
                        return Err(LlmError::RateLimited);
                    }
                }
                Ok(response) if response.status().is_success() => return Ok(response),
                Ok(response) => return Err(LlmError::Http(response.status().as_u16())),
                Err(e) if e.is_timeout() => {
                    if attempt == self.retries {
                        return Err(LlmError::Timeout);
                    }
                }
                Err(_) => {
                    if attempt == self.retries {
                        return Err(LlmError::Transport);
                    }
                }
            }
            let base = 100u64.saturating_mul(1u64 << attempt.min(8));
            let jitter = (std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .subsec_millis() as u64)
                % base.max(1);
            tokio::time::sleep(Duration::from_millis(base / 2 + jitter)).await;
        }
        Err(LlmError::Transport)
    }
    /// Resolve `auto`, then try configured authorized fallbacks for transient failures only.
    pub async fn complete_routed(
        &self,
        mut request: CompletionRequest,
    ) -> Result<RoutedCompletion, LlmError> {
        if request.model == "auto" {
            request.model = self.registry.select_auto(&request).await?.id;
        }
        let requested = request.model.clone();
        let chain = self.registry.fallback_chain(&request.model).await;
        if chain.is_empty() {
            return Err(LlmError::ModelUnavailable);
        }
        let mut last_error = None;
        for model in &chain {
            request.model.clone_from(&model.id);
            match self.complete(request.clone()).await {
                Ok(completion) => {
                    let fallback_used = model.id != requested;
                    return Ok(RoutedCompletion {
                        completion,
                        requested_model: requested.clone(),
                        selected_model: model.id.clone(),
                        fallback_used,
                    });
                }
                Err(error) if is_transient(&error) => last_error = Some(error),
                Err(error) => return Err(error),
            }
        }
        Err(last_error.unwrap_or(LlmError::ModelUnavailable))
    }
    pub async fn stream_routed(
        &self,
        mut request: CompletionRequest,
    ) -> Result<RoutedStream, LlmError> {
        if request.model == "auto" {
            request.model = self.registry.select_auto(&request).await?.id;
        }
        let requested = request.model.clone();
        let chain = self.registry.fallback_chain(&requested).await;
        let mut last_error = None;
        for model in &chain {
            request.model.clone_from(&model.id);
            match self.stream(request.clone()).await {
                Ok(stream) => {
                    let fallback_used = model.id != requested;
                    return Ok(RoutedStream {
                        stream,
                        requested_model: requested.clone(),
                        selected_model: model.id.clone(),
                        fallback_used,
                    });
                }
                Err(error) if is_transient(&error) => last_error = Some(error),
                Err(error) => return Err(error),
            }
        }
        Err(last_error.unwrap_or(LlmError::ModelUnavailable))
    }
}
fn contains_credential_material(messages: &[Message]) -> bool {
    messages
        .iter()
        .filter_map(|message| message.content.as_deref())
        .any(|content| {
            let lower = content.to_ascii_lowercase();
            [
                "-----begin private key-----",
                "ghp_",
                "github_pat_",
                "nvapi-",
                "sk-",
                "bearer ",
                "password=",
                "client_secret=",
            ]
            .iter()
            .any(|marker| lower.contains(marker))
        })
}
#[derive(Clone, Debug)]
pub struct RoutedCompletion {
    pub completion: Completion,
    pub requested_model: String,
    pub selected_model: String,
    pub fallback_used: bool,
}
fn is_transient(error: &LlmError) -> bool {
    matches!(
        error,
        LlmError::Transport | LlmError::Timeout | LlmError::RateLimited | LlmError::Http(500..=599)
    )
}
#[derive(Deserialize)]
struct ApiResponse {
    model: String,
    choices: Vec<Choice>,
    #[serde(default)]
    usage: Usage,
}
#[derive(Deserialize)]
struct Choice {
    message: Message,
}
#[async_trait]
impl LlmProvider for NVIDIAProvider {
    async fn complete(&self, r: CompletionRequest) -> Result<Completion, LlmError> {
        let response = self.post(&r, false).await?;
        let api: ApiResponse = response
            .json()
            .await
            .map_err(|_| LlmError::InvalidResponse)?;
        let message = api
            .choices
            .into_iter()
            .next()
            .ok_or(LlmError::InvalidResponse)?
            .message;
        tracing::info!(model=%api.model,total_tokens=api.usage.total_tokens,"LLM completion usage");
        Ok(Completion {
            model: api.model,
            message,
            usage: api.usage,
        })
    }
    async fn stream(&self, r: CompletionRequest) -> Result<CompletionStream, LlmError> {
        let response = self.post(&r, true).await?;
        let stream = response.bytes_stream().flat_map(|chunk| {
            let parsed = chunk.map_err(|_| LlmError::Transport).and_then(|b| {
                let text = String::from_utf8_lossy(&b);
                let mut events = Vec::new();
                for line in text.lines().filter(|l| l.starts_with("data: ")) {
                    let data = &line[6..];
                    if data == "[DONE]" {
                        continue;
                    }
                    let v: serde_json::Value =
                        serde_json::from_str(data).map_err(|_| LlmError::InvalidResponse)?;
                    let delta = v["choices"][0]["delta"]["content"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned();
                    if !delta.is_empty() {
                        events.push(Ok(StreamEvent {
                            text: delta,
                            tool_calls: vec![],
                        }))
                    }
                }
                Ok(events)
            });
            futures_util::stream::iter(parsed.unwrap_or_else(|e| vec![Err(e)]))
        });
        Ok(Box::pin(stream))
    }
    async fn complete_routed(
        &self,
        request: CompletionRequest,
    ) -> Result<RoutedCompletion, LlmError> {
        NVIDIAProvider::complete_routed(self, request).await
    }
    async fn stream_routed(&self, request: CompletionRequest) -> Result<RoutedStream, LlmError> {
        NVIDIAProvider::stream_routed(self, request).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };
    fn cfg(id: &str) -> ModelConfig {
        ModelConfig {
            id: id.into(),
            display_name: id.into(),
            categories: vec![Category::Coding],
            reasoning: ReasoningConfig {
                support: ReasoningSupport::Unsupported,
                parameter: ReasoningParameter::None,
                disabled_value: None,
            },
            availability: ModelAvailability {
                programmatic: true,
                reason: None,
            },
            rate_limits: ModelRateLimits::default(),
            enabled: true,
            authorized: true,
            capabilities: ModelCapabilities {
                tool_calling: true,
                streaming: true,
                images: false,
                reasoning: false,
                context_tokens: 4096,
                max_output_tokens: Some(1024),
            },
            fallback: vec![],
        }
    }
    async fn mock(status: u16, body: &'static str) -> String {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let a = l.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut b = [0; 4096];
            let n = s.read(&mut b).await.unwrap();
            let req = String::from_utf8_lossy(&b[..n]);
            let request_body = req
                .split_once("\r\n\r\n")
                .map(|(_, body)| body)
                .unwrap_or_default();
            assert!(!request_body.contains("test-api-secret"));
            let _=s.write_all(format!("HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await;
        });
        format!("http://{a}")
    }
    fn req() -> CompletionRequest {
        CompletionRequest {
            model: "test-model".into(),
            messages: vec![Message {
                role: Role::User,
                content: Some("hello".into()),
                tool_call_id: None,
                tool_calls: None,
            }],
            temperature: Some(0.2),
            max_tokens: Some(50),
            tools: vec![],
            reasoning: None,
            privacy: RequestPrivacy {
                classification: DataClassification::Public,
                ..Default::default()
            },
        }
    }
    #[tokio::test]
    async fn parses_mock_completion() {
        let url=mock(200,r#"{"model":"test-model","choices":[{"message":{"role":"assistant","content":"hi"}}],"usage":{"prompt_tokens":1,"completion_tokens":2,"total_tokens":3}}"#).await;
        let reg = Arc::new(ModelRegistry::default());
        reg.register(cfg("test-model")).await;
        let p = NVIDIAProvider::with_endpoint(
            "test-api-secret".into(),
            reg,
            url,
            Duration::from_secs(2),
            0,
        )
        .unwrap();
        assert_eq!(p.complete(req()).await.unwrap().usage.total_tokens, 3);
    }
    #[tokio::test]
    async fn rate_limit_is_reported() {
        let url = mock(429, "{}").await;
        let reg = Arc::new(ModelRegistry::default());
        reg.register(cfg("test-model")).await;
        let p = NVIDIAProvider::with_endpoint("secret".into(), reg, url, Duration::from_secs(2), 0)
            .unwrap();
        assert!(matches!(
            p.complete(req()).await,
            Err(LlmError::RateLimited)
        ));
    }
    #[tokio::test]
    async fn invalid_response_is_rejected() {
        let url = mock(200, "not-json").await;
        let reg = Arc::new(ModelRegistry::default());
        reg.register(cfg("test-model")).await;
        let p = NVIDIAProvider::with_endpoint("secret".into(), reg, url, Duration::from_secs(2), 0)
            .unwrap();
        assert!(matches!(
            p.complete(req()).await,
            Err(LlmError::InvalidResponse)
        ));
    }
    #[tokio::test]
    async fn unavailable_model_fails_closed() {
        let p = NVIDIAProvider::with_endpoint(
            "secret".into(),
            Arc::new(ModelRegistry::default()),
            "http://localhost".into(),
            Duration::from_secs(1),
            0,
        )
        .unwrap();
        assert!(matches!(
            p.complete(req()).await,
            Err(LlmError::ModelUnavailable)
        ));
    }
    #[tokio::test]
    async fn fallback_skips_unauthorized_models() {
        let r = ModelRegistry::default();
        let mut a = cfg("a");
        a.fallback = vec!["b".into(), "c".into()];
        r.register(a).await;
        let mut b = cfg("b");
        b.authorized = false;
        r.register(b).await;
        r.register(cfg("c")).await;
        assert_eq!(
            r.fallback_chain("a")
                .await
                .iter()
                .map(|m| m.id.as_str())
                .collect::<Vec<_>>(),
            vec!["a", "c"]
        );
    }
    #[tokio::test]
    async fn builtin_catalog_has_all_models_and_keeps_preview_only_disabled() {
        let registry = ModelRegistry::default();
        registry.load_builtin().await.unwrap();
        let models = registry.list().await;
        assert_eq!(models.len(), 12);
        assert_eq!(
            models.iter().filter(|model| model.is_runnable()).count(),
            10
        );
        let kimi = registry.get("moonshotai/kimi-k3.1-pro").await.unwrap();
        assert!(!kimi.is_runnable());
        assert!(
            kimi.availability
                .reason
                .as_deref()
                .unwrap()
                .contains("playground only")
        );
        let kimi_fallbacks = registry.fallback_chain(&kimi.id).await;
        assert_eq!(
            kimi_fallbacks.first().map(|model| model.id.as_str()),
            Some("nvidia/nemotron-3-ultra-550b-a55b")
        );
        let deepseek = registry
            .get("deepseek-ai/deepseek-v4.1-flash")
            .await
            .unwrap();
        assert!(!deepseek.is_runnable());
        assert!(
            models
                .iter()
                .all(|model| model.rate_limits.requests_per_minute.is_none())
        );
    }
    #[tokio::test]
    async fn auto_selects_coding_model_and_skips_inactive_entries() {
        let registry = ModelRegistry::default();
        registry.load_builtin().await.unwrap();
        let mut request = req();
        request.messages[0].content = Some("Implement and test a code change".into());
        let selected = registry.select_auto(&request).await.unwrap();
        assert!(selected.categories.contains(&Category::Coding));
        assert!(selected.is_runnable());
    }
    #[tokio::test]
    async fn model_summaries_and_reasoning_choices_are_model_specific() {
        let registry = ModelRegistry::default();
        registry.load_builtin().await.unwrap();
        let super_vl = registry
            .get("nvidia/nemotron-3.5-super-vl-120b-a12b")
            .await
            .unwrap();
        assert_eq!(
            super_vl.reasoning_setting("none").unwrap(),
            ReasoningSetting::Off
        );
        assert_eq!(
            super_vl.summary().reasoning_choices,
            vec!["low", "high", "none"]
        );
        let minimax = registry.get("minimaxai/minimax-m3.1-flash").await.unwrap();
        assert_eq!(
            minimax.reasoning_setting("xhigh").unwrap(),
            ReasoningSetting::Effort(ReasoningEffort::XHigh)
        );
        assert!(minimax.summary().tool_calling);
        assert!(
            !registry
                .get("poolside/laguna-xs-2.1")
                .await
                .unwrap()
                .summary()
                .tool_calling
        );
    }
    #[tokio::test]
    async fn confidential_requests_are_denied_before_network_use() {
        let registry = Arc::new(ModelRegistry::default());
        registry.register(cfg("test-model")).await;
        let provider = NVIDIAProvider::with_endpoint(
            "unused".into(),
            registry,
            "http://127.0.0.1:1".into(),
            Duration::from_secs(1),
            0,
        )
        .unwrap();
        let mut request = req();
        request.privacy = RequestPrivacy::default();
        assert!(matches!(
            provider.complete(request).await,
            Err(LlmError::PrivacyDenied)
        ));
    }
    #[tokio::test]
    async fn catalog_is_reloadable_and_rejects_invalid_duplicates() {
        let registry = ModelRegistry::default();
        registry.load_builtin().await.unwrap();
        let invalid = r#"{"models":[{"id":"a","display_name":"a","categories":[],"reasoning":{"support":"unsupported","parameter":"none"},"availability":{"programmatic":true,"reason":null},"rate_limits":{},"enabled":true,"authorized":true,"capabilities":{"tool_calling":false,"streaming":true,"images":false,"reasoning":false,"context_tokens":100,"max_output_tokens":null},"fallback":[]},{"id":"a","display_name":"b","categories":[],"reasoning":{"support":"unsupported","parameter":"none"},"availability":{"programmatic":true,"reason":null},"rate_limits":{},"enabled":true,"authorized":true,"capabilities":{"tool_calling":false,"streaming":true,"images":false,"reasoning":false,"context_tokens":100,"max_output_tokens":null},"fallback":[]}] }"#;
        assert!(matches!(
            registry.load_json(invalid).await,
            Err(CatalogError::Invalid)
        ));
        assert_eq!(
            registry.list().await.len(),
            12,
            "failed reload must not replace live catalog"
        );
    }
    async fn capture_one_response() -> (String, Arc<std::sync::Mutex<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let captured = Arc::new(std::sync::Mutex::new(String::new()));
        let target = captured.clone();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut bytes = [0; 8192];
            let n = socket.read(&mut bytes).await.unwrap();
            *target.lock().unwrap() = String::from_utf8_lossy(&bytes[..n]).into_owned();
            let body = r#"{"model":"test-model","choices":[{"message":{"role":"assistant","content":"ok"}}],"usage":{"prompt_tokens":0,"completion_tokens":1,"total_tokens":1}}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
        });
        (format!("http://{addr}"), captured)
    }
    #[tokio::test]
    async fn reasoning_effort_uses_only_the_documented_top_level_parameter() {
        let (url, captured) = capture_one_response().await;
        let registry = Arc::new(ModelRegistry::default());
        let mut model = cfg("test-model");
        model.reasoning = ReasoningConfig {
            support: ReasoningSupport::Effort(vec![ReasoningEffort::High]),
            parameter: ReasoningParameter::TopLevelEffort,
            disabled_value: None,
        };
        model.capabilities.reasoning = true;
        registry.register(model).await;
        let provider = NVIDIAProvider::with_endpoint(
            "secret".into(),
            registry,
            url,
            Duration::from_secs(2),
            0,
        )
        .unwrap();
        let mut request = req();
        request.reasoning = Some(ReasoningSetting::Effort(ReasoningEffort::High));
        provider.complete(request).await.unwrap();
        let body = captured.lock().unwrap().clone();
        assert!(body.contains("\"reasoning_effort\":\"high\""));
        assert!(!body.contains("extra_body"));
    }
    #[tokio::test]
    async fn unsupported_reasoning_effort_fails_before_http_request() {
        let registry = Arc::new(ModelRegistry::default());
        registry.register(cfg("test-model")).await;
        let provider = NVIDIAProvider::with_endpoint(
            "unused".into(),
            registry,
            "http://127.0.0.1:1".into(),
            Duration::from_secs(1),
            0,
        )
        .unwrap();
        let mut request = req();
        request.reasoning = Some(ReasoningSetting::Effort(ReasoningEffort::High));
        assert!(matches!(
            provider.complete(request).await,
            Err(LlmError::UnsupportedReasoning)
        ));
    }
    #[tokio::test]
    async fn transient_failure_falls_back_to_next_enabled_nvidia_model() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            for attempt in 0..2 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut bytes = [0; 4096];
                let _ = socket.read(&mut bytes).await.unwrap();
                let (status, body) = if attempt == 0 {
                    (429, "{}")
                } else {
                    (
                        200,
                        r#"{"model":"b","choices":[{"message":{"role":"assistant","content":"fallback"}}],"usage":{"prompt_tokens":0,"completion_tokens":1,"total_tokens":1}}"#,
                    )
                };
                let response = format!(
                    "HTTP/1.1 {status} OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                socket.write_all(response.as_bytes()).await.unwrap();
            }
        });
        let registry = Arc::new(ModelRegistry::default());
        let mut a = cfg("a");
        a.fallback = vec!["b".into()];
        registry.register(a).await;
        registry.register(cfg("b")).await;
        let provider = NVIDIAProvider::with_endpoint(
            "secret".into(),
            registry,
            format!("http://{addr}"),
            Duration::from_secs(2),
            0,
        )
        .unwrap();
        let mut request = req();
        request.model = "a".into();
        let result = provider.complete_routed(request).await.unwrap();
        assert!(result.fallback_used);
        assert_eq!(result.selected_model, "b");
    }
    #[tokio::test]
    async fn stream_route_falls_back_on_rate_limit_before_stream_begins() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            for attempt in 0..2 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut bytes = [0; 4096];
                let _ = socket.read(&mut bytes).await.unwrap();
                let (status, body) = if attempt == 0 {
                    (429, "{}")
                } else {
                    (
                        200,
                        "data: {\"choices\":[{\"delta\":{\"content\":\"streamed\"}}]}\n\ndata: [DONE]\n\n",
                    )
                };
                let response = format!(
                    "HTTP/1.1 {status} OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                socket.write_all(response.as_bytes()).await.unwrap();
            }
        });
        let registry = Arc::new(ModelRegistry::default());
        let mut a = cfg("a");
        a.fallback = vec!["b".into()];
        registry.register(a).await;
        registry.register(cfg("b")).await;
        let provider = NVIDIAProvider::with_endpoint(
            "secret".into(),
            registry,
            format!("http://{addr}"),
            Duration::from_secs(2),
            0,
        )
        .unwrap();
        let mut request = req();
        request.model = "a".into();
        let routed = provider.stream_routed(request).await.unwrap();
        assert!(routed.fallback_used);
        assert_eq!(routed.selected_model, "b");
        let events = routed.stream.collect::<Vec<_>>().await;
        assert!(
            events
                .iter()
                .any(|event| event.as_ref().is_ok_and(|event| event.text == "streamed"))
        );
    }
}
