# Architecture

## Dependency direction

`synapse-core` owns transport-neutral identifiers, requests, responses, and the `AgentService` port. Adapters implement or call those contracts. `synapse-agent` depends on core and coordinates application behavior. `synapse-cli` is the only intended composition root. The dependency direction is inward; core contains no SQLx, Serenity, provider SDK, or OS-process types.

```text
Discord adapter ─┐
CLI / future UI ─┼──> AgentService (core port) <── agent orchestration
                 └──> adapter implementations (storage, LLM, tools, sandbox, security, Git)
```

The diagram describes intended boundaries, not completed runtime wiring. This foundation intentionally provides no fabricated model, tool, sandbox, or Git behavior.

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

The workspace establishes compilation and dependency boundaries only. Discord handler wiring, model provider calls, agent persistence, tools, sandboxing, and Git operations require deliberate implementations and tests before deployment. No database schema or production migration is implied by the presence of SQLx.
