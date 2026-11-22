use std::{collections::HashMap, sync::Arc};

use synapse_core::{
    AgentRequest, AgentResponse, AgentService, CoreError, DataSensitivity, DiscordApplication,
    ExternalDataAuthorization, ModelSummary, SettingsAction, SystemStatus, TokenUsage,
};
use synapse_llm::{
    CompletionRequest, DataClassification, LlmError, Message, ModelConfig, ModelRegistry,
    NVIDIAProvider, RequestPrivacy, Role,
};
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::prompts::{PromptComposer, PromptMode};

type ChatHistory = HashMap<(String, Uuid), Arc<Mutex<Vec<Message>>>>;
type UserModels = HashMap<String, String>;
type UserReasoning = HashMap<String, String>;
type UserSettings = HashMap<String, HashMap<String, String>>;
type UsageByUser = HashMap<String, TokenUsage>;

/// Initial single-process application composition used by the Discord adapter.
/// Chat and preferences are memory-only until persistent application storage is wired.
pub struct SynapseApplication {
    registry: Arc<ModelRegistry>,
    provider: Option<Arc<NVIDIAProvider>>,
    external_processing_authorized: bool,
    configured_output_tokens: u32,
    histories: Mutex<ChatHistory>,
    selected_models: Mutex<UserModels>,
    reasoning: Mutex<UserReasoning>,
    settings: Mutex<UserSettings>,
    usage: Mutex<UsageByUser>,
}

impl SynapseApplication {
    pub async fn new(
        api_key: Option<String>,
        external_processing_authorized: bool,
        configured_output_tokens: u32,
    ) -> anyhow::Result<Self> {
        let registry = Arc::new(ModelRegistry::default());
        registry.load_configured().await?;
        let provider = api_key
            .filter(|key| !key.trim().is_empty())
            .map(|key| {
                NVIDIAProvider::new(key, registry.clone(), std::time::Duration::from_secs(90), 2)
                    .map(Arc::new)
            })
            .transpose()?;
        Ok(Self {
            registry,
            provider,
            external_processing_authorized,
            configured_output_tokens: configured_output_tokens.max(1),
            histories: Mutex::new(HashMap::new()),
            selected_models: Mutex::new(HashMap::new()),
            reasoning: Mutex::new(HashMap::new()),
            settings: Mutex::new(HashMap::new()),
            usage: Mutex::new(HashMap::new()),
        })
    }

    async fn history_for(&self, actor: &str, conversation: Uuid) -> Arc<Mutex<Vec<Message>>> {
        let mut histories = self.histories.lock().await;
        histories
            .entry((actor.to_owned(), conversation))
            .or_insert_with(|| Arc::new(Mutex::new(Vec::new())))
            .clone()
    }
}

