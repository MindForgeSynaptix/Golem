//! Čtení otázky už během mluvení (docs/10 kap. 1): než uživatel domluví, má model přečtený pokyn
//! k hlasu a co zatím zaznělo; po konci věty dočte jen poslední slova a vzpomínky. (Hledat je už
//! podle půlky věty se nevyplatilo: našly se jiné a jejich čtení zdrželo.) Do chatu se nic nepíše.
//! Když zazní něco jiného, zpráva se prostě přečte znovu celá.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use chrono::{DateTime, Local};
use golem_app::session;
use golem_types::{ContentPart, Message, Role};

use crate::hub::{Hub, voice_note};

/// Konec průběžného přepisu se ještě mění, poslední slova proto model zatím nedostane.
const UNSURE_WORDS: usize = 2;
/// S kolika jistými slovy začít a po kolika nových číst dál (i jediné slovo stojí model čas).
const FIRST_WORDS: usize = 2;
const STEP_WORDS: usize = 4;
/// Déle připravený začátek už do zprávy nepatří.
const KEEP_S: i64 = 120;

/// Co zatím zaznělo; prázdný text = uživatel právě začal mluvit.
pub(crate) struct Said {
    pub session_id: Option<String>,
    pub project: String,
    pub persona: Option<String>,
    pub text: String,
}

/// Čas v bloku prostředí první zprávy chatu; odeslaná zpráva musí začínat stejně jako připravená.
#[derive(Clone)]
struct Start {
    /// `None` = chat, který teprve vznikne.
    session: Option<String>,
    project: PathBuf,
    at: DateTime<Local>,
}

impl Start {
    fn fits(&self, session: Option<&str>, project: &Path) -> bool {
        self.session.as_deref().is_none_or(|s| Some(s) == session)
            && self.project == project
            && (0..=KEEP_S).contains(&(Local::now() - self.at).num_seconds())
    }
}

#[derive(Default)]
pub(crate) struct Prepare {
    /// Čeká jen to nejnovější; starší přepis téže věty nemá smysl číst.
    next: Mutex<Option<Said>>,
    busy: AtomicBool,
    /// Kolik slov rozdělané věty už model má.
    words: AtomicUsize,
    /// Pokyn před otázkou už se četl.
    head: AtomicBool,
    start: Mutex<Option<Start>>,
}

impl Prepare {
    /// Zpráva je odeslaná, rozepsané přípravy už nemají co číst. Vrací čas, se kterým se připravila.
    pub fn sent(&self, session: &str, project: &Path) -> Option<DateTime<Local>> {
        if let Ok(mut n) = self.next.lock() {
            *n = None;
        }
        self.words.store(0, Ordering::SeqCst);
        self.head.store(false, Ordering::SeqCst);
        self.start.lock().ok()?.take().filter(|s| s.fits(Some(session), project)).map(|s| s.at)
    }

    /// Přibylo dost slov? Kratší text než minule = nová věta, starý začátek neplatí.
    fn worth(&self, said: &Said) -> bool {
        if said.text.trim().is_empty() {
            return !self.head.swap(true, Ordering::SeqCst);
        }
        let words = sure(&said.text).split_whitespace().count();
        let mut last = self.words.load(Ordering::SeqCst);
        if words < last {
            last = 0;
            self.words.store(0, Ordering::SeqCst);
            if let Ok(mut s) = self.start.lock() {
                *s = None;
            }
        }
        let go = words >= if last == 0 { FIRST_WORDS } else { last + STEP_WORDS };
        if go {
            self.words.store(words, Ordering::SeqCst);
        }
        go
    }

    fn take(&self) -> Option<Said> {
        self.next.lock().ok()?.take()
    }
}

