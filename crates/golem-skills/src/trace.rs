//! Trace2Skill (docs/08 kap. 3, arXiv 2603.25158): z mnoha záznamů práce najednou vznikne jedna
//! dovednost. Analytici chyb a úspěchů čtou záznamy po dávkách nezávisle na sobě, jejich lekce
//! se pak slučují najednou, takže jeden výstřední běh dovednost nepřepíše.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::learn::{Caller, Draft, Section, fill};

const ERRORS: &str = include_str!("../../../prompts/trace2skill/error_analyst.md");
const SUCCESSES: &str = include_str!("../../../prompts/trace2skill/success_analyst.md");
const MERGE: &str = include_str!("../../../prompts/trace2skill/merge.md");

/// Záznam jedné práce, zkrácený pro analytika.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Trace {
    pub id: String,
    /// Úloha nebo projekt; dávky míchají různé.
    pub family: String,
    pub ok: bool,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Lesson {
    pub lesson: String,
    #[serde(default)]
    pub evidence: Vec<usize>,
    #[serde(default)]
    pub confidence: f64,
}

pub struct Traced {
    pub draft: Draft,
    pub lessons: Vec<Lesson>,
}

/// Rozdělí záznamy do dávek po `size` tak, aby v dávce byly různé úlohy.
fn batches<'a>(traces: &[(usize, &'a Trace)], size: usize) -> Vec<Vec<(usize, &'a Trace)>> {
    let mut by: std::collections::BTreeMap<&str, Vec<(usize, &Trace)>> = Default::default();
    for t in traces {
        by.entry(&t.1.family).or_default().push(*t);
    }
    let mut mixed = vec![];
    while by.values().any(|v| !v.is_empty()) {
        for v in by.values_mut() {
            if let Some(t) = v.pop() {
                mixed.push(t);
            }
        }
    }
    mixed.chunks(size.max(1)).map(<[_]>::to_vec).collect()
}

/// `current`: stávající dovednost, kterou má příručka prohloubit.
pub async fn run(
    caller: &Caller,
    topic: &str,
    traces: &[Trace],
    current: Option<&str>,
    max_chars: usize,
    log: &(dyn Fn(String) + Sync),
) -> Result<Traced, String> {
    let numbered: Vec<(usize, &Trace)> =
        traces.iter().enumerate().map(|(i, t)| (i + 1, t)).collect();
    let (good, bad): (Vec<_>, Vec<_>) = numbered.into_iter().partition(|(_, t)| t.ok);
    log(format!(
        "záznamy: {} neúspěšných, {} úspěšných",
        bad.len(),
        good.len()
    ));
    let schema = json!({"type": "object", "required": ["lessons"], "properties": {"lessons": {"type": "array", "maxItems": 4, "items": {
        "type": "object", "required": ["lesson", "evidence", "confidence"], "properties": {
            "lesson": {"type": "string"}, "evidence": {"type": "array", "items": {"type": "integer"}}, "confidence": {"type": "number"}}}}}});
    let jobs = batches(&bad, 2)
        .into_iter()
        .map(|b| (ERRORS, b))
        .chain(batches(&good, 3).into_iter().map(|b| (SUCCESSES, b)))
        .map(|(template, batch)| {
            let schema = schema.clone();
            async move {
                let ids: Vec<usize> = batch.iter().map(|(i, _)| *i).collect();
                let text = batch
                    .iter()
                    .map(|(i, t)| format!("### Záznam {i}\n{}", t.text))
                    .collect::<Vec<_>>()
                    .join("\n\n");
                let v = caller
                    .json(
                        &fill(template, &[("count", "4"), ("traces", &text)]),
                        schema,
                        "",
                    )
                    .await?;
                let mut l: Vec<Lesson> =
                    serde_json::from_value(v["lessons"].clone()).map_err(|e| e.to_string())?;
                for x in &mut l {
                    // důkaz smí být jen záznam z téhle dávky
                    x.evidence.retain(|e| ids.contains(e));
                }
                l.retain(|x| {
                    !x.evidence.is_empty() && !x.lesson.trim().is_empty() && x.confidence >= 0.4
                });
                Ok::<_, String>(l)
            }
        });
    let mut lessons = vec![];
    for r in caller.all(jobs.collect()).await {
        match r {
            Ok(l) => lessons.extend(l),
            Err(e) => log(format!("dávka záznamů přeskočena: {e}")),
        }
    }
    log(format!("lekcí: {}", lessons.len()));
    if lessons.is_empty() {
        return Err("ze záznamů nevyplynula žádná lekce".into());
    }
    let list = lessons
        .iter()
        .map(|l| {
            format!(
                "- {} (záznamů {}, jistota {:.1})",
                l.lesson.trim(),
                l.evidence.len(),
                l.confidence
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let current = current.map(|c| format!("- Vyjdi ze stávající příručky a zachovej z ní, co lekcím neodporuje:\n<<<\n{}\n>>>\n", c.trim())).unwrap_or_default();
    let prompt = fill(
        MERGE,
        &[
            ("topic", topic),
            ("max_chars", &max_chars.to_string()),
            ("current", &current),
            ("lessons", &list),
        ],
    );
    let schema = json!({"type": "object", "required": ["sections"], "properties": {"sections": {"type": "array", "minItems": 1, "maxItems": 6, "items": {
        "type": "object", "required": ["heading", "body"], "properties": {"heading": {"type": "string"}, "body": {"type": "string"}}}}}});
    let v: Value = caller.json(&prompt, schema, "").await?;
    let sections: Vec<Section> =
        serde_json::from_value(v["sections"].clone()).map_err(|e| e.to_string())?;
    Ok(Traced {
        draft: Draft { sections },
        lessons,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batches_mix_families() {
        let t = |f: &str| Trace {
            id: "x".into(),
            family: f.into(),
            ok: false,
            text: String::new(),
        };
        let all = [t("a"), t("a"), t("a"), t("b"), t("c")];
        let n: Vec<(usize, &Trace)> = all.iter().enumerate().collect();
        let b = batches(&n, 2);
        assert_eq!(b.iter().map(Vec::len).collect::<Vec<_>>(), [2, 2, 1]);
        assert_ne!(b[0][0].1.family, b[0][1].1.family);
    }
}
