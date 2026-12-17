//! Týmy agentů (docs/04 kap. 4): pevný řetězec kroků, který řídí harness, ne model – na
//! lokálním modelu spolehlivější než nechat orchestraci na supervisoru.
//!
//! ```toml
//! # config/teams/feature.toml (projekt: .golem/teams/*.toml má přednost)
//! description = "Nová funkce: plán → implementace → testy → review"
//! [[stage]]
//! agents = ["planner"]
//! [[stage]]
//! agents = ["coder"]
//! [[stage]]
//! agents = ["tester", "reviewer"]   # víc agentů v kroku = paralelně
//! ```
//!
//! Každý agent kroku dostane úkol týmu a shrnutí všech předchozích kroků (předání = event
//! `agent.message`). Obsahuje-li tým agenta s izolací `worktree`, pracuje **celý tým v jednom
//! sdíleném worktree** (tester a reviewer vidí změny codera); na konci zůstanou změny na větvi
//! `golem/team-<jméno>-<id>` a do projektu je po kontrole přenese `subagent_merge`.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use golem_tools::{Tool, ToolContext, ToolError, ToolOutput, ToolSpec, parse_args};
use golem_types::Risk;
use serde::Deserialize;
use serde_json::json;

use crate::subagent::{
    Placement, SubagentEnv, WORKTREE_NOTE, close_worktree, prepare_worktree, run_subagent,
};
use crate::{AgentDefinition, Isolation};

/// Kolik znaků shrnutí jednoho kroku dostanou další kroky.
const HANDOFF_MAX_CHARS: usize = 3_000;
/// Kolik znaků výsledku týmu dostane hlavní agent.
const RESULT_MAX_CHARS: usize = 14_000;

#[derive(Debug, Clone)]
pub struct TeamDefinition {
    pub name: String,
    pub description: String,
    /// Kroky; agenti jednoho kroku běží paralelně.
    pub stages: Vec<Vec<String>>,
}

#[derive(Deserialize)]
struct TeamFile {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: String,
    #[serde(rename = "stage", default)]
    stages: Vec<StageDef>,
}

#[derive(Deserialize)]
struct StageDef {
    agents: Vec<String>,
}

/// Načte týmy ze složek (první složka má přednost při shodě jména); vrací i varování.
pub fn load_teams(dirs: &[PathBuf]) -> (Vec<TeamDefinition>, Vec<String>) {
    let mut teams: Vec<TeamDefinition> = Vec::new();
    let mut warnings = Vec::new();
    for dir in dirs {
        let Ok(rd) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut files: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "toml"))
            .collect();
        files.sort();
        for f in files {
            let parsed = std::fs::read_to_string(&f)
                .map_err(|e| e.to_string())
                .and_then(|t| toml::from_str::<TeamFile>(&t).map_err(|e| e.to_string()));
            let tf = match parsed {
                Ok(tf) => tf,
                Err(e) => {
                    warnings.push(format!("tým {}: {e}", f.display()));
                    continue;
                }
            };
            let name = tf.name.unwrap_or_else(|| {
                f.file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default()
            });
            let stages: Vec<Vec<String>> = tf
                .stages
                .into_iter()
                .map(|s| s.agents)
                .filter(|a| !a.is_empty())
                .collect();
            if stages.is_empty() {
                warnings.push(format!("tým {name}: žádné kroky"));
                continue;
            }
            if teams.iter().any(|t| t.name == name) {
                continue;
            }
            teams.push(TeamDefinition {
                name,
                description: tf.description,
                stages,
            });
        }
    }
    (teams, warnings)
}

fn stages_text(t: &TeamDefinition) -> String {
    t.stages
        .iter()
        .map(|s| s.join(" ∥ "))
        .collect::<Vec<_>>()
        .join(" → ")
}

/// Nástroj `team {team, prompt}`.
pub struct TeamTool {
    spec: ToolSpec,
    env: Arc<SubagentEnv>,
    teams: Vec<TeamDefinition>,
}

