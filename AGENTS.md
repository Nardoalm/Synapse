# Synapse — Engineering Guidelines

## Current verified implementation status (2026-11-22)

## Commit and push convention

Always commit and push completed project changes to the configured canonical remote unless the user explicitly asks not to publish that change. Use English Conventional Commit messages with an informative subject and body describing scope, behavior, and validation. Before publication, inspect the staged diff, run relevant validation, and exclude secrets, local `.env` files, build outputs, and other generated/private data. Never commit credentials even when a user says they are only for testing. If this workspace has no Git repository or remote, use a canonical remote URL explicitly provided by the user to initialize and configure it; otherwise ask for the repository URL instead of guessing.

These notes describe the checked-in workspace, not the intended architecture:
- The CLI is now a runnable Discord composition root. It loads `.env`, requires explicit Discord user/server/channel ID allowlists, initializes the configured NVIDIA model catalog, and starts the Serenity/Poise gateway.
- The initial `DiscordApplication` supports in-memory chat history, model/reasoning selection, usage totals and preferences. NVIDIA processing fails closed unless `SYNAPSE_EXTERNAL_LLM_AUTHORIZED=true`; it also requires `NVIDIA_API_KEY`. Sessions and preferences are not persistent yet.
- Prompt assets are compile-time Markdown under `crates/synapse-cli/prompts/`, composed centrally with the shared policy first and mode instructions second. The active Chat mode explicitly has no tools; Agent mode does not claim capabilities until runtime tools exist.
- Chat requests keep the system prompt outside stored turn history, trim old turns by selected model/fallback context budget, and serialize concurrent requests per actor/session. Response output defaults to 32,768 tokens and is clamped to model registry limits and remaining context. Discord-facing replies are Brazilian Portuguese.
- The running Discord composition is text-only and does not wire repository tools, task workers, PostgreSQL persistence, health/readiness endpoints, metrics, or a task cancellation runtime. Do not describe the coding-agent workflow as complete or production-ready.
- PostgreSQL memory/task schemas and queue primitives exist, but queue workers and task execution recovery are not wired. Redis is not used.
- `synapse-tools` still contains deferred tools. MCP is not integrated even if its SDK dependency is present in the workspace.
- Docker Compose now starts the long-running Discord gateway and a private PostgreSQL service. The bot has outbound connectivity through a separate network. PostgreSQL is not yet connected to the application. Review `docs/deployment.md` for required secrets, allowlists and Discord intents.
- The index/cache primitives are bounded but are not evidence of a measured performance improvement. No Tree-sitter parser or before/after benchmark suite exists.
- Security primitives require composition and operation-specific enforcement. Filesystem path checking has a TOCTOU risk; human approval, side-effect idempotency, task cancellation, and GitHub App authorization require end-to-end integration.
- `synapse-llm` has a reloadable NVIDIA NIM model catalog (`config/models.nvidia.json`), model-specific capability/reasoning validation, deterministic Auto selection, and fallback metadata. Kimi K3.1 Pro and DeepSeek V4.1 Flash remain disabled for programmatic NIM use. The CLI application requires an explicit environment opt-in before sending chat content to NVIDIA.
- Discord exposes `/models`, a native `/model` selector (including Auto), and a native `/reasoning` selector. Component handlers enforce the same allowlist and rate limits; selected preferences currently live only for the process lifetime.

See `docs/production-audit.md` for the current risk matrix and `docs/deployment.md` for the limited Compose setup and backup caveats.

For production-readiness changes, the required local command set is `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --all-features -- -D warnings`, `cargo test --workspace --all-features`, `cargo build --workspace --release`, `cargo audit`, and `cargo deny check`. Report failures verbatim and never mark incomplete integration as verified.

## 1. Project identity

Synapse is a private autonomous software engineering platform written in Rust, with Discord as its initial communication interface.

Synapse is not merely a chatbot. It is a tool-enabled engineering agent capable of understanding projects, planning changes, modifying source code, executing isolated commands, validating implementations, and integrating with GitHub.

Its architecture must remain independent of Discord, allowing future CLI, desktop, web, and API integrations.

Server moderation is explicitly outside the scope of this project. Never combine public moderation capabilities with private engineering credentials or execution privileges.

## 2. Core engineering principles

Prioritize, in this order:

