//! Event bus a event store (event sourcing, docs/13 kap. 2).
//!
//! - `EventBus`: živé eventy do UI a modulů (tokio broadcast; delta eventy se neukládají).
//! - `EventStore`: append-only log v SQLite (implementace ve `golem-store`, F1).
//! - `chain_hash`: tamper-evident hash řetěz – audit nelze nepozorovaně přepsat.

use async_trait::async_trait;
use golem_types::{Event, SessionId};
use tokio::sync::broadcast;

/// Hash eventu = BLAKE3(prev_hash || kanonický JSON eventu bez pole `hash`).
pub fn chain_hash(prev_hash: Option<&str>, event_without_hash: &serde_json::Value) -> String {
    let mut hasher = blake3::Hasher::new();
    if let Some(p) = prev_hash {
        hasher.update(p.as_bytes());
    }
    hasher.update(canonical_json(event_without_hash).as_bytes());
    format!("b3:{}", hasher.finalize().to_hex())
}

/// Hash hotového eventu (pole `hash` se ignoruje, `prev_hash` se bere z eventu).
pub fn event_hash(event: &Event) -> String {
    let mut value = serde_json::to_value(event).unwrap_or(serde_json::Value::Null);
    if let Some(obj) = value.as_object_mut() {
        obj.remove("hash");
    }
    chain_hash(event.prev_hash.as_deref(), &value)
}

/// Kanonický JSON: klíče objektů seřazené na všech úrovních, bez mezer.
/// Nezávisí na tom, zda nějaký crate ve workspace zapne `serde_json/preserve_order`.
pub fn canonical_json(value: &serde_json::Value) -> String {
    use serde_json::Value;
    fn write(v: &Value, out: &mut String) {
        match v {
            Value::Object(map) => {
                let mut keys: Vec<&String> = map.keys().collect();
                keys.sort();
                out.push('{');
                for (i, k) in keys.into_iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    out.push_str(&Value::String(k.clone()).to_string());
                    out.push(':');
                    write(&map[k], out);
                }
                out.push('}');
            }
            Value::Array(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write(item, out);
                }
                out.push(']');
            }
            scalar => out.push_str(&scalar.to_string()),
        }
    }
    let mut out = String::new();
    write(value, &mut out);
    out
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("porušený hash řetěz u seq {0}")]
    BrokenChain(u64),
    #[error("úložiště: {0}")]
    Backend(String),
}

#[async_trait]
pub trait EventStore: Send + Sync {
    /// Připojí event; store doplní `seq`, `prev_hash` a `hash`.
    async fn append(&self, event: Event) -> Result<Event, StoreError>;
    /// Eventy relace od daného `seq` (obnova UI po výpadku spojení, replay).
    async fn read_after(
        &self,
        session: &SessionId,
        after_seq: u64,
        limit: usize,
    ) -> Result<Vec<Event>, StoreError>;
    /// Ověření celého řetězu (start démona, audit).
    async fn verify_chain(&self) -> Result<(), StoreError>;
}

/// Živý bus pro UI a moduly. Pomalý odběratel nezdrží ostatní (broadcast zahodí nejstarší).
#[derive(Clone)]
pub struct EventBus {
    tx: broadcast::Sender<Event>,
}

impl EventBus {
    pub fn new(capacity: usize) -> Self {
        let (tx, _rx) = broadcast::channel(capacity);
        Self { tx }
    }

    pub fn publish(&self, event: Event) {
        // Žádný odběratel není chyba – démon může běžet bez UI.
        let _ = self.tx.send(event);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.tx.subscribe()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_chain_changes_with_prev() {
        let ev = serde_json::json!({"seq": 1, "kind": "session.created"});
        let a = chain_hash(None, &ev);
        let b = chain_hash(Some(&a), &ev);
        assert!(a.starts_with("b3:") && a.len() == 3 + 64);
        assert_ne!(a, b);
    }

    #[test]
    fn canonical_json_ignores_key_order() {
        let a: serde_json::Value =
            serde_json::from_str(r#"{"b":1,"a":{"y":[1,{"d":2,"c":3}],"x":"č"}}"#).unwrap();
        let b: serde_json::Value =
            serde_json::from_str(r#"{"a":{"x":"č","y":[1,{"c":3,"d":2}]},"b":1}"#).unwrap();
        assert_eq!(canonical_json(&a), canonical_json(&b));
        assert_eq!(
            canonical_json(&a),
            r#"{"a":{"x":"č","y":[1,{"c":3,"d":2}]},"b":1}"#
        );
    }

    #[test]
    fn event_hash_ignores_hash_field() {
        let mut ev = Event::draft("session.created", serde_json::json!({"title": "test"}));
        let h1 = event_hash(&ev);
        ev.hash = "b3:cokoliv".into();
        assert_eq!(h1, event_hash(&ev));
        ev.payload = serde_json::json!({"title": "jiný"});
        assert_ne!(h1, event_hash(&ev));
    }
}