impl TeamTool {
    /// Jen týmy, jejichž agenty lze všechny spustit; `None` = žádný použitelný tým.
    pub fn new(env: Arc<SubagentEnv>, teams: Vec<TeamDefinition>) -> Option<Self> {
        let teams: Vec<TeamDefinition> = teams
            .into_iter()
            .filter(|t| {
                t.stages
                    .iter()
                    .flatten()
                    .all(|a| env.agents.iter().any(|d| &d.name == a && env.can_run(d)))
            })
            .collect();
        if teams.is_empty() {
            return None;
        }
        let list: Vec<String> = teams
            .iter()
            .map(|t| format!("{} ({}) – {}", t.name, stages_text(t), t.description))
            .collect();
        let names: Vec<String> = teams.iter().map(|t| t.name.clone()).collect();
        Some(Self {
            spec: ToolSpec {
                name: "team".into(),
                description: format!(
                    "Předá větší úkol týmu agentů s pevným postupem (kroky jdou za sebou, každý \
                     agent dostane úkol a výsledky předchozích kroků). Trvá déle než jeden \
                     subagent – jen pro úkoly, které ten postup opravdu potřebují. Tým, který \
                     upravuje kód, pracuje v kopii repozitáře; změny pak po kontrole přeneseš \
                     nástrojem subagent_merge. Týmy:\n{}",
                    list.join("\n")
                ),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "team": {"type": "string", "enum": names},
                        "prompt": {"type": "string", "description": "úplné zadání pro tým"}
                    },
                    "required": ["team", "prompt"]
                }),
                risk: Risk::Medium,
                read_only: false,
                taints_context: false,
                core: true,
                timeout_s: 7200,
                gpu_lease: None,
            },
            env,
            teams,
        })
    }
}

#[derive(Deserialize)]
struct TeamArgs {
    team: String,
    prompt: String,
}

async fn emit(env: &SubagentEnv, ctx: &ToolContext, kind: &str, payload: serde_json::Value) {
    let ev = golem_types::Event::draft(kind, payload);
    let ev = match &ctx.session_id {
        Some(parent) => ev.in_session(parent.clone()),
        None => ev,
    };
    if let Some(store) = &env.store {
        if let Ok(stored) = store.append(ev).await {
            env.bus.publish(stored);
        }
    } else {
        env.bus.publish(ev);
    }
}