#[async_trait::async_trait]
impl AgentService for SynapseApplication {
    async fn respond(&self, request: AgentRequest) -> Result<AgentResponse, CoreError> {
        let authorization = request.external_data_authorization;
        if !self.external_processing_authorized
            || !authorization.explicitly_authorized
            || !authorization.provider_terms_compatible
        {
            return Err(CoreError::Operation(
                "O processamento externo está desativado. Revise os termos de privacidade da NVIDIA e habilite explicitamente SYNAPSE_EXTERNAL_LLM_AUTHORIZED.".into(),
            ));
        }
        let provider = self.provider.as_ref().ok_or_else(|| {
            CoreError::Operation(
                "NVIDIA_API_KEY não está configurada; o chat está indisponível.".into(),
            )
        })?;

        let actor = request.actor_id;
        let conversation = request.conversation_id.as_uuid();
        let model = self
            .selected_models
            .lock()
            .await
            .get(&actor)
            .cloned()
            .unwrap_or_else(|| "auto".to_owned());
        let reasoning = self.reasoning.lock().await.get(&actor).cloned();
        // Each conversation has an independent lock held through inference. This serializes
        // simultaneous turns in one session without blocking unrelated conversations.
        let history = self.history_for(&actor, conversation).await;
        let mut history = history.lock().await;
        let current_message = Message {
            role: Role::User,
            content: Some(request.content),
            tool_call_id: None,
            tool_calls: None,
        };
        let system_prompt = PromptComposer::compose(PromptMode::Chat);
        let system_message = Message {
            role: Role::System,
            content: Some(system_prompt),
            tool_call_id: None,
            tool_calls: None,
        };
        let selection_request = CompletionRequest {
            model: model.clone(),
            messages: vec![system_message.clone(), current_message.clone()],
            temperature: None,
            max_tokens: None,
            tools: Vec::new(),
            reasoning: None,
            privacy: RequestPrivacy {
                classification: DataClassification::Internal,
                explicitly_authorized: authorization.explicitly_authorized,
                provider_terms_compatible: authorization.provider_terms_compatible,
            },
        };
        let selected_model = if model == "auto" {
            self.registry
                .select_auto(&selection_request)
                .await
                .map_err(map_llm_error)?
        } else {
            self.registry
                .get(&model)
                .await
                .filter(ModelConfig::is_runnable)
                .ok_or_else(|| map_llm_error(LlmError::ModelUnavailable))?
        };
        let fallback_chain = self.registry.fallback_chain(&selected_model.id).await;
        if fallback_chain.is_empty() {
            return Err(map_llm_error(LlmError::ModelUnavailable));
        }
        let context_limit = fallback_chain
            .iter()
            .map(|config| config.capabilities.context_tokens)
            .min()
            .unwrap_or(selected_model.capabilities.context_tokens);
        let max_output_tokens = configured_output_limit(
            self.configured_output_tokens,
            fallback_chain
                .iter()
                .map(|config| config.capabilities.max_output_tokens),
        );
        let (messages, max_tokens) = fit_context(
            &system_message,
            &history,
            &current_message,
            context_limit,
            max_output_tokens,
        )?;
        // Retain only the bounded turns that are actually sent after a successful completion.
        let mut retained_history = messages.iter().skip(1).cloned().collect::<Vec<_>>();

        let reasoning = match reasoning {
            None => None,
            Some(choice) => {
                let config = self.registry.get(&selected_model.id).await.ok_or_else(|| {
                    CoreError::Operation("O modelo selecionado não está mais no catálogo.".into())
                })?;
                Some(config.reasoning_setting(&choice).map_err(map_llm_error)?)
            }
        };
        let classification = match authorization.sensitivity {
            DataSensitivity::Public => DataClassification::Public,
            DataSensitivity::Internal => DataClassification::Internal,
            DataSensitivity::Confidential => DataClassification::Confidential,
            DataSensitivity::Secret => DataClassification::Secret,
        };
        let routed = provider
            .complete_routed(CompletionRequest {
                model: selected_model.id,
                messages,
                temperature: None,
                max_tokens: Some(max_tokens),
                tools: Vec::new(),
                reasoning,
                privacy: RequestPrivacy {
                    classification,
                    explicitly_authorized: authorization.explicitly_authorized,
                    provider_terms_compatible: authorization.provider_terms_compatible,
                },
            })
            .await
            .map_err(map_llm_error)?;
        let assistant_message = routed.completion.message;
        let answer = assistant_message
            .content
            .clone()
            .unwrap_or_else(|| "O modelo retornou uma resposta vazia.".to_owned());
        retained_history.push(assistant_message);
        *history = retained_history;
        let mut usage = self.usage.lock().await;
        let totals = usage.entry(actor).or_default();
        totals.prompt_tokens = totals
            .prompt_tokens
            .saturating_add(routed.completion.usage.prompt_tokens);
        totals.completion_tokens = totals
            .completion_tokens
            .saturating_add(routed.completion.usage.completion_tokens);

        let content = if routed.fallback_used {
            format!(
                "*O modelo solicitado estava indisponível; a resposta foi gerada por `{}`.*\n\n{}",
                routed.selected_model, answer
            )
        } else {
            answer
        };
        Ok(AgentResponse { content })
    }
}

