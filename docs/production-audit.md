# Production readiness audit

Audit date: 2026-11-21. This records implementation evidence, not an assurance certification.

## Summary

**Not approved for production deployment.** The CLI now composes and runs the Discord gateway with explicit ID allowlists and optional NVIDIA text chat. It still lacks a durable worker runtime, health server, metrics exporter, PostgreSQL application persistence, and end-to-end coding-tool workflow.

## Findings

### Critical blockers

- CLI now starts a concrete in-memory `DiscordApplication`. Sessions, preferences and usage totals reset on restart; database storage, task buttons, streaming edits, and task routes are not composed.
- No live Discord login was performed during this change. A fresh token and explicit IDs are required in `.env`; exposed Discord/NVIDIA credentials were cleared from the local file and must be rotated before use.
- Tool registrations include deferred operations. MCP has a dependency entry but no connected MCP client/registry integration.
- Task persistence exists, but there is no worker loop consuming claims, coordinating cancellation with execution, or restoring agent state from checkpoints.
- Docker sandbox invokes a command in a configured image with workspace mounted writable. This is a useful boundary, not a hardened hostile-code VM. Docker daemon access remains a privileged host trust boundary; container escape resistance is not established by tests.

### High risks

- `safe_path` is subject to TOCTOU races between path validation and file operations. Use directory handles/openat-style resolution before hostile concurrent workspace writes.
- Human approval primitives are not consistently wired to Git commits, PR creation, external tool calls, or task buttons. GitHub App credentials are not implemented.
- Queue lease recovery permits at-least-once task execution. Enqueue idempotency does not make arbitrary external side effects exactly once.
- Prompt injection defenses rely on labeling/content discipline; untrusted repository/tool output must never be treated as trusted instructions. No adversarial end-to-end prompt injection suite exists.
- Secrets are excluded from example config and logs should avoid content, but no central secret manager or systematic response redaction pipeline is wired. External inference remains deny-by-default and requires `SYNAPSE_EXTERNAL_LLM_AUTHORIZED=true` after reviewing provider terms.

### Medium risks / missing operations

- No HTTP health/readiness endpoint, metrics exporter, CPU/RAM telemetry, structured task metrics, or graceful application shutdown coordinator.
- PostgreSQL pool is bounded only by caller-provided max connections; production pool sizing/timeouts are not centrally configured.
- Backup helper is local-only, not encrypted/off-host, and has no restore drill. Compose database image uses a major tag, not a digest pin.
- CI workflow is present. Formatting, Clippy, workspace tests, and release build passed locally; `cargo audit` and `cargo deny check` remain blocked by the advisories and license/duplicate dependency findings detailed in the validation report. Security scanners depend on current advisory feeds and must be reviewed on CI.
- No reproducible before/after performance benchmark suite. The workspace index is not fully connected to the registered search tools; no Tree-sitter parsing is implemented.

## Security review matrix

| Area | Evidence / status |
| --- | --- |
| Unauthorized Discord user | Policy check exists in adapter and security unit tests; no live Discord end-to-end test. |
| Project/session isolation | Storage query scopes by owner and project; PostgreSQL integration tests unavailable. |
| Credential exposure | Secret wrapper and mock checks exist in separate crates; no end-to-end log/response canary audit. |
| Prompt injection | Untrusted content is documented; no comprehensive adversarial evaluation. |
| Git protected branch | Local checks and tests exist; GitHub PR and identity approval flows are incomplete. |
| Sandbox escape | No escape test executed. Docker daemon is trusted and host mount/cgroups configuration needs deployment review. |
| Agent infinite loop | Step/time limits exist in executor and loop-engine; token accounting in loop-engine is incomplete. |
| Race conditions | Queue claim uses transaction/advisory lock; no multi-worker PostgreSQL race integration test. Filesystem TOCTOU remains. |
| Resource leaks | No long-running load/leak test; client reuse and bounded pools are present in some crates. |
| Recovery/cancellation | Queue lease/checkpoint primitives exist; no integrated worker/restart/cancel tests. |

## Required before production

Wire and run the real application composition; enforce backend authorization on every route and tool; implement worker/task cancellation and idempotent side effects; bind approvals to actor/action/parameters; harden filesystem path operations; isolate untrusted code beyond a shared Docker daemon threat model; add operational endpoints, graceful shutdown, secret manager integration, off-site backup/restore drills, and PostgreSQL multi-worker integration/security tests. Pin deploy images and run the complete CI/security suite on each release.

## Validation run (2026-11-21)

| Command | Result |
| --- | --- |
| `cargo fmt --all --check` | Passed. |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | Passed after updating the `git2` API usage for 0.21. |
| `cargo test --workspace --all-features` | Passed: 30 unit tests across workspace crates; no live database, Discord, GitHub, or Docker integration environment was exercised. |
| `cargo build --workspace --release` | Passed. |
| `cargo audit` | Failed: 9 advisory findings. Vulnerabilities include `rustls 0.22.4` and `rustls-webpki 0.102.8` (pulled by Serenity 0.12.5 / Tungstenite and blocked by their version constraints), `libsqlite3-sys 0.30.1`, and `rsa 0.9.10`; unmaintained warnings include `chrono 0.4.45` (also used by SQLx, Octocrab, Serenity) and `derivative 2.2.0`. `git2` was upgraded to 0.21.0 to clear its reported advisories. |
| `cargo deny check` | Failed: dependency advisories remain; duplicate crate versions are reported; `CDLA-Permissive-2.0` is not in the explicit license allow-list. The workspace package metadata now uses `LicenseRef-Proprietary` rather than the invalid `UNLICENSED` token. Do not add a third-party license to the allow-list without a license review. |
| `docker compose config --quiet` | Passed with a temporary placeholder `POSTGRES_PASSWORD`; no Docker daemon or service integration tests were run. |

The required Cargo unit checks are green, but security/dependency policy checks are not. The existing unit tests cover selected authorization, path traversal, approval, Git identity, and mocked LLM cases; they are not substitutes for the missing isolation, integration, and adversarial tests listed above.

## Discord composition follow-up (2026-11-21)

- `cargo fmt --all --check`, workspace Clippy with `-D warnings`, and `cargo test --workspace --all-features` passed after wiring the Discord application. The latest workspace run passed 42 tests, including explicit allowlist parsing and deny-by-default external model processing.
- `docker compose config --quiet` passed with temporary non-secret token and ID values. No live Discord login was attempted because the exposed bot token was cleared and must be rotated, and the operator must provide the intended authorized Discord IDs.
- Docker image build result is recorded in the implementation handoff; no bot container was started in the absence of fresh credentials and explicit allowlist IDs.

## Prompt and context refactor follow-up (2026-11-22)

- The active Chat prompt and shared policy are embedded from Markdown under `crates/synapse-cli/prompts/`; the Agent prompt is a future-mode contract and does not imply tools are connected.
- System instructions are rebuilt first on every request and are never kept in, or removed by trimming, conversation history. Per-actor/per-conversation locks serialize concurrent turns; successful requests retain only the bounded chronological context that was sent.
- Output tokens default to 32,768, are configurable through `SYNAPSE_MAX_OUTPUT_TOKENS`, and are clamped to known model/fallback output limits and context room. Reasoning remains model-validated; generic temperature is omitted.
- All four requested validations passed: `cargo fmt --all`, `cargo check --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test --workspace` (48 tests). No live NVIDIA request or Discord login was performed.
