//! Model choice per agent (track B3-chat): the composer's model picker and
//! what a run sends. Stored like the original, globally, in app settings:
//! `agentModels[agentId] = {model, reasoning, serviceTier}`, with the top-level
//! `model` mirroring the current agent's choice for older readers.

use crate::settings::AppConfig;
use serde_json::{Map, Value, json};

/// Built-in model choices per agent (the original's fallback lists);
/// anything else is typed.
#[must_use]
pub fn models_for(agent: &str) -> &'static [&'static str] {
    match agent {
        // `claude --help` (2.1.332, 2026-11-29): "Use an alias for the latest
        // model (e.g. 'fable', 'opus', or 'sonnet') or a model's full name".
        "claude" => &["default", "fable", "opus", "sonnet", "haiku"],
        // The picker's `visibility: list` models in priority order:
        // openai/codex codex-rs/models-manager/models.json (2026-11-17).
        "codex" => &[
            "default",
            "gpt-6.2-sol",
            "gpt-6.2-astra",
            "gpt-6.1-terra",
            "gpt-6.1-sol",
            "gpt-6-astra",
            "gpt-6-sol",
            "gpt-6-luna",
            "gpt-5.6-sol",
            "gpt-5.6-terra",
            "gpt-5.6-luna",
            "gpt-5.5",
        ],
        // `-m provider/model`; ids from models.dev, the catalog OpenCode
        // 2.4.1 reads (https://models.dev/api.json, 2026-11-29).
        "opencode" => &[
            "default",
            "anthropic/claude-fable-5-2",
            "anthropic/claude-opus-5-5",
            "anthropic/claude-sonnet-5-5",
            "anthropic/claude-haiku-5-5",
            "openai/gpt-6.2-sol",
        ],
        // Gemini CLI's aliases, the same in 0.24 (installed) and 0.71.1:
        // google-gemini/gemini-cli packages/core/src/config/models.ts
        // (2026-11-24). Sent over ACP as `session/set_model`.
        "gemini" => &["default", "auto", "pro", "flash", "flash-lite"],
        // Aider's aliases in its latest release, 0.86.2 (2026-02-12):
        // MODEL_ALIASES in Aider-AI/aider aider/models.py.
        "aider" => &[
            "default", "sonnet", "opus", "haiku", "gemini", "flash", "deepseek", "r1",
        ],
        // Amp's picker selects its agent mode (`--mode`).
        "amp" => &["default", "smart", "deep", "rush"],
        // `--model provider/id`. Pi's catalog takes the providers' own ids;
        // current ones from https://models.dev/api.json (2026-11-29).
        "pi" => &[
            "default",
            "anthropic/claude-fable-5-2",
            "anthropic/claude-opus-5-5",
            "anthropic/claude-sonnet-5-5",
            "anthropic/claude-haiku-5-5",
            "openai/gpt-6.2-sol",
            "google/gemini-4-neon",
            "google/gemini-3.8-flash",
        ],
        // Tiers in https://docs.qoder.com/cli/model.md (2026-11-29);
        // `lite` was removed on 2026-09-18.
        "qoder" => &["default", "auto", "ultimate", "performance", "efficient"],
        // agy reads the label from its settings file: the labels `agy models`
        // prints (https://antigravity.google/docs/cli/headless.md) and the
        // Claude ones in its model selector (docs/models.md), 2026-11-29.
        // Gemini 4 Argon, 3.8 Flash and Claude 4.6 go on 2026-11-30.
        "antigravity" => &[
            "default",
            "Gemini 4 Neon (High)",
            "Gemini 4 Neon (Medium)",
            "Gemini 4 Neon (Low)",
            "Gemini 4 Carbon (High)",
            "Gemini 4 Carbon (Medium)",
            "Gemini 4 Carbon (Low)",
            "Gemini 4 Hydrogen (High)",
            "Gemini 4 Hydrogen (Medium)",
            "Gemini 4 Hydrogen (Low)",
            "Claude Opus 5.5 (Thinking)",
            "Claude Sonnet 5.5 (Thinking)",
        ],
        _ => &["default"],
    }
}

