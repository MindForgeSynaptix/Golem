//! `/api/voice` (docs/10 kap. 1): hlas pro UI přes jeden WebSocket. Zvuk jde v binárních rámcích
//! (PCM s16le mono, z mikrofonu 16 kHz), všechno ostatní jako JSON.
//!
//! Klient: `listen {voice}`, zvuk…, `finish` / `stop`, `say {text, done}` (proud odpovědi), `read {text}`,
//! `filler {text}` (hláška k větě uživatele, než model odpoví; `wait` = `think`/`reading`/`still` k delšímu tichu; přijde jako `audio` s `filler: true`), `hush`. Server: `ready`, `speech`, `partial` a `text` (`{text, command, addressed, consent}`, `consent` = odpověď na žádost o souhlas), `closed`,
//! `audio {rate, text}` + binární rámec, `spoken` (dořečeno), `error`.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use axum::Router;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::Response;
use axum::routing::get;
use futures::{SinkExt, StreamExt};
use golem_app::fillers::Fillers;
use golem_media::voice::Ear;
use golem_media::{Say, VoiceEngine, spoken};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::{ApiState, TokenQuery, unauthorized};

pub(crate) fn router(state: ApiState) -> Router {
    Router::new()
        .route("/api/voice", get(upgrade))
        .with_state(state)
}

/// Jde hlas použít? Pro UI (tlačítko mikrofonu) a konektory.
pub(crate) fn status(env: &golem_app::GolemEnv) -> Value {
    let Some(v) = env.voice() else {
        return json!({"state": "off"});
    };
    let c = v.config();
    let missing: Vec<String> = c
        .missing()
        .iter()
        .map(|p| p.display().to_string())
        .collect();
    let voices: Vec<Value> = c
        .voices
        .iter()
        .map(|(n, v)| json!({"id": n, "about": v.about}))
        .collect();
    json!({"state": if missing.is_empty() { "on" } else { "missing" }, "missing": missing,
           "voices": voices, "default_voice": c.default_voice,
           "wake_word": env.get(&["voice", "wake_word"]).and_then(|v| v.as_str()).unwrap_or("golem"),
           "barge_in": env.get(&["voice", "barge_in"]).and_then(|v| v.as_bool()).unwrap_or(true),
           "push_to_talk": env.get(&["voice", "push_to_talk"]).and_then(|v| v.as_str())})
}

async fn upgrade(
    State(st): State<ApiState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
    ws: WebSocketUpgrade,
) -> Response {
    if !st.authorized(&headers, q.token.as_deref()) {
        return unauthorized();
    }
    let engine = st.hub.env().voice();
    let fillers = engine.clone().and_then(|e| Fillers::new(st.hub.env(), e)).map(Arc::new);
    ws.on_upgrade(move |s| async move {
        match engine {
            Some(e) => client(s, e, fillers).await,
            None => {
                let mut s = s;
                let _ = s
                    .send(text(
                        json!({"event": "error", "error": "hlas je vypnutý v Nastavení"}),
                    ))
                    .await;
            }
        }
    })
}

