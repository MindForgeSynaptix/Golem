//! Hlášky, které v hovoru zakryjí čekání na model („Hmm.“, „Jdu na to.“; docs/10 kap. 1).
//! Namluví se jednou, uloží se do `data/cache/voice` a pak hrají bez čekání a bez modelu.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

use golem_media::spoken::Reply;
use golem_media::voice::wav;
use golem_media::{Say, Speech, VoiceEngine};
use serde::Deserialize;

use crate::GolemEnv;

/// Vtipná zazní průměrně u každého pátého úkolu.
const FUN_ONE_IN: usize = 5;

/// `[voice.phrases.<jazyk>]`, pro jeden hlas `[voice.phrases.<jazyk>-<hlas>]`
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Phrases {
    #[serde(default)]
    pub think: Vec<String>,
    #[serde(default)]
    pub task: Vec<String>,
    #[serde(default)]
    pub fun: Vec<String>,
    /// Model si před odpovědí čte dlouhé zadání.
    #[serde(default)]
    pub reading: Vec<String>,
    /// Práce trvá a je dlouho ticho.
    #[serde(default)]
    pub still: Vec<String>,
}

/// Na co se čeká, když už nejde jen o reakci na větu.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Wait {
    Think,
    Reading,
    Still,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Said(Reply),
    Wait(Wait),
}

impl Phrases {
    /// Od každého druhu nejdřív první, ať je brzy z čeho vybírat.
    fn all(&self) -> Vec<&String> {
        let lists = [&self.think, &self.task, &self.reading, &self.still, &self.fun];
        let longest = lists.iter().map(|l| l.len()).max().unwrap_or(0);
        (0..longest).flat_map(|i| lists.iter().filter_map(move |l| l.get(i))).collect()
    }
}

pub struct Fillers {
    engine: VoiceEngine,
    phrases: Phrases,
    /// Hlas → jeho vlastní hlášky.
    own: HashMap<String, Phrases>,
    dir: PathBuf,
    /// (hlas, hláška) → nahrávka
    ready: Mutex<HashMap<(String, String), Speech>>,
    last: Mutex<String>,
    /// Namlouvá vždy jen jeden.
    recording: tokio::sync::Mutex<()>,
}

impl Fillers {
    /// `None` = v nastavení vypnuté.
    pub fn new(env: &GolemEnv, engine: VoiceEngine) -> Option<Self> {
        let mode = env.get(&["voice", "fillers"]).and_then(|v| v.as_str()).unwrap_or("off");
        if !matches!(mode, "plain" | "fun") {
            return None;
        }
        let lang = &engine.config().language;
        let read = |key: &str| -> Option<Phrases> {
            let v = env.get(&["voice", "phrases", key])?.clone();
            let mut p: Phrases = v.try_into().map_err(|e| tracing::warn!("[voice.phrases.{key}]: {e}")).ok()?;
            if mode == "plain" {
                p.fun.clear();
            }
            Some(p)
        };
        let phrases = read(lang).unwrap_or_default();
        let own = engine.config().voices.keys().filter_map(|v| Some((v.clone(), read(&format!("{lang}-{v}"))?))).collect();
        Some(Self {
            dir: env.data_dir().join("cache").join("voice"),
            engine,
            phrases,
            own,
            ready: Mutex::default(),
            last: Mutex::default(),
            recording: Default::default(),
        })
    }

    fn phrases(&self, voice: &str) -> &Phrases {
        self.own.get(voice).unwrap_or(&self.phrases)
    }

    fn voice(&self, voice: Option<&str>) -> String {
        let c = self.engine.config();
        voice.filter(|v| c.voices.contains_key(*v)).unwrap_or(&c.default_voice).to_string()
    }

    /// Jiný hlas, rychlost, model nebo znění = jiný soubor.
    fn file(&self, voice: &str, text: &str) -> PathBuf {
        let c = self.engine.config();
        let v = c.voices.get(voice).cloned().unwrap_or_default();
        let key = format!("{}|{}|{}|{}|{}|{text}", c.tts.display(), v.sid, v.speed, c.steps, c.language);
        self.dir.join(format!("{}.wav", &blake3::hash(key.as_bytes()).to_hex()[..16]))
    }

    /// Načte nahrávky hlasu a chybějící namluví; když někdo mluví, počká.
    pub async fn record(&self, voice: Option<&str>) {
        let Ok(_one) = self.recording.try_lock() else { return };
        let voice = self.voice(voice);
        for text in self.phrases(&voice).all() {
            let key = (voice.clone(), text.clone());
            if self.ready.lock().is_ok_and(|r| r.contains_key(&key)) {
                continue;
            }
            let file = self.file(&voice, text);
            let speech = match std::fs::read(&file).ok().and_then(|b| from_wav(&b)) {
                Some(s) => s,
                None => match self.speak(&voice, text).await {
                    Some(s) => {
                        let saved = std::fs::create_dir_all(&self.dir)
                            .and_then(|()| std::fs::write(&file, wav(&s.pcm, s.rate)));
                        if let Err(e) = saved {
                            tracing::warn!("hlášku se nepodařilo uložit: {e}");
                        }
                        s
                    }
                    None => return,
                },
            };
            if let Ok(mut r) = self.ready.lock() {
                r.insert(key, speech);
            }
        }
    }