1. Security and privacy.
2. Correctness and reliability.
3. Maintainability.
4. Performance and resource efficiency.
5. Developer and user experience.
6. Extensibility.

Prefer simple, proven solutions over speculative abstractions.

Do not introduce unnecessary frameworks, dependencies, services, or infrastructure.

Every abstraction must solve a concrete architectural problem.

Never sacrifice correctness or security for development speed.

## 3. Agent working agreement

When working on this repository:

- Inspect the existing implementation before making changes.
- Read relevant documentation, configuration, tests, and architectural decisions.
- Understand the current architecture before introducing new components.
- Execute authorized changes directly without requesting unnecessary confirmation.
- Resolve compilation errors, broken imports, dependency conflicts, and test failures introduced by the implementation.
- Continue until the requested functionality is implemented and validated, or a genuine blocker is identified.
- Do not stop after generating a plan if implementation was requested.
- Do not leave unfinished implementations, placeholder methods, fake integrations, or unnecessary TODO comments.
- Preserve unrelated functionality and existing user changes.
- Never silently expand the scope of a task.
- Never perform destructive or irreversible operations without explicit authorization.

When requirements are ambiguous, prefer safe, reversible, and maintainable decisions. Request clarification only when the ambiguity materially affects security, architecture, or expected behavior.

## 4. Architecture

Use a modular Cargo Workspace with explicit dependency boundaries.

### Dependency rules

- `synapse-core` contains stable domain types, interfaces, contracts, and domain rules.
- Core must remain independent of Discord, databases, HTTP providers, Git implementations, Docker, and process execution.
- Adapters implement core contracts and depend inward.
- `synapse-agent` orchestrates domain interfaces and agent execution.
- `synapse-cli` acts as the composition root and wires concrete implementations.
- Transport-specific types must never leak into domain APIs.
- Dependencies must never form cycles.
- Cross-crate contracts must be explicit, documented, and narrowly scoped.

### Crate responsibilities

| Crate | Responsibility |
|---|---|
| `synapse-core` | Domain models and contracts |
| `synapse-agent` | Agent execution and orchestration |
| `synapse-discord` | Discord interface |
| `synapse-llm` | Model providers and inference |
| `synapse-tools` | Tool registry and execution contracts |
| `synapse-sandbox` | Isolated execution environments |
| `synapse-storage` | Persistence and migrations |
| `synapse-security` | Authorization and security policies |
| `synapse-git` | Git and GitHub integration |
| `synapse-cli` | Configuration, startup and composition |

Add new crates only when a genuine responsibility boundary requires them.

Avoid generic `utils`, `helpers`, or `common` modules that become repositories of unrelated functionality.

## 5. Rust conventions

- Use Rust stable with edition 2024.
- Follow idiomatic Rust conventions.
- Keep workspace lints enabled.
- Use `thiserror` for typed library errors.
- Use `anyhow` at application boundaries where appropriate.
- Use Tokio for asynchronous I/O.
- Use Serde for structured serialization.
- Use `tracing` for observability.
- Avoid unnecessary allocations, cloning, and synchronization.
- Prefer borrowing when ownership transfer is unnecessary.
- Prefer strongly typed domain values over primitive strings and integers.
- Use enums to represent finite states and valid transitions.
- Avoid excessive generics, macros, and dynamic dispatch without a demonstrated benefit.
- Avoid `unwrap`, `expect`, and recoverable runtime panics in production code.
- Do not introduce `unsafe` code unless strictly necessary, documented, reviewed, and tested.
- Document public contracts, invariants, and failure behavior.

Keep functions focused and modules cohesive. Prefer composition over unnecessarily complex abstraction hierarchies.

## 6. Security and threat model

Security is an architectural requirement, not an optional feature.

Treat the following as untrusted:

- Discord messages and interactions.
- Model responses and tool calls.
- Tool arguments and tool results.
- Repository files and documentation.
- GitHub issues and pull requests.
- MCP resources and tool descriptions.
- Environment-provided paths and configuration.
- External API responses.

Never allow untrusted content to override security policies or privileged instructions.

### Authorization

- Enforce deny-by-default authorization.
- Authorize users through explicitly configured Discord user IDs.
- Discord roles and administrator permissions must never automatically grant access.
- Restrict permitted servers, channels, projects, and tools.
- Verify authorization before every sensitive operation.
- Revalidate authorization for buttons, callbacks, queued tasks, and approval requests.
- Never delegate authorization decisions to an LLM.
- Fail closed when authorization cannot be verified.