/// Zpráva pro model. U hlasu je otázka až za pokynem, ať se dá pokyn přečíst předem.
pub(crate) fn message(
    history: &[Message],
    project: &Path,
    at: DateTime<Local>,
    voice: bool,
    text: &str,
) -> String {
    let mut parts = vec![];
    if !history.iter().any(|m| m.role == Role::User) {
        parts.push(golem_context::environment_block(project, at));
    }
    if voice {
        parts.push(voice_note(history).to_string());
    }
    parts.push(text.to_string());
    parts.join("\n\n")
}

/// Jistá část průběžného přepisu.
fn sure(text: &str) -> &str {
    let mut end = text.trim_end().len();
    for _ in 0..UNSURE_WORDS {
        end = text[..end].trim_end().rfind(char::is_whitespace).unwrap_or(0);
    }
    text[..end].trim_end()
}

impl Hub {
    pub(crate) fn prepare_soon(&self, said: Said) {
        let Ok(mut n) = self.prepare.next.lock() else { return };
        *n = Some(said);
        drop(n);
        if self.prepare.busy.swap(true, Ordering::SeqCst) {
            return;
        }
        let Some(hub) = self.me().upgrade() else { return };
        tokio::spawn(async move {
            loop {
                while let Some(said) = hub.prepare.take() {
                    let started = std::time::Instant::now();
                    match hub.prepare_one(&said).await {
                        Ok(Some(n)) => {
                            tracing::debug!("připraveno {n} tokenů za {} ms", started.elapsed().as_millis())
                        }
                        Ok(None) => {}
                        Err(e) => tracing::debug!("příprava zprávy: {e:#}"),
                    }
                }
                hub.prepare.busy.store(false, Ordering::SeqCst);
                // mezi posledním `take` a uvolněním mohlo něco přibýt
                let more = hub.prepare.next.lock().is_ok_and(|n| n.is_some());
                if !more || hub.prepare.busy.swap(true, Ordering::SeqCst) {
                    return;
                }
            }
        });
    }