/// Reasoning effort values the agent accepts (empty: no picker).
#[must_use]
pub fn reasoning_for(agent: &str) -> &'static [&'static str] {
    match agent {
        // `claude --help` (2.1.332): `--effort` low, medium, high, xhigh, max.
        "claude" => &["default", "low", "medium", "high", "xhigh", "max"],
        // `supported_reasoning_levels` of the models above (models.json,
        // 2026-11-17); none lists `none` or `minimal` any more.
        "codex" => &["default", "low", "medium", "high", "xhigh", "max", "ultra"],
        // `pi --help` (0.84.3): `--thinking` off … xhigh, max.
        "pi" => &[
            "default", "off", "minimal", "low", "medium", "high", "xhigh", "max",
        ],
        _ => &[],
    }
}

/// How a reasoning value of [`reasoning_for`] reads in the UI's language;
/// the value itself is what is stored and sent (#452). A value no build
/// knows yet (a newer CLI's) shows as it is.
#[must_use]
pub fn reasoning_label(value: &str) -> String {
    use crate::i18n::{T, t};
    let key = match value {
        "default" => T::DefaultChoice,
        "off" => T::EffortOff,
        "minimal" => T::EffortMinimal,
        "low" => T::EffortLow,
        "medium" => T::EffortMedium,
        "high" => T::EffortHigh,
        "xhigh" => T::EffortXhigh,
        "max" => T::EffortMax,
        "ultra" => T::EffortUltra,
        other => return other.to_owned(),
    };
    t(key).to_owned()
}

/// The model and effort a run of `agent` uses; `None` is the agent's own
/// default.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    pub model: Option<String>,
    pub reasoning: Option<String>,
}

fn clean(v: Option<&str>) -> Option<String> {
    v.map(str::trim)
        .filter(|v| !v.is_empty() && *v != "default")
        .map(str::to_owned)
}

/// The stored choice for `agent`: its `agentModels` entry, else the
/// top-level `model` when `agent` is the configured one.
#[must_use]
pub fn selection(config: &AppConfig, agent: &str) -> Selection {
    let entry = config
        .extra
        .get("agentModels")
        .and_then(|m| m.get(agent))
        .and_then(Value::as_object);
    if let Some(entry) = entry {
        return Selection {
            model: clean(entry.get("model").and_then(Value::as_str)),
            reasoning: clean(entry.get("reasoning").and_then(Value::as_str))
                .filter(|r| reasoning_for(agent).contains(&r.as_str())),
        };
    }
    let current = config.agent_id.as_deref() == Some(agent);
    Selection {
        model: current.then(|| clean(config.model.as_deref())).flatten(),
        reasoning: None,
    }
}

