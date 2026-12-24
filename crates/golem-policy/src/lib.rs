//! Bezpečnostní jádro (docs/11). NEZMĚNITELNÉ: mění jen uživatel; RSI a agent sem nesmí.
//!
//! Vyhodnocení: ze všech shodných pravidel vyhrává nejpřísnější (deny > ask > allow),
//! bez shody platí `default`. Taint (nedůvěryhodný obsah v kontextu) zvedá rizikové akce na ask.
//! `project`: pravidla projektu `.golem/policy.toml`, která smí jen zpřísňovat.
//! `matcher`: glob/regex matcher pravidel s proměnnými ${project}/${golem}/${home} (F1).

pub mod matcher;
pub mod project;

pub use matcher::{PolicyMatcher, load_policy, load_policy_from, normalize_path};

use golem_types::{Decision, PermissionMode, Risk};
use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Allow,
    Ask,
    Deny,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Rule {
    pub id: String,
    /// Regex/alternace jmen nástrojů, např. `read|grep|glob` nebo `lsp_*`.
    #[serde(default)]
    pub tool: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub command_regex: Option<String>,
    #[serde(default)]
    pub arg_regex: Option<String>,
    pub action: Action,
    #[serde(default)]
    pub modes_allow: Vec<String>,
    #[serde(default)]
    pub when_tainted: bool,
    #[serde(default)]
    pub taints: bool,
    #[serde(default)]
    pub risk: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PolicyFile {
    pub version: u32,
    pub default: Action,
    #[serde(default, rename = "rule")]
    pub rules: Vec<Rule>,
}

/// Kontext jednoho volání nástroje pro vyhodnocení.
#[derive(Debug, Clone)]
pub struct CallContext<'a> {
    pub tool: &'a str,
    pub args: &'a serde_json::Value,
    pub mode: PermissionMode,
    pub tainted: bool,
}

/// Matcher pravidla – oddělený trait, aby šel testovat a nahradit (F1: globset + regex).
pub trait RuleMatcher {
    fn matches(&self, rule: &Rule, call: &CallContext<'_>) -> bool;
}

pub struct PolicyEngine<M: RuleMatcher> {
    pub policy: PolicyFile,
    /// Pravidla projektu; smí jen zpřísnit (viz [`project`]).
    pub project: Option<PolicyFile>,
    pub matcher: M,
}

impl<M: RuleMatcher> PolicyEngine<M> {
    /// Výchozí politika zpřísněná pravidly projektu.
    pub fn evaluate(&self, call: &CallContext<'_>) -> Decision {
        let core = self.evaluate_core(call);
        let Some(project) = &self.project else {
            return core;
        };
        let verdict = self.verdict(&project.rules, call);
        let project = match verdict {
            Some((Action::Allow, _)) => return core,
            None if project.default == Action::Deny
                && self.verdict(&self.policy.rules, call).is_none() =>
            {
                Decision::Deny {
                    reason: format!("{}ostatní akce jsou zakázané", project::REASON_PREFIX),
                }
            }
            None => return core,
            some => decision(some, project.default),
        };
        match (core, project) {
            (Decision::Deny { reason }, _) => Decision::Deny { reason },
            // Důvod dá projekt: je výslovný, kdežto výchozí dotaz smí nahradit trvalý souhlas.
            (Decision::Ask { risk: a, .. }, Decision::Ask { reason, risk: b }) => Decision::Ask {
                reason,
                risk: a.max(b),
            },
            (_, project) => project,
        }
    }

    /// Jen výchozí politika, bez pravidel projektu.
    pub fn evaluate_core(&self, call: &CallContext<'_>) -> Decision {
        decision(
            self.verdict(&self.policy.rules, call),
            self.policy.default,
        )
    }

    /// Nejpřísnější shodné pravidlo; `None` = žádné se neshoduje.
    fn verdict<'r>(&self, rules: &'r [Rule], call: &CallContext<'_>) -> Option<(Action, &'r Rule)> {
        let mut verdict: Option<(Action, &Rule)> = None;
        for rule in rules {
            if rule.when_tainted && !call.tainted {
                continue;
            }
            if !self.matcher.matches(rule, call) {
                continue;
            }
            let mut action = rule.action;
            if action == Action::Ask
                && rule
                    .modes_allow
                    .iter()
                    .any(|m| mode_name(call.mode) == m.as_str())
            {
                action = Action::Allow;
            }
            if verdict.is_none_or(|(a, _)| action > a) {
                verdict = Some((action, rule));
            }
        }
        verdict
    }
}

fn decision(verdict: Option<(Action, &Rule)>, default: Action) -> Decision {
    match verdict {
        Some((Action::Deny, r)) => Decision::Deny {
            reason: r.reason.clone().unwrap_or_else(|| r.id.clone()),
        },
        Some((Action::Ask, r)) => Decision::Ask {
            reason: r.reason.clone().unwrap_or_else(|| r.id.clone()),
            risk: parse_risk(r.risk.as_deref()),
        },
        Some((Action::Allow, _)) => Decision::Allow,
        None => match default {
            Action::Allow => Decision::Allow,
            Action::Ask => Decision::Ask {
                reason: "výchozí pravidlo".into(),
                risk: Risk::Medium,
            },
            Action::Deny => Decision::Deny {
                reason: "výchozí pravidlo".into(),
            },
        },
    }
}

/// Jméno režimu tak, jak ho píše `modes_allow` v policy.
pub fn mode_name(mode: PermissionMode) -> &'static str {
    match mode {
        PermissionMode::Ask => "ask",
        PermissionMode::AcceptEdits => "accept-edits",
        PermissionMode::Plan => "plan",
        PermissionMode::Auto => "auto",
        PermissionMode::SandboxYolo => "sandbox-yolo",
    }
}

fn parse_risk(s: Option<&str>) -> Risk {
    match s {
        Some("none") => Risk::None,
        Some("low") => Risk::Low,
        Some("high") => Risk::High,
        Some("critical") => Risk::Critical,
        _ => Risk::Medium,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Testovací matcher: shoda podle přesného jména nástroje v alternaci.
    struct NameMatcher;
    impl RuleMatcher for NameMatcher {
        fn matches(&self, rule: &Rule, call: &CallContext<'_>) -> bool {
            rule.tool
                .as_deref()
                .is_none_or(|t| t.split('|').any(|x| x == call.tool))
        }
    }

    #[test]
    fn strictest_rule_wins_and_policy_file_parses() {
        let src = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../config/policy/default.toml"
        ))
        .unwrap();
        let policy: PolicyFile = toml::from_str(&src).unwrap();
        let engine = PolicyEngine {
            policy,
            project: None,
            matcher: NameMatcher,
        };
        let args = serde_json::json!({});
        let call = CallContext {
            tool: "shell",
            args: &args,
            mode: PermissionMode::Ask,
            tainted: false,
        };
        // shell má allow (readonly, jen v jiných režimech → ask), ask (destructive) i deny (disable-audit) → deny vyhraje
        assert!(matches!(engine.evaluate(&call), Decision::Deny { .. }));
    }
}
