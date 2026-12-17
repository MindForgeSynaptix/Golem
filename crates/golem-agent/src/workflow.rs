//! Workflow engine (docs/04 kap. 11): uložitelný postup v YAML složený z kroků – volání nástroje
//! (`tool` + `args`) nebo zadání pro agenta (`agent`). Kroky běží po řadě v jedné relaci; každý
//! nástroj jde stejnou cestou jako volání modelu (hooky, policy, schvalování, audit), takže
//! workflow nemá víc práv než agent v daném režimu. Výstupy kroků jsou v šablonách
//! (`{{ steps.<id>.output }}`, `{{ inputs.x }}`, `{{ today }}`). Trvalost (stav po každém kroku,
//! pokračování po pádu) řeší volající přes `WorkflowState` (golem-cli → tabulka `tasks`).

use std::collections::BTreeMap;
use std::time::Instant;

use minijinja::{Environment, UndefinedBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{AgentRuntime, RunConfig, Session, StopReason};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workflow {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub inputs: BTreeMap<String, InputDef>,
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputDef {
    #[serde(default)]
    pub default: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub id: String,
    /// Zadání pro agenta (šablona).
    #[serde(default)]
    pub agent: Option<String>,
    /// Název nástroje a jeho argumenty (řetězce jsou šablony).
    #[serde(default)]
    pub tool: Option<String>,
    #[serde(default)]
    pub args: Option<Value>,
    /// Podmínka (šablona); prázdné, `false`, `0`, `none` = krok se přeskočí.
    #[serde(default, rename = "if")]
    pub when: Option<String>,
    /// Selhání kroku nezastaví workflow.
    #[serde(default)]
    pub continue_on_error: bool,
    /// Max. tahů agenta v kroku (jinak z běhu).
    #[serde(default)]
    pub max_turns: Option<u32>,
}

/// Výsledek kroku (ukládá se do checkpointu).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StepResult {
    pub ok: bool,
    #[serde(default)]
    pub skipped: bool,
    pub output: String,
    pub elapsed_s: f64,
}

/// Stav běhu (checkpoint): kolik kroků je hotových a jejich výsledky.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WorkflowState {
    pub next: usize,
    pub steps: BTreeMap<String, StepResult>,
    pub inputs: BTreeMap<String, String>,
    #[serde(default)]
    pub session_id: Option<String>,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 40
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !id.starts_with(|c: char| c.is_ascii_digit())
}

impl Workflow {
    /// Načte a ověří workflow z YAML.
    pub fn parse(text: &str) -> Result<Self, String> {
        let wf: Workflow = serde_saphyr::from_str(text).map_err(|e| format!("YAML: {e}"))?;
        if wf.steps.is_empty() {
            return Err("workflow nemá žádné kroky".into());
        }
        let mut seen = std::collections::HashSet::new();
        for (i, s) in wf.steps.iter().enumerate() {
            let at = format!("krok {} ({})", i + 1, s.id);
            if !valid_id(&s.id) {
                return Err(format!("{at}: id smí mít jen písmena, číslice a _ (bez číslice na začátku)"));
            }
            if !seen.insert(s.id.as_str()) {
                return Err(format!("{at}: id se opakuje"));
            }
            match (&s.agent, &s.tool) {
                (Some(_), None) if s.args.is_none() => {}
                (Some(_), None) => return Err(format!("{at}: `args` patří jen ke kroku `tool`")),
                (None, Some(_)) => {}
                _ => return Err(format!("{at}: krok má mít buď `agent`, nebo `tool`")),
            }
            if let Some(a) = &s.args
                && !a.is_object()
            {
                return Err(format!("{at}: `args` musí být mapa"));
            }
        }
        for k in wf.inputs.keys() {
            if !valid_id(k) {
                return Err(format!("vstup {k}: jen písmena, číslice a _"));
            }
        }
        Ok(wf)
    }