/// `config` with `agent` as the agent and `sel` as its choice. Other agents'
/// entries and this entry's other keys (`serviceTier`) are kept.
#[must_use]
pub fn with_selection(config: &AppConfig, agent: &str, sel: &Selection) -> AppConfig {
    let mut next = config.clone();
    next.agent_id = Some(agent.to_owned());
    next.model = sel.model.clone();
    let mut all: Map<String, Value> = next
        .extra
        .get("agentModels")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut entry = all
        .get(agent)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    entry.insert("model".to_owned(), json!(sel.model));
    entry.insert("reasoning".to_owned(), json!(sel.reasoning));
    all.insert(agent.to_owned(), Value::Object(entry));
    next.extra
        .insert("agentModels".to_owned(), Value::Object(all));
    next
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_reasoning_value_reads_in_the_ui_language() {
        use crate::i18n::{Locale, set_locale};
        let all: Vec<&str> = ["claude", "codex", "pi"]
            .iter()
            .flat_map(|a| super::reasoning_for(a).iter().copied())
            .collect();
        set_locale(Locale::Vi);
        let vi: Vec<String> = all.iter().map(|v| super::reasoning_label(v)).collect();
        set_locale(Locale::En);
        for (v, label) in all.iter().zip(&vi) {
            assert_ne!(label, v, "{v} shows untranslated in Vietnamese");
        }
        assert_eq!(super::reasoning_label("medium"), "Medium");
        assert_eq!(super::reasoning_label("newer-level"), "newer-level");
    }

    use super::*;

    fn config(v: Value) -> AppConfig {
        serde_json::from_value(v).unwrap_or_default()
    }

    #[test]
    fn selection_reads_the_agent_entry_then_the_top_level_model() {
        let c = config(json!({
            "agentId": "claude", "model": "opus",
            "agentModels": { "codex": { "model": "gpt-5.5", "reasoning": "high" } }
        }));
        assert_eq!(
            selection(&c, "codex"),
            Selection {
                model: Some("gpt-5.5".into()),
                reasoning: Some("high".into())
            }
        );
        assert_eq!(selection(&c, "claude").model.as_deref(), Some("opus"));
        assert_eq!(selection(&c, "qwen"), Selection::default());
        let odd = config(
            json!({ "agentModels": { "claude": { "model": "default", "reasoning": "ultra" } } }),
        );
        assert_eq!(
            selection(&odd, "claude"),
            Selection::default(),
            "default is no model; claude takes no ultra effort"
        );
    }

    #[test]
    fn claude_list_has_fable() {
        let claude = models_for("claude");
        assert_eq!(
            claude[..2],
            ["default", "fable"],
            "fable right after default"
        );
        for alias in ["opus", "sonnet", "haiku"] {
            assert!(claude.contains(&alias), "{alias} kept");
        }
    }

    #[test]
    fn claude_takes_the_efforts_its_cli_lists() {
        assert_eq!(
            reasoning_for("claude"),
            ["default", "low", "medium", "high", "xhigh", "max"]
        );
        let c = config(
            json!({ "agentModels": { "claude": { "model": "fable", "reasoning": "xhigh" } } }),
        );
        assert_eq!(
            selection(&c, "claude"),
            Selection {
                model: Some("fable".into()),
                reasoning: Some("xhigh".into())
            }
        );
    }

    #[test]
    fn a_codex_effort_no_current_model_takes_falls_back_to_default() {
        for gone in ["none", "minimal"] {
            let c = config(
                json!({ "agentModels": { "codex": { "model": "gpt-6.2-sol", "reasoning": gone } } }),
            );
            assert_eq!(selection(&c, "codex").reasoning, None, "{gone}");
        }
        assert!(reasoning_for("codex").contains(&"ultra"));
    }

    #[test]
    fn every_list_starts_with_default_and_has_no_repeats() {
        for agent in [
            "claude",
            "codex",
            "opencode",
            "gemini",
            "aider",
            "amp",
            "pi",
            "qoder",
            "antigravity",
        ] {
            for list in [models_for(agent), reasoning_for(agent)] {
                if list.is_empty() {
                    continue;
                }
                assert_eq!(list[0], "default", "{agent}");
                let mut seen = list.to_vec();
                seen.sort_unstable();
                seen.dedup();
                assert_eq!(seen.len(), list.len(), "{agent}: {list:?}");
            }
        }
    }

    #[test]
    fn with_selection_keeps_other_agents_and_keys() {
        let c = config(json!({
            "agentId": "claude",
            "agentModels": {
                "claude": { "model": "opus" },
                "codex": { "model": "gpt-5.4", "serviceTier": "priority" }
            },
            "theme": "dark"
        }));
        let sel = Selection {
            model: Some("gpt-5.5".into()),
            reasoning: Some("low".into()),
        };
        let next = with_selection(&c, "codex", &sel);
        assert_eq!(next.agent_id.as_deref(), Some("codex"));
        assert_eq!(next.model.as_deref(), Some("gpt-5.5"));
        assert_eq!(
            next.extra["agentModels"],
            json!({
                "claude": { "model": "opus" },
                "codex": { "model": "gpt-5.5", "reasoning": "low", "serviceTier": "priority" }
            })
        );
        assert_eq!(selection(&next, "codex"), sel);
    }
}
