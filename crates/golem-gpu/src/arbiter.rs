//! Půjčování GPU (docs/03 kap. 9, ADR-010, ADR-017). Velká úloha dostane GPU sama pro sebe:
//!
//! 1. čeká ve frontě (interaktivní před úlohami na pozadí, jinak podle pořadí),
//! 2. arbiter uvolní VRAM – odloží [`Resident`]y, které drží modely, dokud není dost místa,
//! 3. po uvolnění leasu dostane GPU další ve frontě; když nikdo nečeká, residenti se vrátí.
//!
//! Cizí procesy (spuštěné mimo GOLEM) arbiter nikdy neukončuje: když kvůli nim není místo, lease
//! odmítne a residenty vrátí. Lease bez obnovy (`renew`) po `ttl` propadne, takže spadlý worker
//! GPU nezablokuje.
//!
//! Lease s `ttl` (drží ho jiný proces) se zapisuje do souboru ([`SavedLease`]): když se démon
//! restartuje uprostřed úlohy, převezme ho a modely nenastartuje vedle ní.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio::time::Instant;

use crate::{LeaseKind, telemetry};

/// Kdo má přednost, když na GPU čeká víc úloh.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    Background,
    Interactive,
}

/// Proces s modelem na GPU, který jde na čas odložit (hlavní model, embedding, reranker).
#[async_trait]
pub trait Resident: Send + Sync {
    fn name(&self) -> &str;
    /// Kolik VRAM odložením zhruba přibude.
    fn vram_mib(&self) -> u32;
    /// Odložení je levné (malý model, vrátí se za pár sekund). Drahý je hlavní model.
    fn cheap(&self) -> bool;
    /// Drží teď VRAM a smí se odložit? Cizí nebo neběžící proces ne.
    fn evictable(&self) -> bool;
    /// Uspaný po nečinnosti: VRAM teď nedrží, ale prvním požadavkem si ji vezme zpátky.
    async fn asleep(&self) -> bool {
        false
    }
    /// Uvolní VRAM. Rozdělanou práci nejdřív nechá doběhnout.
    async fn evict(&self, reason: &str) -> Result<(), String>;
    async fn restore(&self) -> Result<(), String>;
}

/// Měření volné VRAM; `None` = nejde změřit (pak se arbiter řídí odhady).
#[async_trait]
pub trait VramProbe: Send + Sync {
    async fn free_mib(&self) -> Option<u32>;
    /// Procesy na GPU pro chybovou hlášku.
    async fn holders(&self) -> Vec<String>;
}

/// `nvidia-smi`, první karta.
pub struct NvidiaSmi;

#[async_trait]
impl VramProbe for NvidiaSmi {
    async fn free_mib(&self) -> Option<u32> {
        let g = telemetry::gpus().await.into_iter().next()?;
        Some(g.vram_total_mib.saturating_sub(g.vram_used_mib) as u32)
    }

    async fn holders(&self) -> Vec<String> {
        let procs = telemetry::gpu_processes().await;
        procs
            .iter()
            .map(|p| format!("{} (PID {})", p.name, p.pid))
            .collect()
    }
}

#[derive(Debug, Clone)]
pub struct LeaseRequest {
    pub kind: LeaseKind,
    /// Kolik VRAM úloha potřebuje; `None` = odhad podle druhu.
    pub vram_mib: Option<u32>,
    pub priority: Priority,
    /// Kdo žádá (do stavu a auditu).
    pub owner: String,
    /// Nejdelší čekání ve frontě.
    pub wait: Duration,
    /// Bez obnovy za tuhle dobu lease propadne; `None` = drží ho kód v tomhle procesu.
    pub ttl: Option<Duration>,
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum GpuError {
    #[error("GPU je obsazená, za {0} s se neuvolnila")]
    Timeout(u64),
    #[error(
        "na GPU není dost místa: potřeba {need} MiB, k dispozici nejvýš {free} MiB (na GPU: {holders})"
    )]
    NoRoom {
        need: u32,
        free: u32,
        holders: String,
    },
    #[error("VRAM se nepodařilo uvolnit: {0}")]
    Evict(String),
    #[error("hlavní model si GPU nepůjčuje, drží ji mezi úlohami")]
    NotLeasable,
}

#[derive(Debug, Clone, Serialize)]
pub struct LeaseInfo {
    pub id: u64,
    pub kind: LeaseKind,
    pub vram_mib: u32,
    pub priority: Priority,
    pub owner: String,
    /// Čeká na uvolnění VRAM (`false`), nebo už GPU má.
    pub ready: bool,
    #[serde(skip)]
    since: Instant,
    #[serde(skip)]
    expires: Option<Instant>,
    #[serde(skip)]
    ttl: Option<Duration>,
}

fn unix_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Po téhle době už lease z minulého běhu nikdo neobnoví.
const SAVED_MAX_AGE_S: u64 = 12 * 3600;

