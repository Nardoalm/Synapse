//! Discord presentation adapter. Business and model logic remain in the application core.
use anyhow::{Context as AnyhowContext, Result};
use poise::serenity_prelude as serenity;
use serenity::{
    all::{
        CreateActionRow, CreateInteractionResponse, CreateInteractionResponseMessage,
        CreateSelectMenu, CreateSelectMenuKind, CreateSelectMenuOption, GatewayIntents,
        Interaction, Message,
    },
    async_trait,
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use synapse_core::{AgentRequest, ConversationId, DiscordApplication, SettingsAction};
use synapse_security::{DiscordScope, Policy, RateLimiter};
use tracing::{error, info, warn};
use uuid::Uuid;

pub struct Data {
    app: Arc<dyn DiscordApplication>,
    policy: Arc<Policy>,
    limiter: Arc<RateLimiter>,
    sessions: Arc<Mutex<HashMap<(u64, u64), ConversationId>>>,
}
struct DataKey;
impl serenity::prelude::TypeMapKey for DataKey {
    type Value = Arc<Data>;
}
pub type Error = anyhow::Error;
pub type Context<'a> = poise::Context<'a, Data, Error>;
fn scope(ctx: Context<'_>) -> DiscordScope {
    DiscordScope {
        user_id: ctx.author().id.get(),
        guild_id: ctx.guild_id().map(|g| g.get()),
        channel_id: ctx.channel_id().get(),
    }
}
fn authorize(ctx: Context<'_>) -> Result<DiscordScope, Error> {
    let s = scope(ctx);
    ctx.data()
        .policy
        .authorize(s)
        .map_err(|_| anyhow::anyhow!("Acesso não autorizado."))?;
    ctx.data()
        .limiter
        .check(s.user_id, 20, Duration::from_secs(60))
        .map_err(|_| anyhow::anyhow!("Limite de solicitações atingido."))?;
    Ok(s)
}
fn session(data: &Data, s: DiscordScope) -> ConversationId {
    *data
        .sessions
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .entry((s.user_id, s.channel_id))
        .or_insert_with(|| ConversationId::from_uuid(Uuid::new_v4()))
}
async fn send(ctx: Context<'_>, content: impl AsRef<str>) -> Result<(), Error> {
    for part in split_message(content.as_ref(), 1900) {
        ctx.say(part).await?;
    }
    Ok(())
}
pub fn split_message(text: &str, max_chars: usize) -> Vec<String> {
    if text.is_empty() {
        return vec![String::new()];
    }
    let mut parts = Vec::new();
    let mut current = String::new();
    for line in text.split_inclusive('\n') {
        if current.chars().count() + line.chars().count() > max_chars && !current.is_empty() {
            parts.push(std::mem::take(&mut current));
        }
        let mut remaining = line;
        while remaining.chars().count() > max_chars {
            let boundary = remaining
                .char_indices()
                .nth(max_chars)
                .map(|(i, _)| i)
                .unwrap_or(remaining.len());
            current.push_str(&remaining[..boundary]);
            parts.push(std::mem::take(&mut current));
            remaining = &remaining[boundary..];
        }
        current.push_str(remaining);
    }
    if !current.is_empty() {
        parts.push(current)
    }
    parts
}

#[poise::command(slash_command)]
async fn chat(
    ctx: Context<'_>,
    #[description = "Mensagem para o Synapse"] prompt: String,
) -> Result<(), Error> {
    let s = authorize(ctx)?;
    let id = session(ctx.data(), s);
    let external_data_authorization = ctx
        .data()
        .app
        .external_data_authorization(&s.user_id.to_string())
        .await?;
    ctx.defer().await?;
    let out = ctx
        .data()
        .app
        .respond(AgentRequest {
            conversation_id: id,
            actor_id: s.user_id.to_string(),
            content: prompt,
            external_data_authorization,
        })
        .await?;
    send(ctx, &out.content).await
}
#[poise::command(slash_command)]
async fn new(ctx: Context<'_>) -> Result<(), Error> {
    let s = authorize(ctx)?;
    let id = ctx.data().app.new_session(&s.user_id.to_string()).await?;
    ctx.data()
        .sessions
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert((s.user_id, s.channel_id), id);
    ctx.say("Nova sessão iniciada.").await?;
    Ok(())
}
#[poise::command(slash_command)]
async fn models(ctx: Context<'_>) -> Result<(), Error> {
    authorize(ctx)?;
    let models = ctx.data().app.models().await?;
    let lines = models
        .iter()
        .map(|model| {
            let availability = if model.available {
                "disponível".to_owned()
            } else {
                "indisponível para uso pela API".to_owned()
            };
            format!(
                "**{}** (`{}`) — {}, contexto de {} tokens, ferramentas {}, imagens {}, raciocínio {}",
                model.label,
                model.id,
                availability,
                model.context_tokens,
                yes_no(model.tool_calling),
                yes_no(model.images),
                if model.reasoning_choices.is_empty() {
                    "sem opção configurável"
                } else {
                    "configurável"
                }
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    send(ctx, &lines).await
}
#[poise::command(slash_command)]
async fn model(ctx: Context<'_>) -> Result<(), Error> {
    authorize(ctx)?;
    let models = ctx
        .data()
        .app
        .models()
        .await?
        .into_iter()
        .filter(|model| model.available)
        .take(25)
        .collect::<Vec<_>>();
    if models.is_empty() {
        ctx.say("Nenhum modelo está habilitado para chamadas programáticas.")
            .await?;
        return Ok(());
    }
    let mut options = vec![
        CreateSelectMenuOption::new("Automático", "auto")
            .description("Seleção automática conforme a tarefa"),
    ];
    options.extend(models.iter().map(|model| {
        CreateSelectMenuOption::new(&model.label, &model.id).description(format!(
            "contexto de {} tokens · ferramentas {} · imagens {}",
            model.context_tokens,
            yes_no(model.tool_calling),
            yes_no(model.images)
        ))
    }));
    ctx.send(
        poise::CreateReply::default()
            .content("Selecione um modelo autorizado:")
            .components(vec![CreateActionRow::SelectMenu(
                CreateSelectMenu::new("synapse:model", CreateSelectMenuKind::String { options })
                    .placeholder("Modelo de IA"),
            )]),
    )
    .await?;
    Ok(())
}
#[poise::command(slash_command)]
async fn reasoning(ctx: Context<'_>) -> Result<(), Error> {
    let scope = authorize(ctx)?;
    let actor = scope.user_id.to_string();
    let selected = ctx
        .data()
        .app
        .current_model(&actor)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Selecione primeiro um modelo com `/model`."))?;
    let model = ctx
        .data()
        .app
        .models()
        .await?
        .into_iter()
        .find(|model| model.id == selected)
        .ok_or_else(|| anyhow::anyhow!("O modelo atual não consta no catálogo."))?;
    if model.reasoning_choices.is_empty() {
        ctx.say("Este modelo não documenta níveis de raciocínio configuráveis.")
            .await?;
        return Ok(());
    }
    let options = model
        .reasoning_choices
        .iter()
        .map(|choice| CreateSelectMenuOption::new(reasoning_label(choice), choice))
        .collect();
    ctx.send(
        poise::CreateReply::default()
            .content(format!("Nível de raciocínio para **{}**:", model.label))
            .components(vec![CreateActionRow::SelectMenu(
                CreateSelectMenu::new(
                    "synapse:reasoning",
                    CreateSelectMenuKind::String { options },
                )
                .placeholder("Nível de raciocínio"),
            )]),
    )
    .await?;
    Ok(())
}
fn yes_no(value: bool) -> &'static str {
    if value { "sim" } else { "não" }
}
fn reasoning_label(value: &str) -> &str {
    match value {
        "low" => "baixo",
        "medium" => "médio",
        "high" => "alto",
        "xhigh" => "muito alto",
        "max" => "máximo",
        "on" => "ativado",
        "off" => "desativado",
        "none" => "sem raciocínio",
        _ => value,
    }
}
#[poise::command(slash_command)]
async fn help(ctx: Context<'_>) -> Result<(), Error> {
    authorize(ctx)?;
    ctx.say("Use `/chat` para conversar, `/new` para iniciar uma sessão, `/models` para consultar modelos, `/model` para selecionar um modelo e `/reasoning` para ajustar o raciocínio. Também há `/status`, `/usage` e `/settings`.").await?;
    Ok(())
}
#[poise::command(slash_command)]
async fn status(ctx: Context<'_>) -> Result<(), Error> {
    authorize(ctx)?;
    let s = ctx.data().app.status().await?;
    ctx.say(format!(
        "{} — {}",
        if s.ready {
            "Operacional"
        } else {
            "Indisponível"
        },
        s.detail
    ))
    .await?;
    Ok(())
}
#[poise::command(slash_command)]
async fn usage(ctx: Context<'_>) -> Result<(), Error> {
    let s = authorize(ctx)?;
    let u = ctx.data().app.usage(&s.user_id.to_string()).await?;
    ctx.say(format!(
        "Tokens de entrada: {} · saída: {}",
        u.prompt_tokens, u.completion_tokens
    ))
    .await?;
    Ok(())
}
#[poise::command(slash_command)]
async fn settings(
    ctx: Context<'_>,
    #[description = "Chave opcional para alterar"] key: Option<String>,
    #[description = "Valor opcional"] value: Option<String>,
) -> Result<(), Error> {
    let s = authorize(ctx)?;
    let action = match (key, value) {
        (None, None) => SettingsAction::Show,
        (Some(key), Some(value)) => SettingsAction::Set { key, value },
        _ => anyhow::bail!("Informe chave e valor juntos."),
    };
    send(
        ctx,
        ctx.data()
            .app
            .settings(&s.user_id.to_string(), action)
            .await?,
    )
    .await
}
#[poise::command(slash_command)]
async fn cancel(ctx: Context<'_>) -> Result<(), Error> {
    authorize(ctx)?;
    ctx.say("Nenhuma operação cancelável registrada.").await?;
    Ok(())
}
pub fn commands() -> Vec<poise::Command<Data, Error>> {
    vec![
        chat(),
        new(),
        models(),
        model(),
        reasoning(),
        help(),
        status(),
        usage(),
        settings(),
        cancel(),
    ]
}

struct EventHandler;
#[async_trait]
impl serenity::EventHandler for EventHandler {
    async fn message(&self, ctx: serenity::Context, msg: Message) {
        if msg.author.bot {
            return;
        }
        let data = ctx.data.read().await.get::<DataKey>().cloned();
        let Some(data) = data else {
            return;
        };
        let invoked = msg.mentions_me(&ctx.http).await.unwrap_or(false);
        if !invoked {
            return;
        }
        let s = DiscordScope {
            user_id: msg.author.id.get(),
            guild_id: msg.guild_id.map(|g| g.get()),
            channel_id: msg.channel_id.get(),
        };
        if data.policy.authorize(s).is_err()
            || data
                .limiter
                .check(s.user_id, 20, Duration::from_secs(60))
                .is_err()
        {
            return;
        }
        let content = msg
            .content
            .split_whitespace()
            .skip(1)
            .collect::<Vec<_>>()
            .join(" ");
        if content.trim().is_empty() {
            return;
        }
        let id = session(&data, s);
        let external_data_authorization = match data
            .app
            .external_data_authorization(&s.user_id.to_string())
            .await
        {
            Ok(policy) => policy,
            Err(_) => {
                error!("Não foi possível verificar a autorização de processamento externo.");
                return;
            }
        };
        let typing = msg.channel_id.start_typing(&ctx.http);
        let result = data
            .app
            .respond(AgentRequest {
                conversation_id: id,
                actor_id: s.user_id.to_string(),
                content,
                external_data_authorization,
            })
            .await;
        drop(typing);
        match result {
            Ok(answer) => {
                for part in split_message(&answer.content, 1900) {
                    if msg.channel_id.say(&ctx.http, part).await.is_err() {
                        warn!("Não foi possível entregar a resposta no Discord.");
                    }
                }
            }
            Err(_) => {
                error!("A solicitação do usuário não pôde ser processada.");
                if msg
                    .channel_id
                    .say(
                        &ctx.http,
                        "Não consegui processar sua solicitação. Verifique a configuração e tente novamente.",
                    )
                    .await
                    .is_err()
                {
                    warn!("Não foi possível enviar o aviso de falha no Discord.");
                }
            }
        }
    }
    async fn interaction_create(&self, ctx: serenity::Context, interaction: Interaction) {
        let data = ctx.data.read().await.get::<DataKey>().cloned();
        if let Some(data) = data {
            let (user, guild, channel) = match &interaction {
                Interaction::Command(c) => (
                    c.user.id.get(),
                    c.guild_id.map(|x| x.get()),
                    c.channel_id.get(),
                ),
                Interaction::Component(c) => (
                    c.user.id.get(),
                    c.guild_id.map(|x| x.get()),
                    c.channel_id.get(),
                ),
                _ => return,
            };
            if data
                .policy
                .authorize(DiscordScope {
                    user_id: user,
                    guild_id: guild,
                    channel_id: channel,
                })
                .is_err()
            {
                if let Interaction::Component(component) = &interaction {
                    let _ = component
                        .create_response(
                            &ctx.http,
                            CreateInteractionResponse::Message(
                                CreateInteractionResponseMessage::new()
                                    .content("Acesso não autorizado.")
                                    .ephemeral(true),
                            ),
                        )
                        .await;
                }
                return;
            }
            let Interaction::Component(component) = interaction else {
                return;
            };
            if data
                .limiter
                .check(user, 20, Duration::from_secs(60))
                .is_err()
            {
                let _ = component
                    .create_response(
                        &ctx.http,
                        CreateInteractionResponse::Message(
                            CreateInteractionResponseMessage::new()
                                .content("Limite de solicitações atingido.")
                                .ephemeral(true),
                        ),
                    )
                    .await;
                return;
            }
            let value = match &component.data.kind {
                serenity::all::ComponentInteractionDataKind::StringSelect { values } => {
                    values.first().cloned()
                }
                _ => None,
            };
            let Some(value) = value else {
                return;
            };
            let result = match component.data.custom_id.as_str() {
                "synapse:model" => {
                    data.app
                        .select_model(&user.to_string(), &value)
                        .await
                        .map(|_| {
                            if value == "auto" {
                                "Modo automático selecionado.".to_owned()
                            } else {
                                format!("Modelo selecionado: `{value}`.")
                            }
                        })
                }
                "synapse:reasoning" => {
                    data.app
                        .set_reasoning(&user.to_string(), &value)
                        .await
                        .map(|_| {
                            format!(
                                "Nível de raciocínio definido como **{}**.",
                                reasoning_label(&value)
                            )
                        })
                }
                _ => return,
            };
            let content = result.unwrap_or_else(|_| {
                "Não foi possível aplicar essa opção. Verifique o modelo e tente novamente.".into()
            });
            let _ = component
                .create_response(
                    &ctx.http,
                    CreateInteractionResponse::Message(
                        CreateInteractionResponseMessage::new()
                            .content(content)
                            .ephemeral(true),
                    ),
                )
                .await;
        }
    }
}

/// Starts the Poise command framework with a Serenity event handler.
pub async fn run(
    token: String,
    app: Arc<dyn DiscordApplication>,
    policy: Arc<Policy>,
) -> Result<()> {
    if token.trim().is_empty() {
        anyhow::bail!("O token do Discord não pode estar vazio.")
    }
    let intents = GatewayIntents::GUILDS
        | GatewayIntents::GUILD_MESSAGES
        | GatewayIntents::DIRECT_MESSAGES
        | GatewayIntents::MESSAGE_CONTENT;
    let framework = poise::Framework::builder()
        .options(poise::FrameworkOptions {
            commands: commands(),
            on_error: |error| {
                Box::pin(async move {
                    match error {
                        poise::FrameworkError::Command { ctx, .. } => {
                            tracing::error!("Falha ao executar um comando do Discord.");
                            if ctx
                                .send(
                                    poise::CreateReply::default()
                                        .content("Não foi possível concluir essa solicitação. Verifique os parâmetros e tente novamente.")
                                        .ephemeral(true),
                                )
                                .await
                                .is_err()
                            {
                                tracing::warn!("Não foi possível enviar a mensagem de erro ao Discord.");
                            }
                        }
                        _ => tracing::error!("O framework do Discord encontrou um erro; detalhes omitidos."),
                    }
                })
            },
            ..Default::default()
        })
        .setup(|ctx, ready, framework| {
            Box::pin(async move {
                poise::builtins::register_globally(ctx, &framework.options().commands)
                    .await
                    .context("não foi possível registrar os comandos slash do Discord")?;
                info!(user=%ready.user.name,"Bot conectado ao Discord.");
                let data = Data {
                    app: app.clone(),
                    policy: policy.clone(),
                    limiter: Arc::new(RateLimiter::default()),
                    sessions: Arc::new(Mutex::new(HashMap::new())),
                };
                ctx.data.write().await.insert::<DataKey>(Arc::new(Data {
                    app: data.app.clone(),
                    policy: data.policy.clone(),
                    limiter: data.limiter.clone(),
                    sessions: data.sessions.clone(),
                }));
                Ok(data)
            })
        })
        .build();
    let mut client = serenity::Client::builder(token, intents)
        .event_handler(EventHandler)
        .framework(framework)
        .await
        .context("não foi possível criar o cliente do Discord")?;
    client
        .start()
        .await
        .context("a conexão com o gateway do Discord foi encerrada")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn splits_long_messages_under_limit() {
        let input = "abç\n".repeat(1500);
        let parts = split_message(&input, 1000);
        assert!(parts.len() > 1);
        assert!(parts.iter().all(|p| p.chars().count() <= 1000));
        assert_eq!(parts.concat(), input);
    }
    #[test]
    fn empty_message_has_single_part() {
        assert_eq!(split_message("", 1900), vec![String::new()]);
    }
}