fn map_llm_error(error: LlmError) -> CoreError {
    let message = match error {
        LlmError::Transport => {
            "Não foi possível conectar ao provedor de IA. Tente novamente mais tarde."
        }
        LlmError::RateLimited => {
            "O provedor de IA está temporariamente limitando solicitações. Tente novamente em instantes."
        }
        LlmError::InvalidResponse => "O provedor de IA retornou uma resposta inválida.",
        LlmError::ModelUnavailable => {
            "O modelo selecionado está indisponível ou não está autorizado."
        }
        LlmError::Timeout => "A solicitação ao provedor de IA excedeu o tempo limite.",
        LlmError::UnsupportedReasoning => {
            "O nível de raciocínio não é compatível com o modelo selecionado."
        }
        LlmError::PrivacyDenied => {
            "A política de privacidade bloqueou o envio desta solicitação ao provedor."
        }
        LlmError::Http(429) => {
            "O provedor de IA está temporariamente limitando solicitações. Tente novamente em instantes."
        }
        LlmError::Http(_) => "O provedor de IA não conseguiu processar a solicitação.",
    };
    CoreError::Operation(message.into())
}

fn configured_output_limit(
    configured: u32,
    model_limits: impl Iterator<Item = Option<u32>>,
) -> u32 {
    model_limits
        .flatten()
        .min()
        .map_or(configured, |limit| configured.min(limit))
        .max(1)
}

fn estimated_tokens(message: &Message) -> u32 {
    message
        .content
        .as_deref()
        .map(|content| u32::try_from(content.chars().count().div_ceil(4)).unwrap_or(u32::MAX))
        .unwrap_or_default()
}

fn fit_context(
    system: &Message,
    history: &[Message],
    current: &Message,
    context_limit: u32,
    output_limit: u32,
) -> Result<(Vec<Message>, u32), CoreError> {
    let input_budget = context_limit.saturating_sub(output_limit.min(context_limit));
    let pinned_tokens = estimated_tokens(system).saturating_add(estimated_tokens(current));
    if pinned_tokens > input_budget {
        return Err(CoreError::Operation(
            "A solicitação é grande demais para a janela de contexto do modelo selecionado.".into(),
        ));
    }

    let mut retained = history.to_vec();
    let mut input_tokens = pinned_tokens.saturating_add(
        retained
            .iter()
            .map(estimated_tokens)
            .fold(0u32, u32::saturating_add),
    );
    while input_tokens > input_budget && !retained.is_empty() {
        input_tokens = input_tokens.saturating_sub(estimated_tokens(&retained.remove(0)));
    }

    let effective_output = output_limit.min(context_limit.saturating_sub(input_tokens));
    if effective_output == 0 {
        return Err(CoreError::Operation(
            "Não há orçamento de saída disponível na janela de contexto deste modelo.".into(),
        ));
    }
    let mut messages = Vec::with_capacity(retained.len() + 2);
    messages.push(system.clone());
    messages.extend(retained);
    messages.push(current.clone());
    Ok((messages, effective_output))
}

#[async_trait::async_trait]
impl DiscordApplication for SynapseApplication {
    async fn new_session(
        &self,
        _actor_id: &str,
    ) -> Result<synapse_core::ConversationId, CoreError> {
        Ok(synapse_core::ConversationId::from_uuid(Uuid::new_v4()))
    }

    async fn models(&self) -> Result<Vec<ModelSummary>, CoreError> {
        Ok(self
            .registry
            .list()
            .await
            .iter()
            .map(|model| model.summary())
            .collect())
    }