/// Běžící lease na disku, aby přežil restart démona.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedLease {
    id: u64,
    kind: LeaseKind,
    vram_mib: u32,
    priority: Priority,
    owner: String,
    ttl_s: u64,
    /// Poslední obnova (unixový čas).
    renewed_at: u64,
    /// Modely, které kvůli němu neběží.
    pub evicted: Vec<String>,
}

impl SavedLease {
    /// Lease z minulého běhu; poškozený nebo dávný záznam se ignoruje.
    pub fn load(file: &Path) -> Option<Self> {
        let s: Self = serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()?;
        (unix_s().saturating_sub(s.renewed_at) < SAVED_MAX_AGE_S).then_some(s)
    }

    /// Důvod zastavení modelu pro stav a UI.
    pub fn reason(&self) -> String {
        format!("GPU má {}", self.kind.label())
    }
}

struct Waiting {
    id: u64,
    kind: LeaseKind,
    priority: Priority,
    owner: String,
}

#[derive(Default)]
struct State {
    /// Seřazené: priorita sestupně, pak pořadí příchodu.
    queue: Vec<Waiting>,
    active: Option<LeaseInfo>,
    /// Residenti, které arbiter odložil a dluží jim návrat (indexy).
    evicted: Vec<usize>,
    restoring: bool,
}

type OnEvent = Arc<dyn Fn(&str, Value) + Send + Sync>;

struct Inner {
    state: Mutex<State>,
    changed: Notify,
    /// Odkládání a vracení residentů se nesmí překrývat.
    transition: tokio::sync::Mutex<()>,
    residents: Vec<Arc<dyn Resident>>,
    probe: Arc<dyn VramProbe>,
    reserve_mib: u32,
    /// Jak dlouho čekat, než se odložení projeví ve volné VRAM.
    settle: Duration,
    next_id: AtomicU64,
    on_event: Option<OnEvent>,
    runtime: tokio::runtime::Handle,
    /// Kam se zapisuje běžící lease ([`SavedLease`]).
    file: Option<PathBuf>,
}

#[derive(Clone)]
pub struct GpuArbiter(Arc<Inner>);

/// Půjčená GPU; dropnutím se vrátí.
pub struct Lease {
    pub id: u64,
    pub kind: LeaseKind,
    arbiter: GpuArbiter,
    detached: bool,
}

impl Lease {
    /// Nechá lease žít dál jen pod jeho id (HTTP API); vrátí ho `release` nebo vypršení.
    pub fn detach(mut self) -> u64 {
        self.detached = true;
        self.id
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if !self.detached {
            self.arbiter.release_as(self.id, "released");
        }
    }
}

/// Místo ve frontě; dropnutím (zrušený požadavek) se uvolní.
struct Ticket<'a> {
    arbiter: &'a GpuArbiter,
    id: u64,
}

impl Drop for Ticket<'_> {
    fn drop(&mut self) {
        self.arbiter.lock().queue.retain(|w| w.id != self.id);
        self.arbiter.0.changed.notify_waiters();
        // lease před ním mohl skončit a nechat návrat residentů na něm
        self.arbiter.restore_if_idle();
    }
}

impl GpuArbiter {
    /// Volat v tokio runtime. `residents` v pořadí, ve kterém se mají vracet.
    pub fn new(
        residents: Vec<Arc<dyn Resident>>,
        probe: Arc<dyn VramProbe>,
        reserve_mib: u32,
        on_event: Option<OnEvent>,
    ) -> Self {
        let settle = Duration::from_secs(2);
        Self::build(residents, probe, reserve_mib, on_event, settle, None)
    }

    /// Jako `new`, ale běžící lease přežije restart: zapisuje se do `file` a ten z minulého běhu
    /// se převezme. Jeho držitel má `ttl` na to, aby se ozval; jinak se modely vrátí. Volající musí
    /// zařídit, aby modely ze [`SavedLease::evicted`] mezitím nenastartovaly.
    pub fn persistent(
        residents: Vec<Arc<dyn Resident>>,
        probe: Arc<dyn VramProbe>,
        reserve_mib: u32,
        on_event: Option<OnEvent>,
        file: PathBuf,
    ) -> Self {
        let settle = Duration::from_secs(2);
        let me = Self::build(residents, probe, reserve_mib, on_event, settle, Some(file));
        me.adopt();
        me
    }

