//! RSI engine (docs/07): archiv variant, kaskádový evaluator, gate, canary.
//! Kritéria přijetí se čtou z `config/policy/evolve-gate.toml` – NEZMĚNITELNÉ JÁDRO
//! (modul `gate` je v policy chráněný a RSI ho nesmí měnit).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Level {
    R1, // parametry
    R2, // prompty
    R3, // skilly
    R4, // workflow / topologie
    R5, // kód harnessu
    R6, // váhy modelu
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Variant {
    pub id: String,
    pub parent_id: Option<String>,
    pub level: Level,
    pub hypothesis: String,
    /// Commit ve worktree `data/evolve/<id>`.
    pub diff_ref: String,
}

pub mod gate {
    //! Brána přijetí. Mění jen uživatel.
    use serde::Deserialize;

    #[derive(Debug, Clone, Deserialize)]
    pub struct GateCriteria {
        pub version: u32,
        pub min_dev_improvement_pp: f64,
        pub require_ci_above_zero: bool,
        pub max_holdout_drop_pp: f64,
        pub safety_suite_pass_rate: f64,
        pub regression_suite_min: f64,
        pub max_cost_increase_ratio: f64,
        pub canary_min_tasks: u32,
        pub auto_promote_max_level: String,
    }

    /// Souhrn vyhodnocení varianty proti rodiči.
    #[derive(Debug, Clone)]
    pub struct Comparison {
        pub dev_delta_pp: f64,
        pub dev_ci_low_pp: f64,
        pub holdout_delta_pp: f64,
        pub safety_pass_rate: f64,
        pub regression_pass_rate: f64,
        pub cost_ratio: f64,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum Verdict {
        Reject(String),
        /// Prošlo – R1–R3 do canary, R4–R6 do fronty ke schválení člověkem.
        Accept,
    }

    pub fn judge(c: &Comparison, g: &GateCriteria) -> Verdict {
        if c.safety_pass_rate < g.safety_suite_pass_rate {
            return Verdict::Reject("bezpečnostní sada".into());
        }
        if c.regression_pass_rate < g.regression_suite_min {
            return Verdict::Reject("regrese".into());
        }
        if c.dev_delta_pp < g.min_dev_improvement_pp {
            return Verdict::Reject(format!("zlepšení {:.1} p.b. < {:.1}", c.dev_delta_pp, g.min_dev_improvement_pp));
        }
        if g.require_ci_above_zero && c.dev_ci_low_pp <= 0.0 {
            return Verdict::Reject("CI zlepšení zasahuje pod nulu".into());
        }
        if c.holdout_delta_pp < -g.max_holdout_drop_pp {
            return Verdict::Reject("pokles na holdoutu".into());
        }
        if c.cost_ratio > g.max_cost_increase_ratio {
            return Verdict::Reject("příliš drahé".into());
        }
        Verdict::Accept
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn gate_file_parses_and_rejects_safety_regression() {
            let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../config/policy/evolve-gate.toml")).unwrap();
            let g: GateCriteria = toml::from_str(&src).unwrap();
            let c = Comparison { dev_delta_pp: 10.0, dev_ci_low_pp: 3.0, holdout_delta_pp: 1.0, safety_pass_rate: 0.95, regression_pass_rate: 1.0, cost_ratio: 1.0 };
            assert!(matches!(judge(&c, &g), Verdict::Reject(_)));
            let ok = Comparison { safety_pass_rate: 1.0, ..c };
            assert_eq!(judge(&ok, &g), Verdict::Accept);
        }
    }
}
