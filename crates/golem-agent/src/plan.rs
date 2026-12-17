//! Plan režim (docs/04 kap. 2): agent smí jen číst a zkoumat a odpoví plánem; plán schválí
//! uživatel (TUI dialog, headless dotaz v terminálu) a s přepnutím režimu se rovnou provede.
//! Bez nového nástroje i bez pravidla policy – rozhodnutí je mimo model.

use golem_types::PermissionMode;

use crate::{RunOutcome, StopReason};

/// Pokyny pro režim plan (systémový prompt, poznámka po přepnutí režimu).
pub const PLAN_GUIDE: &str = "Režim plan: jen čti a zkoumej (read, grep, glob, lsp_*, web…), nic \
neměň a nespouštěj. Odpověz plánem v Markdownu: ## Cíl (1–2 věty), ## Kroky (očíslované; u \
každého soubory a co se v nich změní), ## Ověření (testy nebo příkazy), ## Rizika a otázky. \
Plán schválí uživatel a teprve pak ho provedeš.";

/// Skončil běh v režimu plan hotovým plánem (čeká na schválení)?
pub fn plan_ready(mode: PermissionMode, out: &RunOutcome) -> bool {
    mode == PermissionMode::Plan
        && out.stop == StopReason::Completed
        && !out.final_text.trim().is_empty()
}

/// Zpráva, kterou po schválení plánu dostane agent.
pub fn approved_message(mode_name: &str) -> String {
    format!(
        "[runtime] Uživatel schválil plán a přepnul režim oprávnění na {mode_name}.\n\n\
         Plán je schválený – proveď ho krok po kroku (průběh si veď v todo, je-li k dispozici), \
         na konci ověř výsledek podle části Ověření a stručně shrň, co se změnilo."
    )
}

/// Volba uživatele u plánu: `a` = accept-edits, `k` = ask; jinak (n/prázdné) = neschváleno.
pub fn parse_choice(answer: &str) -> Option<PermissionMode> {
    match answer.trim().to_lowercase().as_str() {
        "a" | "ano" | "y" | "yes" => Some(PermissionMode::AcceptEdits),
        "k" | "ask" => Some(PermissionMode::Ask),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outcome(stop: StopReason, text: &str) -> RunOutcome {
        RunOutcome {
            stop,
            turns: 1,
            final_text: text.into(),
            usage: Default::default(),
            tool_calls: 0,
            tool_errors: 0,
            invalid_tool_calls: 0,
            elapsed_s: 0.0,
        }
    }

    #[test]
    fn plan_ready_and_choices() {
        let done = outcome(StopReason::Completed, "## Cíl\nx");
        assert!(plan_ready(PermissionMode::Plan, &done));
        assert!(!plan_ready(PermissionMode::Ask, &done));
        assert!(!plan_ready(PermissionMode::Plan, &outcome(StopReason::Completed, "  ")));
        assert!(!plan_ready(PermissionMode::Plan, &outcome(StopReason::MaxTurns, "x")));
        assert_eq!(parse_choice("a"), Some(PermissionMode::AcceptEdits));
        assert_eq!(parse_choice(" K "), Some(PermissionMode::Ask));
        assert_eq!(parse_choice("n"), None);
        assert_eq!(parse_choice(""), None);
        assert!(approved_message("accept-edits").contains("accept-edits"));
    }
}