    fn adopt(&self) {
        let Some(s) = self.0.file.as_deref().and_then(SavedLease::load) else {
            self.save();
            return;
        };
        let ttl = Duration::from_secs(s.ttl_s);
        {
            let mut st = self.lock();
            st.evicted = (0..self.0.residents.len())
                .filter(|i| s.evicted.iter().any(|n| n == self.0.residents[*i].name()))
                .collect();
            st.active = Some(LeaseInfo {
                id: s.id,
                kind: s.kind,
                vram_mib: s.vram_mib,
                priority: s.priority,
                owner: s.owner.clone(),
                ready: true,
                since: Instant::now(),
                expires: Some(Instant::now() + ttl),
                ttl: Some(ttl),
            });
        }
        self.0.next_id.fetch_max(s.id + 1, Ordering::Relaxed);
        self.event(
            "gpu.lease.adopted",
            json!({"id": s.id, "lease": s.kind, "owner": s.owner, "evicted": s.evicted}),
        );
        self.watch_expiry(s.id);
    }

    /// Zapíše běžící lease, nebo soubor smaže. Chyba zápisu lease neruší.
    fn save(&self) {
        let Some(file) = &self.0.file else { return };
        let saved = {
            let st = self.lock();
            st.active
                .as_ref()
                .filter(|a| a.ready)
                .and_then(|a| Some((a, a.ttl?)))
                .map(|(a, ttl)| SavedLease {
                    id: a.id,
                    kind: a.kind,
                    vram_mib: a.vram_mib,
                    priority: a.priority,
                    owner: a.owner.clone(),
                    ttl_s: ttl.as_secs().max(1),
                    renewed_at: unix_s(),
                    evicted: st
                        .evicted
                        .iter()
                        .map(|i| self.0.residents[*i].name().to_string())
                        .collect(),
                })
        };
        let done = match saved {
            Some(s) => {
                let tmp = file.with_extension("tmp");
                serde_json::to_vec(&s)
                    .map_err(std::io::Error::other)
                    .and_then(|v| std::fs::write(&tmp, v))
                    .and_then(|()| std::fs::rename(&tmp, file))
            }
            None => match std::fs::remove_file(file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            },
        };
        if let Err(e) = done {
            tracing::warn!("gpu: lease se nezapsal do {}: {e}", file.display());
        }
    }

