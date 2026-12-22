//! Profil uživatele („uživatelský model“, docs/05 Theory of mind, docs/06 kap. 12): co GOLEM
//! ví o uživateli napříč projekty – jak chce komunikovat, pravidla práce, jeho počítač
//! a prostředí, lidé kolem něj. Žádný nový zdroj pravdy: je to výběr z aktivních vzpomínek
//! ve scope `user` (každá řádka má id `[m:…]`, takže jde ověřit, opravit i zapomenout).
//! Bez modelu – nic se nepřibásní a sestavení trvá milisekundy.

use sqlx::Row;

use crate::anyhow_like::Result;
use crate::estimate_tokens;
use crate::recall::short_id;
use crate::store::SqliteMemory;

/// Jedna řádka profilu.
#[derive(Debug, Clone, PartialEq)]
pub struct ProfileItem {
    pub id: String,
    pub kind: String,
    pub content: String,
    pub pinned: bool,
}

/// Oddíl profilu podle druhu vzpomínky.
fn section(kind: &str) -> &'static str {
    match kind {
        "preference" => "Jak chce pracovat a komunikovat",
        "procedural" => "Postupy a ponaučení",
        _ => "Fakta (počítač, prostředí, lidé)",
    }
}

const SECTIONS: [&str; 3] = [
    "Jak chce pracovat a komunikovat",
    "Fakta (počítač, prostředí, lidé)",
    "Postupy a ponaučení",
];

impl SqliteMemory {
    /// Nejdůležitější aktivní vzpomínky ve scope `user`: připnuté, preference, důležitost,
    /// síla (posílení a citace), novější před staršími. Nejvýš `max_items` do `token_budget`.
    pub async fn user_profile(
        &self,
        max_items: usize,
        token_budget: usize,
    ) -> Result<Vec<ProfileItem>> {
        if max_items == 0 {
            return Ok(vec![]);
        }
        let rows = sqlx::query(
            "SELECT id, kind, content, pinned FROM memory_nodes
             WHERE status = 'active' AND scope = 'user'
               AND kind NOT IN ('working', 'episodic')
             ORDER BY pinned DESC,
                      (importance + 0.15 * (kind = 'preference') + 0.1 * MIN(strength, 2.0)) DESC,
                      created_at DESC, rid DESC
             LIMIT ?",
        )
        .bind((max_items * 3) as i64)
        .fetch_all(&self.pool)
        .await?;
        let items: Vec<ProfileItem> = rows
            .into_iter()
            .map(|r| ProfileItem {
                id: r.get(0),
                kind: r.get(1),
                content: r
                    .get::<String, _>(2)
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" "),
                pinned: r.get::<i64, _>(3) != 0,
            })
            .collect();
        Ok(pick(items, max_items, token_budget))
    }
}

/// Výběr do limitu: preference (nepřipnuté) nejvýš 2/3 míst, aby se do profilu vešla i fakta
/// a postupy (blok 7: bez kvóty zabraly preference všech 15 míst); nevyužitá místa doplní
/// zbylé preference. Pořadí vstupu (důležitost) zůstává.
fn pick(items: Vec<ProfileItem>, max_items: usize, token_budget: usize) -> Vec<ProfileItem> {
    let pref_cap = (max_items * 2).div_ceil(3);
    let mut out: Vec<ProfileItem> = vec![];
    let mut rest = vec![];
    let mut used = 0usize;
    let mut prefs = 0usize;
    let mut take = |item: ProfileItem, out: &mut Vec<ProfileItem>| {
        let cost = estimate_tokens(&item.content) + 8;
        if out.len() < max_items && used + cost <= token_budget {
            used += cost;
            out.push(item);
        }
    };
    for item in items {
        if item.kind == "preference" && !item.pinned {
            if prefs >= pref_cap {
                rest.push(item);
                continue;
            }
            prefs += 1;
        }
        take(item, &mut out);
    }
    for item in rest {
        take(item, &mut out);
    }
    out
}

/// Markdown profilu po oddílech; prázdný profil = prázdný řetězec.
pub fn render_profile(items: &[ProfileItem]) -> String {
    let mut s = String::new();
    for sec in SECTIONS {
        let lines: Vec<&ProfileItem> = items.iter().filter(|i| section(&i.kind) == sec).collect();
        if lines.is_empty() {
            continue;
        }
        if !s.is_empty() {
            s.push('\n');
        }
        s.push_str(&format!("{sec}:\n"));
        for i in lines {
            s.push_str(&format!("- [m:{}] {}\n", short_id(&i.id), i.content));
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sections_keep_order_and_ids() {
        let item = |id: &str, kind: &str, c: &str| ProfileItem {
            id: id.into(),
            kind: kind.into(),
            content: c.into(),
            pinned: false,
        };
        let s = render_profile(&[
            item("01ABCDEF000001", "semantic", "Notebook má 32 GB RAM."),
            item("01ABCDEF000002", "preference", "Odpovídat česky."),
        ]);
        assert_eq!(
            s,
            "Jak chce pracovat a komunikovat:\n- [m:000002] Odpovídat česky.\n\n\
             Fakta (počítač, prostředí, lidé):\n- [m:000001] Notebook má 32 GB RAM.\n"
        );
        assert_eq!(render_profile(&[]), "");
    }

    #[test]
    fn preferences_leave_room_for_facts() {
        let item = |n: usize, kind: &str| ProfileItem {
            id: format!("01ABCDEF{n:06}"),
            kind: kind.into(),
            content: format!("vzpomínka {n}"),
            pinned: false,
        };
        // 10 preferencí (důležitější) a 2 fakta, limit 6 → 4 preference + 2 fakta
        let mut v: Vec<ProfileItem> = (0..10).map(|n| item(n, "preference")).collect();
        v.extend((10..12).map(|n| item(n, "semantic")));
        let got = pick(v.clone(), 6, 10_000);
        let kinds: Vec<&str> = got.iter().map(|i| i.kind.as_str()).collect();
        assert_eq!(
            kinds,
            ["preference"; 4]
                .into_iter()
                .chain(["semantic"; 2])
                .collect::<Vec<_>>()
        );
        // bez faktů doplní místa preference
        let got = pick(v[..10].to_vec(), 6, 10_000);
        assert_eq!(got.len(), 6);
        // rozpočet tokenů platí
        assert!(pick(v, 6, 20).len() < 6);
    }
}
