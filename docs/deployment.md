# Linux/VPS deployment notes

## Current deployment status

Compose starts PostgreSQL and the Discord gateway. The CLI loads the NVIDIA model catalog, registers Discord commands, and checks explicit user/server/channel allowlists before serving interactions. The running app currently provides text chat only; tools, repository editing, persistent sessions, task workers, health/metrics endpoints, and graceful service health reporting are not wired. Chat history and preferences reset when the process restarts.

## Discord and PostgreSQL services

1. Install Docker Engine and the Compose plugin on a supported Linux VPS.
2. Copy `.env.example` to `.env`. Set a high-entropy `POSTGRES_PASSWORD`, a fresh `DISCORD_TOKEN`, and comma-separated `SYNAPSE_ALLOWED_USER_IDS`, `SYNAPSE_ALLOWED_GUILD_IDS`, and `SYNAPSE_ALLOWED_CHANNEL_IDS`. Restrict file permissions (`chmod 600 .env`). Do not reuse any token exposed in logs or chat; revoke it first.
3. Set `NVIDIA_API_KEY` for `/chat`. Review NVIDIA's privacy terms before setting `SYNAPSE_EXTERNAL_LLM_AUTHORIZED=true`; otherwise the bot connects and serves non-model commands while chat fails closed.
4. In Discord Developer Portal, invite the application with OAuth scopes `bot` and `applications.commands`. Enable the privileged Message Content intent only for natural @mentions; slash commands use interactions.
5. Validate and start with `docker compose config --quiet` and `docker compose up -d --build`. Follow startup using `docker compose logs -f synapse`; inspect services using `docker compose ps`.
6. PostgreSQL has no published host port. The bot currently does not connect to it, so chat history and preferences are in memory only. The app uses a private backend network plus a separate outbound network for Discord and NVIDIA traffic.

For local Rust execution, use `cargo run -p synapse-cli` after setting the same variables in the process environment or `.env`. `docker compose down` stops services while retaining PostgreSQL data; `docker compose down -v` also deletes its database volume.

## Backups and recovery

`sh scripts/backup-postgres.sh` writes a custom-format dump under `./backups` and removes local dumps older than 14 days. Copy dumps to encrypted off-host storage with access controls and retention independent of this VPS. Restore into a fresh, isolated database using `pg_restore --clean --if-exists --dbname=<target> <dump>` after verifying the target. Never test restore against production. Schedule periodic restore drills; no automated restore test is currently configured.

## Secrets and access

Use a secret manager for production values. Never commit `.env`, publish PostgreSQL publicly, or pass GitHub/NVIDIA/Discord credentials to sandbox containers. The bot process receives Discord and NVIDIA credentials; the sandbox does not. Rotate any exposed database or API credentials immediately. Configure firewall rules, SSH key access, OS patching, monitoring, disk alerts, and encrypted backups at the VPS layer; this repository does not provision them.
