//! Napojení paměti NCM na smyčku (docs/06 kap. 4–6). Runtime před během vybaví vzpomínky a
//! připojí je na konec zprávy uživatele (blok `<vzpomínky>` – dynamický ocas, stabilní prefix
//! promptu a KV cache zůstanou); po běhu předá epizodu implementaci, která ji na pozadí
//! zakóduje a z citací `[m:id]` udělá zpětnou vazbu. Implementace je v `golem-app`.

use async_trait::async_trait;
use golem_types::Message;

/// Dotaz na vybavení (jedna zpráva uživatele).
#[derive(Debug, Clone)]
pub struct MemoryCue {
    pub session_id: String,
    /// Zpráva uživatele bez runtime bloků.
    pub text: String,
    pub tainted: bool,
}

/// Vybavené vzpomínky připravené k vložení.
#[derive(Debug, Clone, Default)]
pub struct RecalledMemories {
    /// Blok `<vzpomínky>…</vzpomínky>` (jeden odstavec, bez prázdných řádků).
    pub block: String,
    /// Plná id vložených vzpomínek.
    pub ids: Vec<String>,
    pub candidates: usize,
    pub ms: f64,
}

/// Co se v běhu stalo – vstup pro zápis a zpětnou vazbu.
#[derive(Debug, Clone)]
pub struct RunMemoryReport {
    pub session_id: String,
    pub user_text: String,
    /// Zprávy běhu za zprávou uživatele (asistent, nástroje, poznámky runtime).
    pub messages: Vec<Message>,
    pub final_text: String,
    pub tool_errors: u32,
    pub completed: bool,
    pub worked: bool,
    pub tainted: bool,
    /// Co bylo na začátku běhu vloženo (plná id).
    pub recalled: Vec<String>,
}

#[async_trait]
pub trait MemoryHooks: Send + Sync {
    /// `None` = nic relevantního (nebo paměť nedostupná) – běh pokračuje bez vzpomínek.
    async fn recall(&self, cue: &MemoryCue) -> Option<RecalledMemories>;
    /// Konec běhu: implementace si práci spustí na pozadí a hned se vrátí (agent nečeká).
    fn after_run(&self, report: RunMemoryReport);
    /// Počká na rozdělaný zápis (krátce žijící proces před koncem), nejvýš `max`.
    async fn flush(&self, _max: std::time::Duration) {}
}
