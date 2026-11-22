# Synapse

Synapse is a private Rust workspace for a transport-independent software engineering agent. **This repository is not production-ready.** The CLI now starts the Discord gateway, registers slash commands, enforces configured user/server/channel allowlists, and can use NVIDIA NIM for text chat. Code-editing tools, durable sessions/preferences, and task workers are not wired into this running composition.

## Repository layout

- `synapse-core`: transport-neutral domain contracts.
- `synapse-agent`: bounded executor, loop-engine contract, optional specialist orchestrator.
- `synapse-discord`: Serenity/Poise transport adapter.
- `synapse-llm`: NVIDIA NIM-compatible HTTP client.
- `synapse-tools` / `synapse-sandbox`: authorized tool registry and Docker command boundary.
- `synapse-storage`: SQLx PostgreSQL memory and persistent task queue.
- `synapse-security`: allowlists, permissions, approval primitives, redaction, path checks.
- `synapse-git`: Git operations and GitHub API adapter.

These are foundations, not a fully wired coding agent. Several tools and MCP integration remain unimplemented. See [the audit](docs/production-audit.md) and [threat model](docs/threat-model.md) before deploying.

The NVIDIA model catalog, model availability, context limits, supported reasoning parameters, privacy gate, and runtime override format are documented in [model-catalog.md](docs/model-catalog.md). `config/models.nvidia.json` can be edited and reloaded without recompiling. NVIDIA trial quotas are not fixed in the catalog, and unavailable/deprecated endpoints remain disabled instead of being routed to a paid provider.

Compile-time Portuguese prompts live in `crates/synapse-cli/prompts/`. `main.md` contains shared safety and language policy; `chat.md` defines the current no-tools experience; `agent.md` is a future mode contract that does not claim unavailable capabilities. `SYNAPSE_MAX_OUTPUT_TOKENS` sets the response budget (default `32768`); the application clamps it to the selected/fallback models' registered output and context limits.

## Local validation

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
cargo build --workspace --release
cargo audit
cargo deny check
```

## Container artifacts

`Dockerfile` builds a non-root multi-stage Discord application image. Compose runs PostgreSQL privately and the long-running Discord gateway; the bot has outbound network access for Discord/NVIDIA while PostgreSQL has no published host port. Redis is omitted because durable queue state is not wired into the running service.

```sh
cp .env.example .env
# Set a fresh Discord token, authorized user/server/channel IDs, and PostgreSQL password.
# NVIDIA_API_KEY is needed for /chat. Set SYNAPSE_EXTERNAL_LLM_AUTHORIZED=true only
# after reviewing NVIDIA's privacy terms and authorizing external processing.
docker compose up -d --build
```

The Discord application needs the `bot` and `applications.commands` OAuth scopes. Enable the Message Content intent in the Discord Developer Portal if you want natural @mentions; slash commands do not require that intent. Configure the allowlists before starting—the bot exits if any is empty. Check startup with `docker compose logs -f synapse` and stop with `docker compose down`.

Back up with `sh scripts/backup-postgres.sh`. For restore instructions and the required off-host backup policy, see [VPS operations](docs/deployment.md). The local backup helper is not a substitute for encrypted off-site backups and restore drills.

## Configuration and secrets

The CLI loads `.env` for local `cargo run`; Compose injects values from `.env`. Keep `.env` untracked and use a production secret manager. Access is deny-by-default and requires explicit `SYNAPSE_ALLOWED_USER_IDS`, `SYNAPSE_ALLOWED_GUILD_IDS`, and `SYNAPSE_ALLOWED_CHANNEL_IDS`; Discord roles never grant access. NVIDIA processing is off unless `SYNAPSE_EXTERNAL_LLM_AUTHORIZED=true`. Do not expose credentials to execution containers.

Chat history, model selection, preferences, and token totals are currently kept in process memory and reset at restart. The running app does not yet connect PostgreSQL to the application or provide repository editing through Discord.
