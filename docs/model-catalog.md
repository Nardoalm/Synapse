# NVIDIA NIM model catalog

Catalog reviewed against NVIDIA Build on 2026-11-21. The shipped JSON is `config/models.nvidia.json`. Names and identifiers below follow NVIDIA's endpoint examples; context sizes refer to NVIDIA-hosted endpoint specifications where those differ from model-card maxima.

## Runtime behavior

- The registry loads an externally supplied catalog from `SYNAPSE_MODEL_CATALOG`; when unset, it loads the bundled catalog. Call `ModelRegistry::load_file` again to apply an edited file without rebuilding. Invalid reloads leave the existing in-memory catalog untouched.
- Requests always use NVIDIA's `https://integrate.api.nvidia.com/v1/chat/completions` endpoint. Catalog data cannot override the endpoint or select a paid third-party provider. Only catalog entries marked programmatically available, enabled, and authorized can run.
- NVIDIA does not publish fixed per-model requests-per-minute/token-per-minute ceilings for these API trial endpoints. Both values are `null` in the catalog; account and trial quotas still apply. A 429 is surfaced and may trigger the explicitly configured fallback chain.
- Kimi K3.1 Pro is retained but disabled because NVIDIA's page says programmatic API access is not yet available. DeepSeek V4.1 Flash is retained but disabled because NVIDIA marks its free hosted endpoint deprecated and currently lists no partner endpoint; downloaded/self-hosted deployment is not silently configured.
- Reasoning controls are validated before network I/O and are serialized only using each model's documented API field. Models that reason but have no documented selectable setting expose no `/reasoning` choices.
- `/model` and `/reasoning` render native Discord string select menus. Interactions are re-authorized by the adapter and the application boundary must validate the selected model and reasoning preference again.
- Auto ranks enabled models by request category and simple complexity cues. It requires tool support if the request has tools. A transient transport/timeout/429/5xx failure may try only the selected model's authorized, enabled NVIDIA fallback IDs. The agent report records and tells the user when a fallback was used.

## Privacy gate

The Discord application contract defaults external data authorization to denied. Before any inference call, the application must provide an explicit user/project authorization and confirm that the NVIDIA service terms are compatible with that data. Confidential and secret classifications are rejected without both flags. Credential-like patterns are rejected under the same rule. This is a backend guard; a model cannot grant consent. NVIDIA's hosted trial warns that prompts and outputs may be recorded for service improvement, so private repositories must not be sent under a trial account unless the data owner has explicitly approved that processing and it is allowed by applicable provider terms.

This workspace has no production `DiscordApplication` composition yet. Therefore the shipped adapter default denies external processing until a concrete application implements the authorization lookup; this is intentional fail-closed behavior.

## Catalog entries

| Display name | API model ID | NIM context | Programmatic NIM endpoint | Notes |
| --- | --- | ---: | --- | --- |
| Kimi K3.1 Pro | `moonshotai/kimi-k3.1-pro` | 1,048,576 | Disabled | Preview/playground only for API access currently. |
| Nemotron 3 Ultra 550B A55B | `nvidia/nemotron-3-ultra-550b-a55b` | 1,000,000 | Enabled | Text, tools, streaming, thinking toggle. |
| Mistral Large 4 | `mistralai/mistral-large-4-1t-a52b` | 262,144 | Enabled | Text/images, tools, stream; `reasoning_effort=high`. |
| DeepSeek V4.1 Flash | `deepseek-ai/deepseek-v4.1-flash` | 1,000,000 | Disabled | Hosted free endpoint deprecated; do not fall through to paid providers. |
| GLM 5.3 Flash | `z-ai/glm-5.3-flash` | 1,048,576 | Enabled | Text/images, tools; effort `low`, `high`, `max`. |
| Nemotron 3.5 Super VL 120B A12B | `nvidia/nemotron-3.5-super-vl-120b-a12b` | 262,144 | Enabled | Text/images/video, tools; reasoning `none`, `low`, `high`. |
| MiniMax M3.1 Flash | `minimaxai/minimax-m3.1-flash` | 262,144 | Enabled | Text/images/video, tools; template effort `low`, `medium`, `high`, `xhigh`, `max`. |
| Laguna XS 2.1 | `poolside/laguna-xs-2.1` | 262,144 | Enabled | Text only. NIM API schema does not document a tools or reasoning-control parameter, so both are disabled in the adapter. |
| Gemma 4 31B | `google/gemma-4-31b-it` | 262,144 | Enabled | Text/images/video; endpoint API page does not document a tools parameter. |
| Step 5 Preview | `stepfun-ai/step-5-preview` | 1,000,000 | Enabled | Text/images, tools and streaming. |
| Nemotron 3.5 Lightning 30B A3B | `nvidia/nemotron-3.5-lightning-30b-a3b` | 1,000,000 | Enabled | Text, streaming; hosted API schema does not document tool definitions. |
| Nemotron 3.5 Bolt E4B | `nvidia/nemotron-3.5-bolt-e4b` | 65,536 | Enabled | Text, tools, streaming; thinking toggle. |

For enabled entries, “enabled” reflects the currently documented NVIDIA-hosted programmatic endpoint. It is not a guarantee of account quota, uptime, or zero cost after a trial allowance. The registry never picks partner vendors automatically.

## Official source pages

- [Kimi K3.1 Pro](https://build.nvidia.com/moonshotai/kimi-k3_1-pro) and [API reference](https://build.nvidia.com/moonshotai/kimi-k3_1-pro/apireference)
- [Nemotron 3 Ultra 550B A55B](https://build.nvidia.com/nvidia/nemotron-3-ultra-550b-a55b)
- [Mistral Large 4](https://build.nvidia.com/mistralai/mistral-large-4-1t-a52b)
- [DeepSeek V4.1 Flash](https://build.nvidia.com/deepseek-ai/deepseek-v4.1-flash)
- [GLM 5.3 Flash](https://build.nvidia.com/z-ai/glm-5-3-flash)
- [Nemotron 3.5 Super VL 120B A12B](https://build.nvidia.com/nvidia/nemotron-3.5-super-vl-120b-a12b)
- [MiniMax M3.1 Flash](https://build.nvidia.com/minimaxai/minimax-m3.1-flash)
- [Laguna XS 2.1](https://build.nvidia.com/poolside/laguna-xs-2.1)
- [Gemma 4 31B IT](https://build.nvidia.com/google/gemma-4-31b-it)
- [Step 5 Preview](https://build.nvidia.com/stepfun-ai/step-5-preview)
- [Nemotron 3.5 Lightning 30B A3B](https://build.nvidia.com/nvidia/nemotron-3.5-lightning-30b-a3b)
- [Nemotron 3.5 Bolt E4B](https://build.nvidia.com/nvidia/nemotron-3.5-bolt-e4b)
