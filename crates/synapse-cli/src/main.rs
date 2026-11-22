mod application;

use std::{env, sync::Arc};

use anyhow::{Context, bail};
use application::SynapseApplication;
use synapse_security::Policy;
use tracing_subscriber::EnvFilter;

fn required(name: &str) -> anyhow::Result<String> {
    env::var(name)
        .with_context(|| format!("Required environment variable {name} is missing"))
        .and_then(|value| {
            if value.trim().is_empty() {
                bail!("Required environment variable {name} is empty")
            }
            Ok(value)
        })
}

fn ids(name: &str) -> anyhow::Result<Vec<u64>> {
    let value = required(name)?;
    parse_ids(&value, name)
}

fn parse_ids(value: &str, name: &str) -> anyhow::Result<Vec<u64>> {
    let parsed = value
        .split(',')
        .map(str::trim)
        .map(|part| {
            part.parse::<u64>()
                .with_context(|| format!("Invalid Discord ID in {name}"))
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    if parsed.is_empty() {
        bail!("At least one Discord ID must be configured in {name}");
    }
    Ok(parsed)
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Compose injects these values directly; dotenv is also convenient for local `cargo run`.
    let _ = dotenvy::dotenv();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let token = required("DISCORD_TOKEN")?;
    let users = ids("SYNAPSE_ALLOWED_USER_IDS")?;
    let guilds = ids("SYNAPSE_ALLOWED_GUILD_IDS")?;
    let channels = ids("SYNAPSE_ALLOWED_CHANNEL_IDS")?;
    let external_processing_authorized = env::var("SYNAPSE_EXTERNAL_LLM_AUTHORIZED")
        .is_ok_and(|value| value.eq_ignore_ascii_case("true"));
    let api_key = env::var("NVIDIA_API_KEY").ok();

    let application = Arc::new(
        SynapseApplication::new(api_key, external_processing_authorized)
            .await
            .context("loading model catalog and initializing application")?,
    );
    let policy = Arc::new(Policy::new(users, guilds, channels, []));

    tracing::info!(
        external_model_processing = external_processing_authorized,
        "starting Synapse Discord gateway"
    );
    synapse_discord::run(token, application, policy)
        .await
        .context("Discord gateway stopped")
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_explicit_allowlist_ids() {
        assert_eq!(
            super::parse_ids("123, 456", "test").unwrap(),
            vec![123, 456]
        );
    }

    #[test]
    fn rejects_empty_or_malformed_allowlists() {
        assert!(super::parse_ids("", "test").is_err());
        assert!(super::parse_ids("123,not-an-id", "test").is_err());
    }
}