    async fn select_model(&self, actor_id: &str, model_id: &str) -> Result<(), CoreError> {
        if model_id != "auto"
            && !self
                .registry
                .get(model_id)
                .await
                .is_some_and(|model| model.is_runnable())
        {
            return Err(CoreError::Operation(
                "Esse modelo não está habilitado para uso pela API.".into(),
            ));
        }
        let mut selected_models = self.selected_models.lock().await;
        let changed = selected_models
            .get(actor_id)
            .is_some_and(|current| current != model_id);
        selected_models.insert(actor_id.to_owned(), model_id.to_owned());
        drop(selected_models);
        if changed {
            self.reasoning.lock().await.remove(actor_id);
        }
        Ok(())
    }

    async fn current_model(&self, actor_id: &str) -> Result<Option<String>, CoreError> {
        Ok(self
            .selected_models
            .lock()
            .await
            .get(actor_id)
            .filter(|selected| selected.as_str() != "auto")
            .cloned())
    }

    async fn set_reasoning(&self, actor_id: &str, setting: &str) -> Result<(), CoreError> {
        let selected_model = self
            .selected_models
            .lock()
            .await
            .get(actor_id)
            .cloned()
            .ok_or_else(|| {
                CoreError::Operation("Selecione um modelo antes de ajustar o raciocínio.".into())
            })?;
        if selected_model == "auto" {
            return Err(CoreError::Operation(
                "Selecione um modelo específico antes de ajustar o raciocínio.".into(),
            ));
        }
        let model = self.registry.get(&selected_model).await.ok_or_else(|| {
            CoreError::Operation("O modelo selecionado não está mais no catálogo.".into())
        })?;
        model.reasoning_setting(setting).map_err(map_llm_error)?;
        self.reasoning
            .lock()
            .await
            .insert(actor_id.to_owned(), setting.to_owned());
        Ok(())
    }

    async fn external_data_authorization(
        &self,
        _actor_id: &str,
    ) -> Result<ExternalDataAuthorization, CoreError> {
        Ok(ExternalDataAuthorization {
            sensitivity: DataSensitivity::Internal,
            explicitly_authorized: self.external_processing_authorized,
            provider_terms_compatible: self.external_processing_authorized,
        })
    }

    async fn status(&self) -> Result<SystemStatus, CoreError> {
        let runnable_models = self
            .registry
            .list()
            .await
            .iter()
            .filter(|model| model.is_runnable())
            .count();
        let ready = self.provider.is_some() && runnable_models > 0;
        Ok(SystemStatus {
            ready,
            detail: if ready {
                format!("Aplicação Discord pronta; {runnable_models} modelos NVIDIA habilitados.")
            } else if self.provider.is_none() {
                "Discord conectado; o chat está indisponível porque NVIDIA_API_KEY não foi configurada.".into()
            } else {
                "Discord conectado; não há modelos habilitados para uso pela API.".into()
            },
        })
    }

    async fn usage(&self, actor_id: &str) -> Result<TokenUsage, CoreError> {
        Ok(self
            .usage
            .lock()
            .await
            .get(actor_id)
            .cloned()
            .unwrap_or_default())
    }