    /// Vstupy běhu: zadané + výchozí; neznámé a chybějící povinné jsou chyba.
    pub fn resolve_inputs(
        &self,
        given: &BTreeMap<String, String>,
    ) -> Result<BTreeMap<String, String>, String> {
        if let Some(k) = given.keys().find(|k| !self.inputs.contains_key(*k)) {
            return Err(format!(
                "neznámý vstup {k} (workflow zná: {})",
                self.inputs.keys().cloned().collect::<Vec<_>>().join(", ")
            ));
        }
        let mut out = BTreeMap::new();
        for (k, def) in &self.inputs {
            match given.get(k).or(def.default.as_ref()) {
                Some(v) => {
                    out.insert(k.clone(), v.clone());
                }
                None => return Err(format!("chybí vstup {k} (--input {k}=…)")),
            }
        }
        Ok(out)
    }
}

/// Kontext šablon: `inputs`, `steps.<id>.{output, ok, skipped}`, `today`, `now`, `project`.
pub fn template_context(state: &WorkflowState, extra: &Value) -> Value {
    let mut ctx = json!({"inputs": state.inputs, "steps": state.steps});
    if let (Some(c), Some(e)) = (ctx.as_object_mut(), extra.as_object()) {
        for (k, v) in e {
            c.insert(k.clone(), v.clone());
        }
    }
    ctx
}

/// Vyrenderuje šablonu (nedefinovaná proměnná = chyba, ne tiché prázdno).
pub fn render(template: &str, ctx: &Value) -> Result<String, String> {
    let mut env = Environment::new();
    env.set_undefined_behavior(UndefinedBehavior::Strict);
    // šablona ze souboru nesmí běh zaseknout (smyčky)
    env.set_fuel(Some(200_000));
    env.render_str(template, minijinja::Value::from(minijinja::value::Serde(ctx)))
        .map_err(|e| format!("šablona „{}“: {e}", template.chars().take(60).collect::<String>()))
}

/// Šablony ve všech řetězcích hodnoty (argumenty nástroje). Řetězec, který je celý jedním
/// výrazem (`"{{ inputs.n }}"`), se po vykreslení převede na číslo/bool, když jím je.
pub fn render_value(v: &Value, ctx: &Value) -> Result<Value, String> {
    Ok(match v {
        Value::String(s) if s.contains("{{") || s.contains("{%") => {
            let out = render(s, ctx)?;
            let t = s.trim();
            let single = t.starts_with("{{") && t.ends_with("}}") && t.matches("{{").count() == 1;
            match serde_json::from_str::<Value>(out.trim()) {
                Ok(x @ (Value::Number(_) | Value::Bool(_))) if single => x,
                _ => Value::String(out),
            }
        }
        Value::Array(a) => Value::Array(a.iter().map(|x| render_value(x, ctx)).collect::<Result<_, _>>()?),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, x)| Ok((k.clone(), render_value(x, ctx)?)))
                .collect::<Result<_, String>>()?,
        ),
        other => other.clone(),
    })
}

/// Je vyrenderovaná podmínka pravdivá?
pub fn truthy(rendered: &str) -> bool {
    !matches!(
        rendered.trim().to_lowercase().as_str(),
        "" | "false" | "0" | "none" | "no" | "ne" | "null"
    )
}