#[async_trait]
impl Tool for TeamTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    async fn run(
        &self,
        args: serde_json::Value,
        ctx: &mut ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let a: TeamArgs = parse_args(args)?;
        let Some(team) = self.teams.iter().find(|t| t.name == a.team.trim()) else {
            let names: Vec<&str> = self.teams.iter().map(|t| t.name.as_str()).collect();
            return Ok(ToolOutput::text(
                false,
                format!(
                    "tým {:?} neexistuje; dostupné: {}",
                    a.team,
                    names.join(", ")
                ),
            ));
        };
        if a.prompt.trim().is_empty() {
            return Err(ToolError::InvalidArgs("prázdné zadání".into()));
        }
        let env = &self.env;
        let stages: Vec<Vec<AgentDefinition>> = team
            .stages
            .iter()
            .map(|s| {
                s.iter()
                    .filter_map(|n| env.agents.iter().find(|d| &d.name == n).cloned())
                    .collect()
            })
            .collect();
        let needs_worktree = stages
            .iter()
            .flatten()
            .any(|d| d.isolation == Isolation::Worktree);

        // sdílené místo práce: celý tým v jednom worktree (nebo přímo v projektu)
        let mut wt = None;
        let (shared_ctx, shared_policy, note) = if needs_worktree {
            let run_id = golem_types::SessionId::new().0;
            match prepare_worktree(env, &format!("team-{}", team.name), ctx, &run_id).await {
                Ok((run, root, cwd, policy)) => {
                    let mut c = ToolContext::new(&root);
                    c.cwd = cwd;
                    c.sandboxed = ctx.sandboxed;
                    wt = Some(run);
                    (c, policy, WORKTREE_NOTE.to_string())
                }
                Err(e) => {
                    return Ok(ToolOutput::text(
                        false,
                        format!("worktree pro tým {} nejde připravit: {e}", team.name),
                    ));
                }
            }
        } else {
            let mut c = ToolContext::new(&ctx.project_root);
            c.cwd = ctx.cwd.clone();
            c.sandboxed = ctx.sandboxed;
            c.checkpoints = ctx.checkpoints.clone();
            (c, env.policy.clone(), String::new())
        };
        emit(
            env,
            ctx,
            "team.started",
            json!({"team": team.name, "stages": team.stages,
                   "worktree": wt.as_ref().map(|w| w.branch.clone())}),
        )
        .await;

        let n = stages.len();
        let mut handoff: Vec<(usize, String, String)> = Vec::new();
        let mut all_ok = true;
        let mut tainted = false;
        for (i, stage) in stages.iter().enumerate() {
            let names: Vec<&str> = stage.iter().map(|d| d.name.as_str()).collect();
            let previous = if handoff.is_empty() {
                "(jsi první krok)".to_string()
            } else {
                handoff
                    .iter()
                    .map(|(k, agent, text)| {
                        format!(
                            "### {agent} (krok {k})\n{}",
                            golem_tools::truncate_middle(text, HANDOFF_MAX_CHARS)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n\n")
            };
            let stage_prompt = format!(
                "Pracuješ v týmu „{}“ ({}). Postup týmu: {}. Teď je krok {}/{n}: {}.\n\n\
                 Úkol týmu:\n{}\n\nVýsledky předchozích kroků (od kolegů):\n{previous}\n\n\
                 Udělej svou část podle své role; na práci kolegů navaž, neopakuj ji.",
                team.name,
                team.description,
                stages_text(team),
                i + 1,
                names.join(" ∥ "),
                a.prompt.trim(),
            );
            let runs = stage.iter().map(|d| {
                run_subagent(
                    env.clone(),
                    d.clone(),
                    stage_prompt.clone(),
                    ctx.clone(),
                    Placement::Shared {
                        ctx: Box::new(shared_ctx.clone()),
                        policy: shared_policy.clone(),
                        note: note.clone(),
                    },
                )
            });
            let outs = futures::future::join_all(runs).await;
            let next: Vec<String> = stages
                .get(i + 1)
                .map(|s| s.iter().map(|d| d.name.clone()).collect())
                .unwrap_or_else(|| vec!["main".into()]);
            for (d, out) in stage.iter().zip(outs) {
                all_ok &= out.ok;
                tainted |= out.tainted;
                let text = out.as_text();
                emit(
                    env,
                    ctx,
                    "agent.message",
                    json!({"team": team.name, "stage": i + 1, "from": d.name, "to": next,
                           "ok": out.ok, "chars": text.chars().count()}),
                )
                .await;
                handoff.push((i + 1, d.name.clone(), text));
            }
        }

        let mut report = format!(
            "Tým {} ({}) · {} · {} kroků\n",
            team.name,
            stages_text(team),
            if all_ok {
                "všechny kroky dokončeny"
            } else {
                "některé kroky neskončily úspěšně"
            },
            n
        );
        let per = (RESULT_MAX_CHARS / handoff.len().max(1)).max(1500);
        for (k, agent, text) in &handoff {
            report.push_str(&format!(
                "\n## Krok {k} – {agent}\n{}\n",
                golem_tools::truncate_middle(text, per)
            ));
        }
        if let Some(w) = &wt {
            report.push_str(&close_worktree(w, &format!("team-{}", team.name), &a.prompt).await);
        }
        emit(
            env,
            ctx,
            "team.finished",
            json!({"team": team.name, "ok": all_ok}),
        )
        .await;
        let mut out = ToolOutput::text(all_ok, report);
        out.tainted = tainted;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_repo_teams() {
        let dir = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../config/teams"));
        let (teams, warnings) = load_teams(&[dir]);
        assert!(warnings.is_empty(), "{warnings:?}");
        let feature = teams.iter().find(|t| t.name == "feature").unwrap();
        assert_eq!(feature.stages[0], vec!["planner"]);
        assert!(feature.stages.len() >= 3);
    }
}