    async fn prepare_one(&self, said: &Said) -> anyhow::Result<Option<u64>> {
        let ready = self.status.get().is_some_and(|s| s.borrow()["llm"]["state"] == "ready");
        if !ready || self.is_busy().await || !self.prepare.worth(said) {
            return Ok(None);
        }
        let hs = match &said.session_id {
            Some(id) => match self.opened(id).await {
                Some(hs) if hs.model().is_none() => Some(hs),
                _ => return Ok(None),
            },
            None => None,
        };
        let (llm, _) = self.llm().await?;
        // chat, nebo jen začátek, který nový chat teprve dostane
        let (project, persona, messages, chat) = match &hs {
            Some(hs) => {
                let Ok(s) = hs.session.try_lock() else { return Ok(None) };
                let (messages, id) = (s.messages.clone(), s.id.clone());
                drop(s);
                (hs.project.clone(), hs.persona(), messages, Some(id))
            }
            None => {
                let project = golem_app::setup::clean_abs(Path::new(&said.project))?;
                let persona = std::sync::Arc::new(self.env().find_persona(said.persona.as_deref())?);
                let env = self.env().with_persona(Some((*persona).clone()));
                let s = session::open(&env, llm.as_ref(), &project, None, "ask", None).await?.session;
                (project, Some(persona), s.messages, None)
            }
        };
        if messages.iter().any(|m| m.content.iter().any(|p| matches!(p, ContentPart::Image { .. }))) {
            return Ok(None); // obrázky umí jen skutečný požadavek
        }
        let rt = self
            .project_rt(&project, persona.as_ref(), hs.as_ref().and_then(|h| h.variant.as_deref()), None)
            .await?;
        let known = self.prepare.start.lock().ok().and_then(|s| s.clone());
        let start = known.filter(|s| s.fits(said.session_id.as_deref(), &project)).unwrap_or_else(|| Start {
            session: said.session_id.clone(),
            project: project.clone(),
            at: Local::now(),
        });
        if let Ok(mut s) = self.prepare.start.lock() {
            *s = Some(start.clone());
        }
        let user = message(&messages, &project, start.at, true, sure(&said.text));
        let file = match &hs {
            Some(h) => h.record.lock().await.kv_slot_file.clone(),
            None => None,
        };
        self.yield_slot(self.needed_prefix(file.is_some(), &messages, &rt).as_deref());
        // zámek i během čtení: zpráva, která mezitím přijde, na něj počká a využije ho
        let mut owner = self.slot_owner.lock().await;
        if self.is_busy().await {
            return Ok(None);
        }
        let chat = chat.as_ref().map(|id| (id.0.as_str(), file));
        self.claim_slot(&mut owner, &llm, chat, &messages, &rt, "voice").await;
        if owner.is_none() {
            return Ok(None); // přednost dostal jiný chat
        }
        let mut messages = messages;
        messages.push(golem_agent::text_message(Role::User, user.clone()));
        let req = golem_llm::ChatRequest {
            messages,
            tools: rt.runtime.tools.openai_schemas(),
            profile: golem_types::ProfileName("voice".into()),
            slot: Some(0),
            json_schema: None,
        };
        // „>“ na konci bloku se s odřádkováním slije do jednoho tokenu a přečtené by neplatilo
        let upto = user.trim_end();
        Ok(llm.prefill(&req, upto.strip_suffix('>').unwrap_or(upto)).await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsure_words_wait() {
        assert_eq!(sure("Jaké je hlavní město Portu"), "Jaké je hlavní");
        assert_eq!(sure("Jaké je"), "");
        assert_eq!(sure(""), "");
        assert_eq!(sure("Příliš žluťoučký kůň úpěl "), "Příliš žluťoučký");
    }

    fn said(text: &str) -> Said {
        Said { session_id: None, project: String::new(), persona: None, text: text.into() }
    }

    fn start(session: Option<&str>) -> Start {
        Start { session: session.map(Into::into), project: "a".into(), at: Local::now() }
    }

    #[test]
    fn reads_on_after_enough_new_words() {
        let p = Prepare::default();
        assert!(p.worth(&said("")), "pokyn se čte hned na začátku řeči");
        assert!(!p.worth(&said("")), "ale jen jednou");
        assert!(!p.worth(&said("jedna dva tři")));
        assert!(p.worth(&said("jedna dva tři čtyři")));
        assert!(!p.worth(&said("jedna dva tři čtyři pět")));
        assert!(p.worth(&said("jedna dva tři čtyři pět šest sedm osm")));
        *p.start.lock().unwrap() = Some(start(None));
        assert!(!p.worth(&said("a teď něco")), "nová věta začíná znovu");
        assert!(p.start.lock().unwrap().is_none(), "začátek minulé věty neplatí");
    }

    #[test]
    fn start_is_used_once_and_only_for_its_chat() {
        let p = Prepare::default();
        let set = |s| *p.start.lock().unwrap() = Some(s);
        set(start(Some("A")));
        assert!(p.sent("A", Path::new("a")).is_some());
        assert!(p.sent("A", Path::new("a")).is_none());
        set(start(Some("A")));
        assert!(p.sent("B", Path::new("a")).is_none());
        set(start(None));
        assert!(p.sent("nový", Path::new("a")).is_some());
        set(start(None));
        assert!(p.sent("nový", Path::new("b")).is_none());
        set(Start { at: Local::now() - chrono::Duration::seconds(KEEP_S + 5), ..start(None) });
        assert!(p.sent("nový", Path::new("a")).is_none());
    }

    #[test]
    fn prepared_text_is_a_prefix_of_the_sent_message() {
        let (at, dir) = (Local::now(), Path::new("a"));
        let full = "Kdy se sázejí tulipány a jak hluboko?";
        let sent = message(&[], dir, at, true, full);
        assert!(sent.starts_with(&message(&[], dir, at, true, sure(full))));
        assert_eq!(golem_agent::user_prompt_text(&sent), full);
        let typed = message(&[golem_agent::text_message(Role::User, "a")], dir, at, false, full);
        assert_eq!(typed, full);
    }
}