/// Provede jeden krok. Selhání šablony nebo nástroje/agenta je `ok: false` (s popisem).
pub async fn run_step(
    rt: &AgentRuntime,
    step: &Step,
    state: &WorkflowState,
    extra: &Value,
    session: &mut Session,
    cfg: &RunConfig,
) -> StepResult {
    let started = Instant::now();
    let ctx = template_context(state, extra);
    let fail = |msg: String, started: Instant| StepResult {
        ok: false,
        skipped: false,
        output: msg,
        elapsed_s: started.elapsed().as_secs_f64(),
    };
    if let Some(cond) = &step.when {
        match render(cond, &ctx) {
            Ok(r) if !truthy(&r) => {
                return StepResult {
                    ok: true,
                    skipped: true,
                    output: String::new(),
                    elapsed_s: 0.0,
                };
            }
            Ok(_) => {}
            Err(e) => return fail(format!("podmínka: {e}"), started),
        }
    }
    if let Some(prompt) = &step.agent {
        let prompt = match render(prompt, &ctx) {
            Ok(p) => p,
            Err(e) => return fail(e, started),
        };
        let mut c = cfg.clone();
        if let Some(m) = step.max_turns {
            c.max_turns = m;
        }
        let out = rt.run(session, &prompt, &c).await;
        let ok = out.stop == StopReason::Completed;
        StepResult {
            ok,
            skipped: false,
            output: if ok || !out.final_text.is_empty() {
                out.final_text
            } else {
                format!("agent skončil: {:?}", out.stop)
            },
            elapsed_s: started.elapsed().as_secs_f64(),
        }
    } else {
        let tool = step.tool.as_deref().unwrap_or_default();
        let args = match render_value(step.args.as_ref().unwrap_or(&json!({})), &ctx) {
            Ok(a) => a,
            Err(e) => return fail(e, started),
        };
        let (ok, text) = rt
            .call_tool(session, &format!("wf-{}", step.id), tool, args, cfg)
            .await;
        StepResult {
            ok,
            skipped: false,
            output: text,
            elapsed_s: started.elapsed().as_secs_f64(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WF: &str = r#"
name: prehled
description: Shrnutí změn
inputs:
  pocet:
    default: "5"
  tema: {}
steps:
  - id: log
    tool: read
    args:
      path: "{{ inputs.tema }}.md"
  - id: shrnuti
    agent: "Shrň: {{ steps.log.output }}"
  - id: ulozit
    if: "{{ steps.shrnuti.ok }}"
    tool: write
    args: { path: "out/{{ today }}.md", content: "{{ steps.shrnuti.output }}", tags: ["{{ inputs.pocet }}", 3] }
    continue_on_error: true
"#;

    #[test]
    fn parses_and_validates() {
        let wf = Workflow::parse(WF).unwrap();
        assert_eq!(wf.steps.len(), 3);
        assert_eq!(wf.steps[2].when.as_deref(), Some("{{ steps.shrnuti.ok }}"));
        assert!(wf.steps[2].continue_on_error);
        let bad = |t: &str| Workflow::parse(t).unwrap_err();
        assert!(bad("steps: []").contains("žádné kroky"));
        assert!(bad("steps:\n  - id: a\n    agent: x\n    tool: read\n").contains("buď"));
        assert!(bad("steps:\n  - id: a\n    agent: x\n  - id: a\n    agent: y\n").contains("opakuje"));
        assert!(bad("steps:\n  - id: 1a\n    agent: x\n").contains("id smí"));
        assert!(bad("steps:\n  - id: a\n    tool: read\n    args: [1]\n").contains("mapa"));
        assert!(bad("steps:\n  - id: a\n    agent: x\n    shell: rm\n").contains("YAML"), "neznámé pole");
    }

    #[test]
    fn inputs_and_templates() {
        let wf = Workflow::parse(WF).unwrap();
        assert!(wf.resolve_inputs(&BTreeMap::new()).unwrap_err().contains("tema"));
        let given = BTreeMap::from([("tema".to_string(), "rust".to_string())]);
        let inputs = wf.resolve_inputs(&given).unwrap();
        assert_eq!(inputs["pocet"], "5");
        assert!(wf.resolve_inputs(&BTreeMap::from([("x".into(), "1".into())])).unwrap_err().contains("neznámý"));

        let mut st = WorkflowState { inputs, ..Default::default() };
        st.steps.insert(
            "shrnuti".into(),
            StepResult { ok: true, skipped: false, output: "Tři změny.".into(), elapsed_s: 1.0 },
        );
        let ctx = template_context(&st, &json!({"today": "2026-12-15"}));
        let args = render_value(wf.steps[2].args.as_ref().unwrap(), &ctx).unwrap();
        assert_eq!(args["path"], "out/2026-12-15.md");
        assert_eq!(args["content"], "Tři změny.");
        assert_eq!(args["tags"], json!([5, 3]), "celý výraz → číslo");
        assert_eq!(render_value(&json!("n={{ inputs.pocet }}"), &ctx).unwrap(), json!("n=5"));
        assert!(truthy(&render("{{ steps.shrnuti.ok }}", &ctx).unwrap()));
        assert!(!truthy(&render("{{ steps.shrnuti.skipped }}", &ctx).unwrap()));
        assert!(render("{{ steps.chybi.output }}", &ctx).is_err(), "nedefinované = chyba");
        assert!(render("{% for i in range(10000) %}{% for j in range(10000) %}x{% endfor %}{% endfor %}", &ctx).is_err(), "palivo");
    }
}
