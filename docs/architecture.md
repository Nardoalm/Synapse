# Architecture

## Dependency direction

`synapse-core` owns transport-neutral identifiers, requests, responses, and the `AgentService` port. Adapters implement or call those contracts. `synapse-agent` depends on core and coordinates application behavior. `synapse-cli` is the only intended composition root. The dependency direction is inward; core contains no SQLx, Serenity, provider SDK, or OS-process types.

```text
Discord adapter ─┐
CLI / future UI ─┼──> AgentService (core port) <── agent orchestration
                 └──> adapter implementations (storage, LLM, tools, sandbox, security, Git)
```

The diagram describes intended boundaries, not completed end-to-end coding-agent wiring. The CLI currently composes Discord with the NVIDIA text chat provider; repository tools, sandbox execution, persistence, and Git workflows are not connected to this running service.

## Crate ownership

- `synapse-core`: stable domain contracts, identifiers, and typed errors.
- `synapse-agent`: request orchestration; must depend on ports, not infrastructure.
- `synapse-discord`: Serenity transport boundary. It translates Discord messages into core requests and returns responses.
- `synapse-llm`, `synapse-tools`, `synapse-sandbox`, `synapse-security`, `synapse-git`: isolated integration boundaries. No unsafe execution or permissive policy is implemented yet.
- `synapse-storage`: PostgreSQL pool lifecycle and future repositories/migrations.
- `synapse-cli`: configuration and explicit dependency assembly.

## Data and trust boundaries

Transport input is untrusted and must be authorized before reaching side-effecting tools. Model output is untrusted. Tool execution, when implemented, must pass through security policy and an isolated sandbox. Persistence must use parameterized SQL. Credentials belong in a secret manager or local ignored environment file. Logs should record operational metadata without raw private prompts or secrets.

## Runtime status

The CLI starts a Serenity/Poise Discord gateway and provides in-memory conversations with NVIDIA NIM. It requires explicit user/server/channel allowlists and defaults external model processing to deny. Conversation state is not persisted to PostgreSQL. Repository tools, sandboxing, task execution, Git operations, health endpoints, and production operations still require end-to-end integration and testing.
# Prompt composition and chat context

The CLI embeds `crates/synapse-cli/prompts/main.md` and the mode prompt (`chat.md` or `agent.md`) with `include_str!`. `PromptComposer` always joins the shared policy before the selected mode contract. The running application selects Chat mode; Agent mode is only a documented contract until tools are connected.

Chat history stores user and assistant turns only. The system prompt is recomposed and prepended for every request, so context trimming cannot remove it. History is keyed by actor and conversation ID and each key has its own async lock held through inference, preserving turn order without serializing different conversations. A character-based token estimate uses the selected model's registered context window and the smallest compatible fallback window; the configurable `SYNAPSE_MAX_OUTPUT_TOKENS` is clamped by documented per-model output limits. Oldest turns are removed first while preserving chronological order, and only the turns used by a successful request remain in the in-memory buffer.

All Discord-facing text and prompt instructions use Brazilian Portuguese. Technical identifiers, model IDs, and source code retain their original spelling.