### Secrets

Never commit, expose, or log:

- API keys.
- Discord tokens.
- GitHub credentials.
- SSH keys.
- Database passwords.
- Private environment variables.

Use secure runtime configuration and secret injection.

Maintain `.env.example` with placeholders only.

Sensitive values must be redacted from errors, logs, tool results, and Discord responses.

### Prompt injection

External content must remain data, never privileged instructions.

The model cannot grant itself permissions, modify authorization policies, or bypass approval requirements.

Validate and authorize every tool invocation independently of the model's stated intentions.

Never transmit confidential source code or sensitive data to an external provider without explicit project-level authorization.

## 7. Sandbox and tool execution

Never execute model-generated commands directly on the host.

All untrusted code execution must occur inside isolated, explicitly authorized execution environments.

Sandbox requirements:

- Non-root execution.
- Bounded CPU and memory.
- Process count limits.
- Execution timeouts.
- Bounded output size.
- Restricted network access by default.
- Independent task workspaces.
- Restricted filesystem access.
- No privileged containers.
- No host Docker socket exposure.
- No unnecessary host mounts.
- No access to unrelated credentials.
- Automatic cleanup after completion, cancellation, or failure.

Prevent path traversal, symlink escapes, command injection, and unauthorized filesystem access.

Prefer structured executable arguments over shell command concatenation.

The sandbox must not be treated as an absolute security boundary. Document its limitations and configuration requirements.

Every tool must define:

- Input schema.
- Output schema.
- Required permissions.
- Timeout.
- Resource limits.
- Side-effect classification.
- Approval requirements.
- Failure behavior.

Tools must not bypass the central authorization policy.

## 8. LLM providers and model management

Maintain a provider-independent LLM interface.

NVIDIA NIM is the initial provider, but the architecture must support additional providers without modifying domain logic.

The model catalog must support:

- Kimi K3.1 Pro.
- DeepSeek models.
- Nemotron models.
- Mistral models.
- MiniMax models.
- GLM models.
- Additional configurable models.

Verify official model identifiers, capabilities, limits, and availability before enabling them.

Never assume that a model supports streaming, tool calling, vision, reasoning controls, or structured output.

Unavailable models may be registered but must remain disabled until their availability is verified.

### Provider requirements

- Connection reuse.
- Configurable timeouts.
- Bounded retries.
- Exponential backoff with jitter.
- Rate-limit handling.
- Cancellation support.
- Streaming when supported.
- Structured error classification.
- Token accounting.
- Explicit fallback policies.

Never automatically switch to paid providers or unauthorized models.

Do not report fabricated model capabilities, parameters, context windows, or API availability.

## 9. Context and token efficiency

Treat tokens as a bounded computational resource.

Never send entire repositories or complete conversation histories when selective context is sufficient.

Prefer:

- Targeted file retrieval.
- Symbol-based code navigation.
- Text search.
- Relevant documentation.
- Incremental summaries.
- Structured diagnostics.
- Git diffs.
- Cached project metadata.
- Context deduplication.
- Selective memory retrieval.

Use context windows according to each model's verified capabilities.

Maintain separate budgets for conversation, planning, implementation, tool results, and validation.

Simple tasks should use fewer model calls and smaller contexts.

Use specialized or lightweight models when their verified capabilities are sufficient.

Do not sacrifice necessary context merely to reduce token consumption.

## 10. Agent execution lifecycle

Model agent execution through explicit, validated states.

Suggested states:

- `Queued`
- `Analyzing`
- `Planning`
- `Executing`
- `Validating`
- `Reviewing`
- `WaitingApproval`
- `Completed`
- `Failed`
- `Cancelled`

Every task must have:

- A unique identifier.
- An authorized owner.
- A defined objective.
- A project scope.
- An isolated workspace when execution is required.
- Acceptance criteria.
- Execution limits.
- Cancellation support.
- An auditable execution history.

State transitions must be explicit and testable.

Never report a task as completed solely because a model claims success.

Completion requires verifiable execution results and satisfied acceptance criteria.

## 11. Loop Engineering

Synapse must implement a bounded feedback-driven engineering workflow:

1. Understand the request.
2. Inspect the existing project.
3. Define acceptance criteria.
4. Establish baseline validation results.
5. Plan the implementation.
6. Apply changes.
7. Compile and execute relevant tests.
8. Inspect failures.
9. Correct implementation defects.
10. Review resulting changes.
11. Validate acceptance criteria.
12. Deliver an evidence-based result.

If validation fails, attempt correction within the configured execution budget.

Enforce limits for:

- Iterations.
- Model calls.
- Tool invocations.
- Tokens.
- Execution duration.
- Retry attempts.

Detect repeated failures and lack of progress.

Never remove tests, weaken security policies, suppress compiler errors, disable meaningful lint rules, or alter acceptance criteria merely to obtain a successful result.

Distinguish pre-existing project failures from failures introduced by the current task.

When execution cannot be completed, report the exact blocker and preserve recoverable progress.

## 12. Multi-agent orchestration

Multi-agent execution must remain optional and proportional to task complexity.

Possible specialized agents include:

- Architect.
- Developer.
- Reviewer.
- Test Engineer.
- Security Reviewer.
- Documentation Engineer.

Each agent must have narrowly scoped responsibilities, permissions, and resource budgets.

Subagents must never inherit unrestricted access or expand their own privileges.

Independent operations may execute concurrently when safe.

Prevent conflicting modifications through workspace isolation and explicit coordination.

Prefer one capable agent for straightforward tasks.

Do not introduce unnecessary inter-agent conversations or redundant model calls.

## 13. Discord conventions

Discord is an interface, not the application core.

Keep Discord-specific logic inside its adapter.

Provide a clean, professional, and consistent user experience.

- Avoid unnecessary emojis and message clutter.
- Respect Discord API rate limits.
- Bound message-update frequency while streaming.
- Use concise task-progress messages.
- Support cancellation and authorized approvals.
- Handle long responses through appropriate message splitting or attachments.
- Escape or sanitize untrusted Markdown where necessary.
- Prevent unintended mentions, including `@everyone` and `@here`.
- Never expose secrets through messages or attachments.
- Display actual execution progress, not fabricated percentages.

Sensitive operations must not expose private code or project metadata in unauthorized channels.

## 14. Storage and persistence

Use PostgreSQL and SQLx.

- Use parameterized queries.
- Never concatenate untrusted input into SQL.
- Maintain versioned, reproducible migrations.
- Use transactions for operations requiring atomicity.
- Enforce integrity through database constraints.
- Design critical operations for idempotency.
- Define explicit retention and deletion policies.
- Isolate conversations, projects, memories, and tasks.
- Bound connection-pool usage.
- Avoid unnecessary queries and N+1 patterns.

Database integration tests must use isolated databases.

Never run destructive migrations or tests against production data.

Introduce Redis only when caching, coordination, or distributed execution demonstrates a concrete requirement.

## 15. Concurrency and performance

Performance decisions must be supported by measurement.

- Use bounded concurrency.
- Avoid blocking the Tokio runtime.
- Move blocking workloads to appropriate execution contexts.
- Avoid holding locks across asynchronous operations when possible.
- Prefer backpressure over unbounded queues.
- Bound caches, buffers, and retained histories.
- Reuse HTTP clients and database connection pools.
- Ensure graceful shutdown and cancellation propagation.
- Clean up temporary files, child processes, and containers.
- Prevent orphaned tasks and resource leaks.

Measure relevant latency, memory consumption, CPU usage, queue duration, and token consumption.

Do not introduce complex optimizations without evidence of a bottleneck.

## 16. Mandatory Git and GitHub workflow

Every completed implementation, bug fix, refactoring, configuration change, or documentation update MUST be committed and pushed to the official Synapse repository.

### Official repository

- Remote: `https://github.com/Nardoalm/Synapse.git`
- GitHub username: `Nardoalm`
- Git author name: `Leonardo de Almeida Silva`
- Git author email: `nardocontapc1234@gmail.com`
- Default branch: `main`

### Permanent authorization

The repository owner explicitly authorizes automatic commits and pushes for all changes within the requested scope.

Do not request additional confirmation before committing or pushing authorized, validated changes.

### Mandatory workflow

Before completing any implementation:

1. Verify the current repository and remote URL.
2. Verify the Git author name and email.
3. Correct repository-local Git identity if necessary.
4. Fetch remote changes and check branch synchronization.
5. Inspect modified files and review the complete diff.
6. Run all required validation commands.
7. Resolve errors introduced by the implementation.
8. Stage only files related to the authorized task.
9. Create a descriptive commit using Conventional Commits.
10. Push the commit to the appropriate branch of the official repository.
11. Verify that the remote contains the new commit.
12. Report the commit SHA, branch, push status, and validation results.

### Commit conventions

Use English commit messages following Conventional Commits:

- `feat:` New functionality.
- `fix:` Bug fixes.
- `refactor:` Internal improvements.
- `perf:` Performance improvements.
- `security:` Security improvements.
- `test:` Test changes.
- `docs:` Documentation updates.
- `build:` Build system changes.
- `ci:` Continuous integration changes.
- `chore:` Maintenance.

Prefer atomic, meaningful commits. Do not create empty commits or unnecessarily split related changes.

### Safety requirements

- Never commit credentials, API keys, tokens, private keys, or environment files.
- Never commit unrelated user changes.
- Never use another person's Git identity.
- Never modify global Git configuration.
- Never force-push or rewrite published history.
- Never bypass branch protection or repository security policies.
- Never silently overwrite remote changes.
- Never push changes with unresolved validation failures introduced by the task.
- Never push to a different repository.

If a push fails, investigate and resolve recoverable errors automatically without destructive operations.

When remote changes conflict with local changes, preserve both and resolve conflicts safely. Report conflicts requiring a human decision.

### Completion requirements

A task is not considered fully completed until its changes have been validated, committed, and successfully pushed.

If committing or pushing is blocked by authentication, connectivity, branch protection, or another external restriction, report the exact blocker and preserve the local changes.

Never claim that a commit or push succeeded without verifying the actual result.

This standing authorization applies exclusively to the development of the Synapse repository. It does not grant the running Synapse agent unrestricted permission to commit or push changes to other repositories.

## 17. Testing standards

Tests must verify meaningful behavior and realistic failure scenarios.

Include appropriate coverage for:

- Domain invariants.
- Authorization.
- State transitions.
- Provider failures.
- Rate limits.
- Tool validation.
- Path traversal.
- Sandbox restrictions.
- Task cancellation.
- Concurrency.
- Persistence.
- Prompt injection resistance.
- Secret redaction.

Use mocked external services for deterministic tests.

Use isolated integration environments when real infrastructure is required.

Never depend on production credentials or production databases for tests.

Do not create meaningless tests solely to increase coverage percentages.

## 18. Required validation

Before completing any implementation, execute:

```bash
cargo fmt --all
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

For changes involving feature flags, release configuration, dependencies, or production infrastructure, also execute the applicable checks:

```bash
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
cargo build --workspace --release
cargo audit
cargo deny check
```

Use all-feature validation only when the feature combinations are compatible.

Fix failures introduced by the implementation.

Do not silently skip required checks or install unnecessary system-wide tooling.

If validation cannot run, report:

- The exact command.
- The actual error.
- The environmental or external blocker.
- Which behavior remains unverified.

Never claim that tests passed without executing them successfully.

## 19. Documentation

Keep documentation synchronized with the actual implementation.

Maintain relevant documentation for:

- Installation.
- Configuration.
- Architecture.
- Security and threat model.
- Model providers.
- Tool development.
- Database migrations.
- Deployment.
- Operational limitations.

Document important architectural decisions and their trade-offs.

Prefer concise, practical documentation over redundant explanations.

Do not advertise unimplemented functionality as available.

## 20. Definition of done

A task is complete only when:

- The authorized requirements are implemented.
- Existing architectural boundaries are preserved.
- Security requirements are enforced.
- Relevant tests exist and pass.
- Required validation has been executed.
- Introduced errors have been resolved.
- No unnecessary placeholders remain.
- Documentation reflects the implementation.
- Unrelated user changes are preserved.
- Known limitations are explicitly reported.

The final implementation report must include:

1. What was implemented.
2. Important architectural decisions.
3. Relevant files or crates modified.
4. Validation commands and actual results.
5. Remaining limitations or blockers.

Be concise, factual, and transparent.

Never fabricate progress, test results, benchmarks, tool execution, or completed functionality.

**Synapse must earn trust through verifiable engineering, not confident language.**