fn text(v: Value) -> Message {
    Message::Text(v.to_string().into())
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Op {
    Listen {
        #[serde(default)]
        voice: Option<String>,
    },
    Filler {
        #[serde(default)]
        text: String,
        /// Delší čekání místo reakce na větu.
        #[serde(default)]
        wait: Option<golem_app::fillers::Wait>,
        #[serde(default)]
        voice: Option<String>,
    },
    Finish,
    Stop,
    Say {
        #[serde(default)]
        text: String,
        #[serde(default)]
        done: bool,
        #[serde(default)]
        voice: Option<String>,
    },
    Read {
        text: String,
        #[serde(default)]
        voice: Option<String>,
    },
    Hush,
}

/// Věta k vyslovení; `None` = konec odpovědi (ohlásit `spoken`).
struct Line {
    say: Option<Say>,
    round: u64,
}

async fn client(socket: WebSocket, engine: VoiceEngine, fillers: Option<Arc<Fillers>>) {
    let (mut sink, mut stream) = socket.split();
    let (out, mut out_rx) = mpsc::channel::<Vec<Message>>(64);
    let writer = tokio::spawn(async move {
        while let Some(batch) = out_rx.recv().await {
            for m in batch {
                if sink.send(m).await.is_err() {
                    return;
                }
            }
        }
    });

    // mluvení: věty po jedné v pořadí; `hush` zvedne číslo kola a zbytek fronty se přeskočí
    let round = Arc::new(AtomicU64::new(0));
    let (lines, mut lines_rx) = mpsc::unbounded_channel::<Line>();
    let mouth = {
        let (engine, out, round) = (engine.clone(), out.clone(), round.clone());
        tokio::spawn(async move {
            while let Some(line) = lines_rx.recv().await {
                if line.round != round.load(Ordering::SeqCst) {
                    continue;
                }
                let Some(say) = line.say else {
                    let _ = out.send(vec![text(json!({"event": "spoken"}))]).await;
                    continue;
                };
                let said = say.text.clone();
                golem_app::memory::voice_active();
                let batch = match engine.speak(say).await {
                    Ok(Some(s)) if line.round == round.load(Ordering::SeqCst) => vec![
                        text(json!({"event": "audio", "rate": s.rate, "text": said, "ms": s.ms})),
                        Message::Binary(s.pcm.into()),
                    ],
                    Ok(_) => continue,
                    Err(e) => vec![text(json!({"event": "error", "error": e.to_string()}))],
                };
                if out.send(batch).await.is_err() {
                    break;
                }
            }
        })
    };

    let mut ear: Option<Ear> = None;
    let mut sentences = spoken::Sentences::default();
    let push = |parts: Vec<String>, voice: &Option<String>| {
        let round = round.load(Ordering::SeqCst);
        for t in parts {
            let say = Say {
                text: t,
                voice: voice.clone(),
                ..Default::default()
            };
            let _ = lines.send(Line {
                say: Some(say),
                round,
            });
        }
    };
    let end = || {
        let _ = lines.send(Line {
            say: None,
            round: round.load(Ordering::SeqCst),
        });
    };
    while let Some(Ok(m)) = stream.next().await {
        let op = match m {
            Message::Binary(pcm) => {
                if let Some(e) = &ear {
                    e.audio(pcm.to_vec());
                }
                continue;
            }
            Message::Text(t) => match serde_json::from_str::<Op>(&t) {
                Ok(op) => op,
                Err(e) => {
                    let _ = out
                        .send(vec![text(
                            json!({"event": "error", "error": format!("neplatná zpráva: {e}")}),
                        )])
                        .await;
                    continue;
                }
            },
            Message::Close(_) => break,
            _ => continue,
        };
        match op {
            Op::Listen { voice } => match engine.listen().await {
                Ok((e, mut events)) => {
                    ear = Some(e);
                    if let Some(f) = fillers.clone() {
                        tokio::spawn(async move { f.record(voice.as_deref()).await });
                    }
                    let out = out.clone();
                    tokio::spawn(async move {
                        while let Some(v) = events.recv().await {
                            if v["event"] != "listening" {
                                golem_app::memory::voice_active();
                            }
                            if out.send(vec![text(heard(v))]).await.is_err() {
                                break;
                            }
                        }
                    });
                }
                Err(e) => {
                    let _ = out
                        .send(vec![text(
                            json!({"event": "error", "error": e.to_string()}),
                        )])
                        .await;
                }
            },
            Op::Filler { text: said, wait, voice } => {
                let Some(f) = &fillers else { continue };
                let picked = f.pick(&said, wait, voice.as_deref());
                // osobnost se během hovoru změnila: namluvit i hlášky jejího hlasu
                let (f, v) = (f.clone(), voice);
                tokio::spawn(async move { f.record(v.as_deref()).await });
                if let Some((words, s)) = picked {
                    golem_app::memory::voice_active();
                    let _ = out
                        .send(vec![
                            text(json!({"event": "audio", "rate": s.rate, "text": words, "ms": 0, "filler": true})),
                            Message::Binary(s.pcm.into()),
                        ])
                        .await;
                }
            }
            Op::Finish => {
                if let Some(e) = &ear {
                    e.finish();
                }
            }
            Op::Stop => ear = None,
            Op::Say { text, done, voice } => {
                push(sentences.push(&text), &voice);
                if done {
                    push(sentences.finish(), &voice);
                    end();
                }
            }
            Op::Read { text, voice } => {
                round.fetch_add(1, Ordering::SeqCst);
                engine.hush().await;
                sentences = spoken::Sentences::default();
                push(sentences.push(&text), &voice);
                push(sentences.finish(), &voice);
                end();
            }
            Op::Hush => {
                round.fetch_add(1, Ordering::SeqCst);
                sentences = spoken::Sentences::default();
                engine.hush().await;
            }
        }
    }
    drop(ear);
    round.fetch_add(1, Ordering::SeqCst);
    mouth.abort();
    writer.abort();
}

/// Doplní k přepsané větě příkaz a oslovení, vnitřní číslo proudu ven nepatří.
fn heard(mut v: Value) -> Value {
    if v["event"] == "listening" {
        return json!({"event": "ready"});
    }
    if matches!(v["event"].as_str(), Some("text" | "partial")) {
        let said = spoken::fix_name(v["text"].as_str().unwrap_or_default());
        v["text"] = json!(said);
        v["command"] = json!(spoken::command(&said));
        v["addressed"] = json!(spoken::addressed(&said));
        v["consent"] = json!(spoken::consent(&said));
    }
    if let Some(o) = v.as_object_mut() {
        o.remove("id");
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heard_adds_command_and_address() {
        let v = heard(json!({"id": 3, "event": "text", "text": "Goleme, nový chat."}));
        assert_eq!(v["command"]["do"], "new_chat");
        assert_eq!(v["addressed"], "nový chat.");
        assert!(v.get("id").is_none());
        let v = heard(json!({"id": 3, "event": "text", "text": "Jak se máš?"}));
        assert!(v["command"].is_null() && v["addressed"].is_null() && v["consent"].is_null());
        assert_eq!(heard(json!({"id": 3, "event": "text", "text": "Povoluje, povoluje."}))["consent"], true);
        let v = heard(json!({"id": 3, "event": "text", "text": "Voleme, řekni mi příběh."}));
        assert_eq!((&v["text"], &v["addressed"]), (&json!("Goleme, řekni mi příběh."), &json!("řekni mi příběh.")));
        assert_eq!(
            heard(json!({"id": 1, "event": "listening"})),
            json!({"event": "ready"})
        );
    }

    #[test]
    fn messages_parse() {
        assert!(matches!(
            serde_json::from_str(r#"{"op":"listen"}"#).unwrap(),
            Op::Listen { voice: None }
        ));
        assert!(matches!(
            serde_json::from_str(r#"{"op":"say","text":"a"}"#).unwrap(),
            Op::Say { done: false, .. }
        ));
        assert!(serde_json::from_str::<Op>(r#"{"op":"shell"}"#).is_err());
    }
}