    async fn speak(&self, voice: &str, text: &str) -> Option<Speech> {
        // umlčení Golema zahodí i rozdělanou hlášku
        for _ in 0..5 {
            crate::memory::after_talk().await;
            let say = Say { text: text.into(), voice: Some(voice.into()), ..Default::default() };
            match self.engine.speak(say).await {
                Ok(Some(s)) => return Some(s),
                Ok(None) => {}
                Err(e) => {
                    tracing::warn!("hlášku se nepodařilo namluvit: {e}");
                    return None;
                }
            }
        }
        None
    }

    /// Hláška k větě uživatele, s `wait` k delšímu čekání; `None` = k větě se nehodí nebo ještě
    /// není namluvená.
    pub fn pick(&self, said: &str, wait: Option<Wait>, voice: Option<&str>) -> Option<(String, Speech)> {
        let voice = self.voice(voice);
        let ready = self.ready.lock().ok()?;
        let mut last = self.last.lock().ok()?;
        let has = |t: &&String| ready.contains_key(&(voice.clone(), (*t).clone()));
        let kind = match wait {
            Some(w) => Kind::Wait(w),
            None => Kind::Said(golem_media::spoken::reply(said)?),
        };
        let text = choose(self.phrases(&voice), kind, &last, has, |n| {
            (ulid::Ulid::new().random() % n as u128) as usize
        })?;
        *last = text.clone();
        let speech = ready.get(&(voice, text.clone()))?.clone();
        Some((text, speech))
    }
}

/// Náhodná hláška daného druhu, nikdy dvakrát po sobě stejná ani dvě vtipné za sebou.
fn choose(
    p: &Phrases,
    kind: Kind,
    last: &str,
    has: impl Fn(&&String) -> bool,
    random: impl Fn(usize) -> usize,
) -> Option<String> {
    let fit = |l: &'_ [String]| -> Vec<String> { l.iter().filter(|t| *t != last && has(t)).cloned().collect() };
    let pool = match kind {
        Kind::Said(Reply::Think) | Kind::Wait(Wait::Think) => fit(&p.think),
        Kind::Wait(Wait::Reading) => fit(&p.reading),
        Kind::Wait(Wait::Still) => fit(&p.still),
        Kind::Said(Reply::Task) => {
            let fun = fit(&p.fun);
            if !fun.is_empty() && !p.fun.iter().any(|t| t == last) && random(FUN_ONE_IN) == 0 {
                fun
            } else {
                fit(&p.task)
            }
        }
    };
    (!pool.is_empty()).then(|| pool[random(pool.len())].clone())
}

/// Čte jen soubory, které zapsal [`wav`].
fn from_wav(b: &[u8]) -> Option<Speech> {
    if b.len() <= 44 || &b[..4] != b"RIFF" || &b[36..40] != b"data" {
        return None;
    }
    let number = |at: usize| Some(u32::from_le_bytes(b[at..at + 4].try_into().ok()?));
    if number(40)? as usize != b.len() - 44 {
        return None;
    }
    Some(Speech { rate: number(24)?, pcm: b[44..].to_vec(), ms: 0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn phrases() -> Phrases {
        let list = |t: &[&str]| t.iter().map(|t| t.to_string()).collect();
        Phrases { think: list(&["Hmm.", "Moment."]), task: list(&["Jdu na to.", "Provedu."]), fun: list(&["Zase práce?", "Ha ha."]), reading: list(&["Čtu zadání."]), still: list(&["Ještě pracuju."]) }
    }

    #[test]
    fn never_repeats_and_jokes_only_about_tasks() {
        let p = phrases();
        let mut last = String::new();
        for i in 0..200 {
            let kind = Kind::Said(if i % 3 == 0 { Reply::Think } else { Reply::Task });
            // „náhoda“, která chce vtipkovat pokaždé
            let t = choose(&p, kind, &last, |_| true, |_| 0).unwrap();
            assert_ne!(t, last);
            if p.fun.contains(&t) {
                assert_eq!(kind, Kind::Said(Reply::Task));
                assert!(!p.fun.contains(&last), "dvě vtipné za sebou");
            }
            last = t;
        }
    }

    #[test]
    fn says_only_what_is_recorded() {
        let p = phrases();
        let think = Kind::Said(Reply::Think);
        assert_eq!(choose(&p, think, "", |t| *t == "Moment.", |_| 0).unwrap(), "Moment.");
        assert!(choose(&p, think, "Moment.", |t| *t == "Moment.", |_| 0).is_none());
        assert_eq!(choose(&p, Kind::Wait(Wait::Reading), "", |_| true, |_| 0).unwrap(), "Čtu zadání.");
        assert_eq!(choose(&p, Kind::Wait(Wait::Still), "", |_| true, |_| 0).unwrap(), "Ještě pracuju.");
        assert_eq!(p.all()[..5], ["Hmm.", "Jdu na to.", "Čtu zadání.", "Ještě pracuju.", "Zase práce?"]);
    }

    #[test]
    fn recording_survives_disk() {
        let s = from_wav(&wav(&[1, 2, 3, 4], 44_100)).unwrap();
        assert_eq!((s.rate, s.pcm), (44_100, vec![1, 2, 3, 4]));
        let mut cut = wav(&[1, 2, 3, 4], 44_100);
        cut.pop();
        assert!(from_wav(&cut).is_none(), "nedopsaný soubor");
    }
}
