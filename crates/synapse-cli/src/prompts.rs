//! Compile-time prompt assets and deterministic prompt composition.

const MAIN_PROMPT: &str = include_str!("../prompts/main.md");
const CHAT_PROMPT: &str = include_str!("../prompts/chat.md");
const AGENT_PROMPT: &str = include_str!("../prompts/agent.md");

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PromptMode {
    Chat,
    // Prepared for real tool-backed execution; never active in the current chat runtime.
    #[allow(dead_code)]
    Agent,
}

pub(crate) struct PromptComposer;

impl PromptComposer {
    /// Composes prompts in a stable order: shared policy first, mode contract second.
    pub(crate) fn compose(mode: PromptMode) -> String {
        let mode_prompt = match mode {
            PromptMode::Chat => CHAT_PROMPT,
            PromptMode::Agent => AGENT_PROMPT,
        };
        format!("{}\n\n{}", MAIN_PROMPT.trim(), mode_prompt.trim())
    }
}

#[cfg(test)]
mod tests {
    use super::{PromptComposer, PromptMode};

    #[test]
    fn chat_prompt_has_stable_policy_first_order_and_discloses_missing_tools() {
        let prompt = PromptComposer::compose(PromptMode::Chat);
        assert!(prompt.starts_with("# Identidade e regras permanentes do Synapse"));
        assert!(prompt.contains("Responda sempre em português brasileiro"));
        assert!(prompt.contains("não possui ferramentas de repositório"));
        assert!(!prompt.contains("Modo Agent"));
    }

    #[test]
    fn agent_prompt_does_not_claim_to_supply_tools() {
        let prompt = PromptComposer::compose(PromptMode::Agent);
        assert!(prompt.starts_with("# Identidade e regras permanentes do Synapse"));
        assert!(prompt.contains("não simule trabalho"));
        assert!(prompt.contains("não concede ferramentas nem permissões"));
    }
}
