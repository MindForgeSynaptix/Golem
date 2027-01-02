//! Kontrola odpovědi podle JSON schématu. llama.cpp tvar vynutí gramatikou, Strata a cloud ne:
//! tam je potřeba odpověď ověřit a případně si říct o novou. Umí jen to, co naše schémata používají.

use serde_json::Value;

/// `Err` = první místo, které schématu neodpovídá.
pub fn check_schema(v: &Value, schema: &Value) -> Result<(), String> {
    at("odpověď", v, schema)
}

fn at(path: &str, v: &Value, s: &Value) -> Result<(), String> {
    if let Some(t) = s["type"].as_str() {
        let ok = match t {
            "object" => v.is_object(),
            "array" => v.is_array(),
            "string" => v.is_string(),
            "integer" => v.is_i64() || v.is_u64(),
            "number" => v.is_number(),
            "boolean" => v.is_boolean(),
            _ => true,
        };
        if !ok {
            return Err(format!("{path} má být {t}"));
        }
    }
    if let Some(all) = s["enum"].as_array()
        && !all.contains(v)
    {
        return Err(format!("{path} má být jedno z {}", s["enum"]));
    }
    for k in s["required"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        if v.get(k).is_none() {
            return Err(format!("{path}: chybí {k}"));
        }
    }
    for (k, sub) in s["properties"].as_object().into_iter().flatten() {
        if let Some(x) = v.get(k) {
            at(&format!("{path}.{k}"), x, sub)?;
        }
    }
    if let (Some(items), Some(sub)) = (v.as_array(), s.get("items")) {
        let n = items.len() as u64;
        // přebytek nevadí, volající si vezme jen začátek
        if s["minItems"].as_u64().is_some_and(|m| n < m) {
            return Err(format!("{path} má málo položek ({n})"));
        }
        for (i, x) in items.iter().enumerate() {
            at(&format!("{path}[{i}]"), x, sub)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn finds_the_first_wrong_place() {
        let s = json!({"type": "object", "required": ["items"], "properties": {"items": {"type": "array", "minItems": 1, "items": {
            "type": "object", "required": ["id", "kind"], "properties": {"id": {"type": "integer"}, "kind": {"enum": ["a", "b"]}}
        }}}});
        let bad = |v: Value| check_schema(&v, &s).unwrap_err();
        assert!(check_schema(&json!({"items": [{"id": 1, "kind": "a"}], "navíc": 1}), &s).is_ok());
        assert_eq!(bad(json!([])), "odpověď má být object");
        assert_eq!(bad(json!({})), "odpověď: chybí items");
        assert_eq!(bad(json!({"items": [{"id": 1, "kind": "c"}]})), "odpověď.items[0].kind má být jedno z [\"a\",\"b\"]");
        assert_eq!(bad(json!({"items": [{"id": 1.5, "kind": "a"}]})), "odpověď.items[0].id má být integer");
        assert_eq!(bad(json!({"items": []})), "odpověď.items má málo položek (0)");
    }
}