    async fn settings(&self, actor_id: &str, action: SettingsAction) -> Result<String, CoreError> {
        let mut settings = self.settings.lock().await;
        let user = settings.entry(actor_id.to_owned()).or_default();
        match action {
            SettingsAction::Show if user.is_empty() => {
                Ok("Nenhuma preferência personalizada foi definida.".into())
            }
            SettingsAction::Show => Ok(user
                .iter()
                .map(|(key, value)| format!("{key}: {value}"))
                .collect::<Vec<_>>()
                .join("\n")),
            SettingsAction::Set { key, value } => {
                if key.len() > 64 || value.len() > 256 {
                    return Err(CoreError::Operation(
                        "A preferência excede o tamanho permitido.".into(),
                    ));
                }
                user.insert(key.clone(), value.clone());
                Ok(format!(
                    "Preferência `{key}` salva enquanto o bot estiver em execução."
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn chat_fails_closed_without_external_processing_consent() {
        let app = SynapseApplication::new(Some("mock-key-not-a-secret".into()), false, 4096)
            .await
            .unwrap();
        app.settings(
            "authorized-user",
            SettingsAction::Set {
                key: "SYNAPSE_EXTERNAL_LLM_AUTHORIZED".into(),
                value: "true".into(),
            },
        )
        .await
        .unwrap();
        let result = app
            .respond(AgentRequest {
                conversation_id: synapse_core::ConversationId::from_uuid(Uuid::new_v4()),
                actor_id: "authorized-user".to_owned(),
                content: "hello".to_owned(),
                external_data_authorization: ExternalDataAuthorization {
                    sensitivity: DataSensitivity::Internal,
                    explicitly_authorized: false,
                    provider_terms_compatible: false,
                },
            })
            .await;
        let error = result.expect_err("consent must be checked before making a provider request");
        assert!(
            error
                .to_string()
                .contains("processamento externo está desativado")
        );
    }

    #[test]
    fn output_budget_respects_configured_and_documented_model_limits() {
        assert_eq!(
            configured_output_limit(32_768, [None, None].into_iter()),
            32_768
        );
        assert_eq!(
            configured_output_limit(32_768, [Some(8_192), None].into_iter()),
            8_192
        );
        assert_eq!(
            configured_output_limit(4_096, [Some(8_192)].into_iter()),
            4_096
        );
    }

    fn message(role: Role, content: &str) -> Message {
        Message {
            role,
            content: Some(content.to_owned()),
            tool_call_id: None,
            tool_calls: None,
        }
    }

    #[test]
    fn context_trimming_preserves_system_and_chronological_order() {
        let system = message(Role::System, "rules");
        let history = vec![
            message(Role::User, "old question"),
            message(Role::Assistant, "old answer"),
            message(Role::User, "recent question"),
            message(Role::Assistant, "recent answer"),
        ];
        let current = message(Role::User, "new question");
        let (messages, output) = fit_context(&system, &history, &current, 23, 8).unwrap();
        assert_eq!(messages.first().unwrap().role, Role::System);
        assert_eq!(
            messages.last().unwrap().content.as_deref(),
            Some("new question")
        );
        let retained = messages
            .iter()
            .filter_map(|item| item.content.as_deref())
            .collect::<Vec<_>>();
        assert_eq!(
            retained,
            vec!["rules", "recent question", "recent answer", "new question"]
        );
        assert!(output > 0);
    }

    #[tokio::test]
    async fn conversation_buffers_are_isolated_by_actor_and_session() {
        let app = SynapseApplication::new(None, false, 4096).await.unwrap();
        let session = Uuid::new_v4();
        let first = app.history_for("user-a", session).await;
        let same = app.history_for("user-a", session).await;
        let other_actor = app.history_for("user-b", session).await;
        let other_session = app.history_for("user-a", Uuid::new_v4()).await;
        assert!(Arc::ptr_eq(&first, &same));
        assert!(!Arc::ptr_eq(&first, &other_actor));
        assert!(!Arc::ptr_eq(&first, &other_session));
    }

    #[tokio::test]
    async fn concurrent_turns_share_a_serialized_conversation_buffer() {
        let app = SynapseApplication::new(None, false, 4096).await.unwrap();
        let session = Uuid::new_v4();
        let first = app.history_for("user-a", session).await;
        let second = app.history_for("user-a", session).await;
        let first_task = tokio::spawn(async move {
            first.lock().await.push(message(Role::User, "turn one"));
        });
        let second_task = tokio::spawn(async move {
            second.lock().await.push(message(Role::User, "turn two"));
        });
        first_task.await.unwrap();
        second_task.await.unwrap();

        let stored = app.history_for("user-a", session).await;
        let stored = stored.lock().await;
        assert_eq!(stored.len(), 2);
        assert_eq!(stored[0].role, Role::User);
        assert_eq!(stored[1].role, Role::User);
    }
}