    fn build(
        residents: Vec<Arc<dyn Resident>>,
        probe: Arc<dyn VramProbe>,
        reserve_mib: u32,
        on_event: Option<OnEvent>,
        settle: Duration,
        file: Option<PathBuf>,
    ) -> Self {
        Self(Arc::new(Inner {
            state: Mutex::default(),
            changed: Notify::new(),
            transition: tokio::sync::Mutex::new(()),
            residents,
            probe,
            reserve_mib,
            settle,
            // čísla se po restartu neopakují: starý držitel by jinak obnovoval cizí lease
            next_id: AtomicU64::new(unix_s() * 1000),
            file,
            on_event,
            runtime: tokio::runtime::Handle::current(),
        }))
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn event(&self, kind: &str, payload: Value) {
        tracing::info!("{kind} {payload}");
        if let Some(f) = &self.0.on_event {
            f(kind, payload);
        }
    }

    /// Půjčí GPU: počká ve frontě a uvolní VRAM. Zrušením čekání (drop) se místo ve frontě uvolní.
    pub async fn acquire(&self, req: LeaseRequest) -> Result<Lease, GpuError> {
        if req.kind == LeaseKind::LlmMain {
            return Err(GpuError::NotLeasable);
        }
        let id = self.0.next_id.fetch_add(1, Ordering::Relaxed);
        let need = req.vram_mib.unwrap_or(req.kind.vram_mib());
        self.event(
            "gpu.lease.requested",
            json!({"id": id, "lease": req.kind, "vram_mib": need, "priority": req.priority, "owner": req.owner}),
        );
        let started = Instant::now();
        if let Err(e) = self.wait_turn(id, need, &req).await {
            self.denied(id, &req, &e);
            return Err(e);
        }
        // Od téhle chvíle lease existuje. Uvolňování VRAM běží ve vlastní úloze: když žadatel
        // mezitím zmizí, dokončí se a hotový lease se dropnutím hned vrátí.
        let lease = Lease {
            id,
            kind: req.kind,
            arbiter: self.clone(),
            detached: false,
        };
        let me = self.clone();
        let exclusive = req.kind.exclusive();
        let made = tokio::spawn(async move {
            let r = me.make_room(need, exclusive, req.kind).await;
            if r.is_ok() {
                let mut st = me.lock();
                if let Some(a) = st.active.as_mut().filter(|a| a.id == id) {
                    a.ready = true;
                    a.expires = req.ttl.map(|t| Instant::now() + t);
                    a.ttl = req.ttl;
                }
            }
            r.map(|evicted| (lease, evicted))
        })
        .await
        .unwrap_or_else(|e| Err(GpuError::Evict(e.to_string())));
        match made {
            Ok((lease, evicted)) => {
                if req.ttl.is_some() {
                    self.save();
                    self.watch_expiry(id);
                }
                self.event(
                    "gpu.lease.granted",
                    json!({"id": id, "lease": req.kind, "owner": req.owner, "evicted": evicted,
                           "waited_s": started.elapsed().as_secs_f32()}),
                );
                Ok(lease)
            }
            Err(e) => {
                self.denied(id, &req, &e);
                Err(e)
            }
        }
    }

    fn denied(&self, id: u64, req: &LeaseRequest, e: &GpuError) {
        self.event(
            "gpu.lease.denied",
            json!({"id": id, "lease": req.kind, "owner": req.owner, "error": e.to_string()}),
        );
    }

    /// Zařadí se do fronty a počká, až bude první a GPU volná.
    async fn wait_turn(&self, id: u64, need: u32, req: &LeaseRequest) -> Result<(), GpuError> {
        {
            let mut st = self.lock();
            let at = st.queue.partition_point(|w| w.priority >= req.priority);
            st.queue.insert(
                at,
                Waiting {
                    id,
                    kind: req.kind,
                    priority: req.priority,
                    owner: req.owner.clone(),
                },
            );
        }
        let ticket = Ticket { arbiter: self, id };
        let deadline = Instant::now() + req.wait;
        loop {
            let changed = self.0.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            {
                let mut st = self.lock();
                if st.active.is_none() && st.queue.first().is_some_and(|w| w.id == id) {
                    st.active = Some(LeaseInfo {
                        id,
                        kind: req.kind,
                        vram_mib: need,
                        priority: req.priority,
                        owner: req.owner.clone(),
                        ready: false,
                        since: Instant::now(),
                        expires: None,
                        ttl: None,
                    });
                    drop(st);
                    drop(ticket);
                    return Ok(());
                }
            }
            if tokio::time::timeout_at(deadline, changed).await.is_err() {
                return Err(GpuError::Timeout(req.wait.as_secs()));
            }
        }
    }

    /// Uvolní VRAM pro `need` MiB; vrací jména odložených residentů.
    async fn make_room(
        &self,
        need: u32,
        exclusive: bool,
        kind: LeaseKind,
    ) -> Result<Vec<String>, GpuError> {
        let _t = self.0.transition.lock().await;
        let want = need.saturating_add(self.0.reserve_mib);
        let measured = self.0.probe.free_mib().await;
        // místo uspaných modelů volné není: mohly by se probudit uprostřed úlohy
        let mut asleep = HashSet::new();
        for (i, r) in self.0.residents.iter().enumerate() {
            if r.evictable() && r.asleep().await {
                asleep.insert(i);
            }
        }
        let vram = |i: &usize| self.0.residents[*i].vram_mib();
        let mut sleeping: u32 = asleep.iter().map(vram).sum();
        let mut free = measured.unwrap_or(0).saturating_sub(sleeping);
        if measured.is_some() && free >= want {
            return Ok(vec![]);
        }
        let plan: Vec<usize> = if exclusive {
            self.plan(want.saturating_sub(free))
        } else {
            vec![]
        };
        // Když by nestačilo ani odložení všeho, hlavní model kvůli tomu nezastavovat.
        let gain: u32 = plan
            .iter()
            .map(|i| self.0.residents[*i].vram_mib())
            .fold(0, u32::saturating_add);
        if measured.is_some() && free.saturating_add(gain) < need {
            return Err(self.no_room(need, free.saturating_add(gain)).await);
        }
        let mut names = vec![];
        for i in plan {
            if measured.is_some() && free >= want {
                break;
            }
            let r = &self.0.residents[i];
            // dluh návratu se zapíše předem: i nepovedené odložení mohlo proces zastavit
            self.lock().evicted.push(i);
            let reason = format!("GPU má {}", kind.label());
            r.evict(&reason).await.map_err(GpuError::Evict)?;
            names.push(r.name().to_string());
            if measured.is_some() {
                if asleep.contains(&i) {
                    sleeping -= r.vram_mib();
                }
                let target = want.min(free.saturating_add(r.vram_mib()));
                let now = self.settled(target.saturating_add(sleeping)).await;
                free = now.saturating_sub(sleeping);
            }
        }
        // rezerva je přání, samotná potřeba podmínka
        if measured.is_some() && free < need {
            return Err(self.no_room(need, free).await);
        }
        Ok(names)
    }

    /// Koho odložit, aby přibylo `missing` MiB: stačí-li malé modely, hlavní běží dál; jinak
    /// hlavní první a malé jen když je to pořád málo.
    fn plan(&self, missing: u32) -> Vec<usize> {
        let taken: HashSet<usize> = self.lock().evicted.iter().copied().collect();
        let all: Vec<usize> = (0..self.0.residents.len())
            .filter(|i| !taken.contains(i) && self.0.residents[*i].evictable())
            .collect();
        let (cheap, costly): (Vec<usize>, Vec<usize>) =
            all.into_iter().partition(|i| self.0.residents[*i].cheap());
        let gain = |v: &[usize]| {
            v.iter()
                .map(|i| self.0.residents[*i].vram_mib())
                .sum::<u32>()
        };
        if gain(&cheap) >= missing {
            cheap
        } else {
            [costly, cheap].concat()
        }
    }

    /// Ovladač vrací paměť se zpožděním: měří, dokud volná VRAM nedosáhne `target` (odhad)
    /// nebo nepřestane růst.
    async fn settled(&self, target: u32) -> u32 {
        let mut deadline = Instant::now() + self.0.settle;
        let mut best = 0;
        loop {
            if let Some(f) = self.0.probe.free_mib().await
                && f > best
            {
                best = f;
                deadline = Instant::now() + self.0.settle;
            }
            if best >= target || Instant::now() >= deadline {
                return best;
            }
            tokio::time::sleep(Duration::from_millis(300).min(self.0.settle)).await;
        }
    }

    async fn no_room(&self, need: u32, free: u32) -> GpuError {
        let mut h = self.0.probe.holders().await;
        h.truncate(6);
        GpuError::NoRoom {
            need,
            free,
            holders: if h.is_empty() {
                "neznámé procesy".into()
            } else {
                h.join(", ")
            },
        }
    }

    /// Vrátí lease; `false` = takový už neběží (propadl nebo byl vrácen).
    pub fn release(&self, id: u64) -> bool {
        self.release_as(id, "released")
    }

    fn release_as(&self, id: u64, why: &str) -> bool {
        let info = {
            let mut st = self.lock();
            if st.active.as_ref().is_none_or(|a| a.id != id) {
                return false;
            }
            st.active.take()
        };
        self.save();
        // nepřidělený lease (nebylo místo) hlásí `denied`
        if let Some(a) = info.filter(|a| a.ready) {
            self.event(
                "gpu.lease.released",
                json!({"id": id, "lease": a.kind, "owner": a.owner, "reason": why,
                       "held_s": a.since.elapsed().as_secs_f32()}),
            );
        }
        self.0.changed.notify_waiters();
        self.restore_if_idle();
        true
    }

    /// Prodlouží lease o `ttl`; `false` = už propadl.
    pub fn renew(&self, id: u64, ttl: Duration) -> bool {
        {
            let mut st = self.lock();
            let Some(a) = st.active.as_mut().filter(|a| a.id == id) else {
                return false;
            };
            a.expires = Some(Instant::now() + ttl);
            a.ttl = Some(ttl);
        }
        self.save();
        true
    }

    fn watch_expiry(&self, id: u64) {
        let me = self.clone();
        self.0.runtime.spawn(async move {
            loop {
                let at = match &me.lock().active {
                    Some(a) if a.id == id => a.expires,
                    _ => return,
                };
                let Some(at) = at else { return };
                if at <= Instant::now() {
                    me.release_as(id, "expired");
                    return;
                }
                tokio::time::sleep_until(at).await;
            }
        });
    }

    /// Nikdo GPU nemá ani na ni nečeká → vrátit odložené modely.
    fn restore_if_idle(&self) {
        let idle = |st: &State| st.active.is_none() && st.queue.is_empty();
        {
            let mut st = self.lock();
            if !idle(&st) || st.evicted.is_empty() || st.restoring {
                return;
            }
            st.restoring = true;
        }
        let me = self.clone();
        self.0.runtime.spawn(async move {
            {
                let _t = me.0.transition.lock().await;
                loop {
                    // mezi modely se podívat, jestli mezitím někdo GPU nechce
                    let next = {
                        let mut st = me.lock();
                        if !idle(&st) || st.evicted.is_empty() {
                            st.restoring = false;
                            break;
                        }
                        let first = st.evicted.iter().copied().min().unwrap_or(0);
                        st.evicted.retain(|i| *i != first);
                        first
                    };
                    let r = &me.0.residents[next];
                    if let Err(e) = r.restore().await {
                        tracing::warn!("gpu: {} se nevrátil: {e}", r.name());
                        me.event(
                            "gpu.restore.failed",
                            json!({"resident": r.name(), "error": e}),
                        );
                    }
                }
            }
            me.0.changed.notify_waiters();
            // lease, který skončil mezi kontrolou a koncem úlohy
            me.restore_if_idle();
        });
    }

    /// Stav pro `/status`, monitoring a `golem gpu`.
    pub fn status(&self) -> Value {
        let st = self.lock();
        let names =
            |v: &[usize]| -> Vec<&str> { v.iter().map(|i| self.0.residents[*i].name()).collect() };
        json!({
            "lease": st.active.as_ref().map(|a| {
                let mut v = serde_json::to_value(a).unwrap_or_default();
                v["held_s"] = json!(a.since.elapsed().as_secs());
                v["expires_in_s"] = json!(a.expires.map(|t| t.saturating_duration_since(Instant::now()).as_secs()));
                v
            }),
            "queue": st.queue.iter().map(|w| json!({
                "id": w.id, "kind": w.kind, "priority": w.priority, "owner": w.owner,
            })).collect::<Vec<_>>(),
            "evicted": names(&st.evicted),
            "restoring": st.restoring,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    /// Falešná karta: volná VRAM = celkem − cizí − residenti, kteří běží.
    struct Card {
        total: u32,
        foreign: u32,
        models: Vec<Arc<Model>>,
        log: Mutex<Vec<String>>,
    }

    struct Model {
        name: &'static str,
        mib: u32,
        cheap: bool,
        foreign: bool,
        up: AtomicBool,
        broken: bool,
        asleep: AtomicBool,
    }

    struct OnCard(Arc<Card>, usize);

    impl OnCard {
        fn m(&self) -> &Model {
            &self.0.models[self.1]
        }
    }

    #[async_trait]
    impl Resident for OnCard {
        fn name(&self) -> &str {
            self.m().name
        }
        fn vram_mib(&self) -> u32 {
            self.m().mib
        }
        fn cheap(&self) -> bool {
            self.m().cheap
        }
        fn evictable(&self) -> bool {
            !self.m().foreign && self.m().up.load(Ordering::SeqCst)
        }
        async fn asleep(&self) -> bool {
            self.m().asleep.load(Ordering::SeqCst)
        }
        async fn evict(&self, _: &str) -> Result<(), String> {
            if self.m().broken {
                return Err("nejde zastavit".into());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
            self.m().up.store(false, Ordering::SeqCst);
            self.0.log.lock().unwrap().push(format!("-{}", self.name()));
            Ok(())
        }
        async fn restore(&self) -> Result<(), String> {
            tokio::time::sleep(Duration::from_millis(20)).await;
            self.m().up.store(true, Ordering::SeqCst);
            self.m().asleep.store(false, Ordering::SeqCst);
            self.0.log.lock().unwrap().push(format!("+{}", self.name()));
            Ok(())
        }
    }

    #[async_trait]
    impl VramProbe for Card {
        async fn free_mib(&self) -> Option<u32> {
            let used: u32 = self
                .models
                .iter()
                .filter(|m| m.up.load(Ordering::SeqCst) && !m.asleep.load(Ordering::SeqCst))
                .map(|m| m.mib)
                .sum();
            Some(self.total.saturating_sub(self.foreign + used))
        }
        async fn holders(&self) -> Vec<String> {
            vec!["cizi.exe (PID 1)".into()]
        }
    }

    fn model(name: &'static str, mib: u32, cheap: bool) -> Model {
        Model {
            name,
            mib,
            cheap,
            foreign: false,
            up: AtomicBool::new(true),
            broken: false,
            asleep: AtomicBool::new(false),
        }
    }

    fn setup(foreign: u32, main: Model) -> (GpuArbiter, Arc<Card>) {
        let models = vec![
            Arc::new(model("embed", 900, true)),
            Arc::new(model("rerank", 300, true)),
            Arc::new(main),
        ];
        let card = Arc::new(Card {
            total: 8000,
            foreign,
            models,
            log: Mutex::default(),
        });
        let residents = (0..3)
            .map(|i| Arc::new(OnCard(card.clone(), i)) as Arc<dyn Resident>)
            .collect();
        let settle = Duration::from_millis(50);
        let gpu = GpuArbiter::build(residents, card.clone(), 500, None, settle, None);
        (gpu, card)
    }

    fn req(kind: LeaseKind, mib: u32) -> LeaseRequest {
        LeaseRequest {
            kind,
            vram_mib: Some(mib),
            priority: Priority::Interactive,
            owner: "test".into(),
            wait: Duration::from_secs(5),
            ttl: None,
        }
    }

    async fn until(what: &str, f: impl Fn() -> bool) {
        for _ in 0..300 {
            if f() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("nestalo se: {what}");
    }

    impl Card {
        fn log(&self) -> String {
            self.log.lock().unwrap().join(" ")
        }
        fn all_up(&self) -> bool {
            self.models.iter().all(|m| m.up.load(Ordering::SeqCst))
        }
    }

    #[tokio::test]
    async fn evicts_only_what_is_needed_and_restores() {
        // volných 800
        let (gpu, card) = setup(0, model("main", 6000, false));
        // vejde se i s rezervou → nikoho neodkládat
        drop(gpu.acquire(req(LeaseKind::Sfx, 300)).await.unwrap());
        assert_eq!(card.log(), "");
        // stačí malé modely
        let l = gpu.acquire(req(LeaseKind::Sfx, 1400)).await.unwrap();
        assert_eq!(card.log(), "-embed -rerank");
        drop(l);
        until("malé modely zpět", || card.all_up()).await;
        card.log.lock().unwrap().clear();
        // velká úloha: hlavní model stačí, embedding běží dál
        let l = gpu.acquire(req(LeaseKind::Diffusion, 5000)).await.unwrap();
        assert_eq!(card.log(), "-main");
        assert_eq!(gpu.status()["evicted"], json!(["main"]));
        drop(l);
        until("hlavní model zpět", || card.all_up()).await;
        card.log.lock().unwrap().clear();
        // skoro celá karta: všichni; vrací se v pořadí, hlavní poslední
        let l = gpu.acquire(req(LeaseKind::TrainLocal, 7600)).await.unwrap();
        assert_eq!(card.log(), "-main -embed -rerank");
        drop(l);
        until("vše zpět", || card.all_up()).await;
        assert_eq!(
            card.log(),
            "-main -embed -rerank +embed +rerank +main",
            "hlavní model si přes --fit bere, co zbude"
        );
        assert_eq!(gpu.status()["evicted"], json!([]));
    }

    #[tokio::test]
    async fn small_shared_lease_never_stops_models() {
        let (gpu, card) = setup(0, model("main", 6000, false));
        let e = gpu.acquire(req(LeaseKind::SttGpu, 1000)).await.err();
        assert!(matches!(e, Some(GpuError::NoRoom { free: 800, .. })));
        assert!(gpu.acquire(req(LeaseKind::SttGpu, 700)).await.is_ok());
        assert_eq!(card.log(), "");
    }

    #[tokio::test]
    async fn sleeping_model_cannot_wake_up_during_lease() {
        let (gpu, card) = setup(0, model("main", 6000, false));
        for m in &card.models {
            m.asleep.store(true, Ordering::SeqCst);
        }
        // volných je celých 8000, ale jen dokud modely spí
        let l = gpu.acquire(req(LeaseKind::Diffusion, 5000)).await.unwrap();
        assert_eq!(card.log(), "-main");
        drop(l);
        until("návrat", || card.all_up()).await;
        // teď spí jen embedding a reranker; malá úloha se vejde i s nimi
        assert!(gpu.acquire(req(LeaseKind::SttGpu, 250)).await.is_ok());
        assert!(gpu.acquire(req(LeaseKind::SttGpu, 1500)).await.is_err());
    }

    #[tokio::test]
    async fn foreign_process_is_left_alone() {
        // cizí proces drží 5000: ani odložení všeho nestačí → nic se nezastaví
        let (gpu, card) = setup(5000, model("main", 1500, false));
        let e = gpu.acquire(req(LeaseKind::Diffusion, 5000)).await.err();
        let Some(GpuError::NoRoom { holders, .. }) = e else {
            panic!("{e:?}")
        };
        assert!(holders.contains("cizi.exe"));
        assert_eq!(card.log(), "");
        // cizí hlavní model (External) se neodkládá
        let main = Model {
            foreign: true,
            ..model("main", 6000, false)
        };
        let (gpu, card) = setup(0, main);
        assert!(gpu.acquire(req(LeaseKind::Diffusion, 5000)).await.is_err());
        assert_eq!(card.log(), "");
        assert!(gpu.status()["lease"].is_null(), "GPU zůstala volná");
    }

    #[tokio::test]
    async fn failed_eviction_gives_models_back() {
        let main = Model {
            broken: true,
            ..model("main", 6000, false)
        };
        let (gpu, card) = setup(0, main);
        let e = gpu.acquire(req(LeaseKind::Diffusion, 5000)).await.err();
        assert_eq!(e, Some(GpuError::Evict("nejde zastavit".into())));
        until("návrat", || card.log() == "+main").await;
        assert!(gpu.acquire(req(LeaseKind::Sfx, 100)).await.is_ok());
    }

    #[tokio::test]
    async fn interactive_goes_first_and_models_wait_for_empty_queue() {
        let (gpu, card) = setup(0, model("main", 6000, false));
        let first = gpu.acquire(req(LeaseKind::Diffusion, 5000)).await.unwrap();
        let order = Arc::new(Mutex::new(vec![]));
        let mut tasks = vec![];
        for (name, priority) in [
            ("trénink", Priority::Background),
            ("obrázek", Priority::Interactive),
            ("hudba", Priority::Interactive),
        ] {
            let (g, order) = (gpu.clone(), order.clone());
            tasks.push(tokio::spawn(async move {
                let r = LeaseRequest {
                    priority,
                    owner: name.into(),
                    ..req(LeaseKind::Music, 5000)
                };
                let _l = g.acquire(r).await.unwrap();
                order.lock().unwrap().push(name);
                tokio::time::sleep(Duration::from_millis(20)).await;
            }));
            until("ve frontě", || {
                gpu.status()["queue"].as_array().unwrap().len() == tasks.len()
            })
            .await;
        }
        drop(first);
        for t in tasks {
            t.await.unwrap();
        }
        assert_eq!(*order.lock().unwrap(), ["obrázek", "hudba", "trénink"]);
        until("návrat", || card.all_up()).await;
        assert_eq!(card.log(), "-main +main", "mezi úlohami se model nenačítá");
    }

    #[tokio::test]
    async fn timeout_cancel_and_expiry_do_not_block_gpu() {
        let (gpu, card) = setup(0, model("main", 6000, false));
        let first = gpu
            .acquire(LeaseRequest {
                ttl: Some(Duration::from_millis(200)),
                ..req(LeaseKind::Diffusion, 5000)
            })
            .await
            .unwrap()
            .detach();
        let short = LeaseRequest {
            wait: Duration::from_millis(30),
            ..req(LeaseKind::Music, 5000)
        };
        assert_eq!(gpu.acquire(short).await.err(), Some(GpuError::Timeout(0)));
        // zrušený žadatel zmizí z fronty
        let g = gpu.clone();
        let t = tokio::spawn(async move { g.acquire(req(LeaseKind::Music, 5000)).await.is_ok() });
        until("ve frontě", || gpu.status()["queue"][0].is_object()).await;
        t.abort();
        until("fronta prázdná", || gpu.status()["queue"] == json!([])).await;
        // obnovovaný lease žije dál, bez obnovy propadne a modely se vrátí
        for _ in 0..4 {
            tokio::time::sleep(Duration::from_millis(80)).await;
            assert!(gpu.renew(first, Duration::from_millis(200)));
        }
        until("vypršení", || gpu.status()["lease"].is_null()).await;
        assert!(!gpu.renew(first, Duration::from_secs(1)) && !gpu.release(first));
        until("návrat", || card.all_up()).await;
    }

    #[tokio::test]
    async fn requester_gone_during_eviction_returns_gpu() {
        let (gpu, card) = setup(0, model("main", 6000, false));
        let g = gpu.clone();
        let t =
            tokio::spawn(async move { g.acquire(req(LeaseKind::Diffusion, 5000)).await.is_ok() });
        until("odkládá", || gpu.status()["evicted"] == json!(["main"])).await;
        t.abort();
        until("vráceno", || {
            gpu.status()["lease"].is_null() && card.log() == "-main +main"
        })
        .await;
    }

    #[tokio::test]
    async fn lease_survives_daemon_restart() {
        let file = std::env::temp_dir().join(format!("golem-lease-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let start = |card: &Arc<Card>| {
            let residents = (0..3)
                .map(|i| Arc::new(OnCard(card.clone(), i)) as Arc<dyn Resident>)
                .collect();
            GpuArbiter::persistent(residents, card.clone(), 500, None, file.clone())
        };
        let (_, card) = setup(0, model("main", 6000, false));
        let gpu = start(&card);
        let ttl = Duration::from_secs(1);
        let id = gpu
            .acquire(LeaseRequest {
                ttl: Some(ttl),
                ..req(LeaseKind::TrainLocal, 5000)
            })
            .await
            .unwrap()
            .detach();
        assert_eq!(SavedLease::load(&file).unwrap().evicted, ["main"]);

        // nový démon: úloha běží dál, model se nevrací vedle ní a držitel lease dál obnovuje
        let (_, card) = setup(0, model("main", 6000, false));
        card.models[2].up.store(false, Ordering::SeqCst);
        let gpu = start(&card);
        let st = gpu.status();
        assert_eq!(st["lease"]["id"], id);
        assert_eq!(st["evicted"], json!(["main"]));
        for _ in 0..3 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            assert!(gpu.renew(id, ttl));
        }
        assert!(!card.all_up());
        assert!(gpu.release(id));
        until("návrat", || card.all_up()).await;
        assert!(!file.exists(), "vrácený lease nezůstává na disku");

        // držitel mezitím zmizel → po `ttl` se model vrátí; číslo leasu se neopakuje
        let next = gpu
            .acquire(LeaseRequest {
                ttl: Some(ttl),
                ..req(LeaseKind::TrainLocal, 5000)
            })
            .await
            .unwrap()
            .detach();
        assert!(next > id);
        let (_, card) = setup(0, model("main", 6000, false));
        card.models[2].up.store(false, Ordering::SeqCst);
        let gpu = start(&card);
        until("vypršení a návrat", || card.all_up()).await;
        assert!(gpu.status()["lease"].is_null() && !file.exists());
        std::fs::write(&file, "rozbité").unwrap();
        assert!(SavedLease::load(&file).is_none());
        assert!(start(&card).status()["lease"].is_null());
        assert!(!file.exists());
    }

    #[tokio::test]
    async fn main_model_is_not_leasable() {
        let (gpu, _) = setup(0, model("main", 6000, false));
        let e = gpu.acquire(req(LeaseKind::LlmMain, 100)).await.err();
        assert_eq!(e, Some(GpuError::NotLeasable));
    }
}
